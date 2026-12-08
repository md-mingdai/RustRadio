//! Cuefield autmix runtime: background planning + timeline execution.
//!
//! When the Cuefield toggle is on and a new track arrives while the current
//! one is playing, the app does not switch decks hard. Instead it:
//!   1. decodes and beat-analyzes both tracks on a worker thread,
//!   2. runs the pure planner (`mr_cuefield::plan_transition`),
//!   3. on success loads the incoming track into deck B and feeds the chosen
//!      timeline to a [`TimelineExecutor`] anchored at the current playhead,
//!   4. on any failure falls back to the direct switch and toasts why.
//!
//! The deck operations are mapped here from the cuefield vocabulary onto
//! mr-audio's dual-deck engine. Operations the engine cannot express yet
//! (loop regions, rhythmic duck, spectrum ramps) degrade to their closest
//! approximation and are documented inline.

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use mr_audio::{DeckId, FilterKind, GainCurve};
use mr_cuefield::executor::{DeckControl, TimelineExecutor};
use mr_cuefield::types::TrackMeta;
use mr_cuefield::{
    plan_transition, BeatMap, CameraBeat, ExitBias, PlanResult, TransitionRequest,
};

/// One side of a planned transition.
pub(crate) struct PlanSide {
    pub track: mr_providers::Track,
    pub bytes: Arc<Vec<u8>>,
    pub lrc: String,
}

/// The incoming track held while planning/executing.
pub(crate) struct IncomingAudio {
    pub track: mr_providers::Track,
    pub bytes: Arc<Vec<u8>>,
    pub cover: Option<Vec<u8>>,
}

/// State of the automixer.
#[derive(Default)]
pub(crate) struct CuefieldRuntime {
    /// In-flight planning worker.
    pub rx: Option<Receiver<Result<PlanResult, String>>>,
    /// Armed executor while a planned transition is running.
    pub executor: Option<TimelineExecutor>,
    /// Incoming track held until the plan (or its failure) is handled.
    pub incoming: Option<IncomingAudio>,
    /// The handoff fired; the UI has already been switched to the incoming
    /// track.
    pub handoff_seen: bool,
}

impl CuefieldRuntime {
    pub fn busy(&self) -> bool {
        self.rx.is_some() || self.executor.is_some()
    }

    pub fn reset(&mut self) {
        self.rx = None;
        self.executor = None;
        self.incoming = None;
        self.handoff_seen = false;
    }
}

/// Spawns the planning worker: decode + analyze both sides, then plan.
pub(crate) fn spawn_plan(from: PlanSide, to: PlanSide) -> Receiver<Result<PlanResult, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("mr-cuefield-plan".to_string())
        .spawn(move || {
            let result = plan_blocking(from, to);
            let _ = tx.send(result);
        })
        .ok();
    rx
}

fn plan_blocking(from: PlanSide, to: PlanSide) -> Result<PlanResult, String> {
    let from_analysis = analyze_with_cache(&from.track, &from.bytes)?;
    let to_analysis = analyze_with_cache(&to.track, &to.bytes)?;

    let from_map = beat_map_from(&from_analysis, &from.track);
    let to_map = beat_map_from(&to_analysis, &to.track);

    let req = TransitionRequest {
        from: &from_map,
        to: &to_map,
        from_lrc: &from.lrc,
        to_lrc: &to.lrc,
        exit_bias: ExitBias::Late,
        max_entry_time: 32.0,
        recent_recipes: Vec::new(),
        minimum_listen_until: f64::NAN,
        enable_live_end_crossfade_fallback: true,
        enable_cadence_fallback: true,
        // The app feeds whole tracks (not partial analysis windows), so the
        // cadence fallback works from the beat maps alone.
        boundary_evidence: Vec::new(),
        tail_evidence: None,
    };
    plan_transition(&req).map_err(|err| format!("规划失败：{err:?}"))
}

/// `beatMapSongKey` (`00-tempo-worker-cache-prefetch.js:264-277`).
fn beat_map_song_key(track: &mr_providers::Track) -> Option<String> {
    let source = track.source.tag().to_ascii_lowercase();
    let duration = track.duration_secs as f64;
    let key = match source.as_str() {
        "qq" => format!("qq:{}", track.id),
        "netease" => format!("song:{}", track.id),
        _ => {
            let secs = if duration > 10_000.0 {
                duration / 1000.0
            } else {
                duration
            };
            format!("{source}:{}:{}", track.id, secs.round())
        }
    };
    if key.len() > 240 || track.id.is_empty() {
        None
    } else {
        Some(key)
    }
}

/// On-disk beat-map cache (`server.js:734-739`): the sanitized label plus the
/// SHA-1 of the raw key under `<config>/RustRadio/beatmaps/`. A corrupt or
/// mismatched entry falls through to a fresh analysis.
fn beat_cache_path(track: &mr_providers::Track) -> Option<std::path::PathBuf> {
    use sha1::{Digest, Sha1};
    let dir = crate::persist::config_dir()?.join("beatmaps");
    let key = beat_map_song_key(track)?;
    let label: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let label = label.trim_matches('_');
    let label = if label.is_empty() { "beatmap" } else { &label[..label.len().min(48)] };
    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some(dir.join(format!("{label}-{digest}.json")))
}

/// Decodes + analyzes a side's bytes, reusing the cached map when the file
/// already has one.
pub(crate) fn analyze_with_cache(
    track: &mr_providers::Track,
    bytes: &Arc<Vec<u8>>,
) -> Result<mr_audio::beatmap::BeatMap, String> {
    let path = beat_cache_path(track);
    if let Some(path) = &path {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(cached) = serde_json::from_str::<mr_audio::beatmap::BeatMap>(&text) {
                tracing::info!(path = %path.display(), "beat map cache hit");
                return Ok(cached);
            }
            // v1 packed cache (`{v:1, cameraBeats:[[...12 numbers]]}`).
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                if value.get("v").and_then(|v| v.as_u64()) == Some(1) {
                    let tuples = |key: &str| -> Vec<[f64; 12]> {
                        value
                            .get(key)
                            .and_then(|v| v.as_array())
                            .map(|rows| {
                                rows.iter()
                                    .filter_map(|row| {
                                        let arr = row.as_array()?;
                                        let mut out = [0.0f64; 12];
                                        for (i, slot) in out.iter_mut().enumerate() {
                                            *slot = arr
                                                .get(i)
                                                .and_then(|v| v.as_f64())
                                                .unwrap_or(0.0);
                                        }
                                        Some(out)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    };
                    let camera = tuples("cameraBeats");
                    if !camera.is_empty() {
                        let pulse = tuples("pulseBeats");
                        return Ok(mr_audio::beatmap::BeatMap::from_tuples(
                            &camera,
                            &pulse,
                            value.get("gridStep").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            value.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            value
                                .get("tempoSource")
                                .and_then(|v| v.as_str())
                                .unwrap_or("local"),
                            value
                                .get("analysisProfile")
                                .and_then(|v| v.as_str())
                                .unwrap_or("default"),
                        ));
                    }
                }
            }
        }
    }
    let (samples, rate) =
        mr_audio::decode_bytes((**bytes).clone()).map_err(|e| format!("解码失败：{e}"))?;
    let frames = samples.len() / 2;
    let mut mono = Vec::with_capacity(frames);
    for i in 0..frames {
        mono.push((samples[2 * i] + samples[2 * i + 1]) * 0.5);
    }
    let profile = mr_audio::beatmap::AnalysisProfile::detect(&track.title, &track.artist);
    let duration = mono.len() as f64 / rate.max(1) as f64;
    // The podcast DJ path (`buildPodcastDjLowOnlyBeatMap`) is the only DJ
    // analysis the reference actually runs client-side; long mixes take it.
    let analysis = if duration > 3300.0 {
        mr_audio::dj_map::analyze_dj(&mono, rate)
    } else {
        mr_audio::beatmap::analyze(&mono, rate, profile)
    };
    if let Some(path) = &path {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let payload = serde_json::json!({
            "v": 1,
            "duration": analysis.duration,
            "gridStep": analysis.grid_step,
            "sectionSteps": analysis.section_steps,
            "tempoSource": analysis.tempo_source,
            "analysisProfile": analysis.analysis_profile,
            "visualBeatCount": analysis.visual_beat_count,
            "cameraBeats": analysis.camera_tuples(),
            "pulseBeats": analysis.pulse_tuples(),
        });
        if let Ok(json) = serde_json::to_string(&payload) {
            if let Err(err) = std::fs::write(path, json) {
                tracing::warn!(?err, path = %path.display(), "beat map cache write failed");
            } else {
                tracing::info!(path = %path.display(), "beat map cached");
            }
        }
    }
    Ok(analysis)
}

/// Converts the offline analysis into the planner's packed beat map.
pub(crate) fn beat_map_from(
    analysis: &mr_audio::beatmap::BeatMap,
    track: &mr_providers::Track,
) -> BeatMap {
    BeatMap {
        duration: analysis.duration,
        grid_step: analysis.grid_step,
        section_steps: if analysis.section_steps.is_empty() {
            vec![analysis.grid_step.max(0.001)]
        } else {
            analysis.section_steps.clone()
        },
        camera_beats: analysis
            .camera_beats
            .iter()
            .map(|b| CameraBeat {
                time: b.time,
                strength: b.strength,
                confidence: b.confidence,
                impact: b.impact,
                low: b.low,
                body: b.body,
                snap: b.snap,
                combo: b.combo().to_string(),
                downbeat: b.combo_idx == 1,
                phrase: false,
                primary: b.primary(),
                camera: b.camera(),
                pulse: b.pulse(),
                dj: b.dj(),
                grid: b.grid(),
                kick_only: b.kick_only(),
                mass: b.mass,
                sharpness: b.sharpness,
                step: b.step,
            })
            .collect(),
        camera_beat_tuples: Some(analysis.camera_tuples()),
        pulse_beat_tuples: Some(analysis.pulse_tuples()),
        tempo_source: analysis.tempo_source.clone(),
        visual_beat_count: analysis.visual_beat_count,
        partial: false,
        partial_until_sec: 0.0,
        analyzed_at: 0.0,
        musical_profile: None,
        audio_metrics: None,
        track: Some(TrackMeta {
            id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            duration: analysis.duration,
        }),
        camelot: None,
        key: None,
        edge_evidence: None,
    }
}

/// Deck operations mapped onto the running audio engine.
pub(crate) struct EngineDeckControl<'a> {
    pub engine: &'a mr_audio::AudioEngine,
}

fn deck_id(name: &str) -> DeckId {
    if name.eq_ignore_ascii_case("A") {
        DeckId::A
    } else {
        DeckId::B
    }
}

fn gain_curve(name: &str) -> GainCurve {
    match name {
        "equal-power-in" | "equal-power-out" | "equal" => GainCurve::EqualPower,
        "cubic-out" | "ease-out" | "cubic" => GainCurve::CubicOut,
        "cubic-in" | "ease-in" => GainCurve::CubicIn,
        _ => GainCurve::Linear,
    }
}

impl DeckControl for EngineDeckControl<'_> {
    fn play(&mut self, deck: &str, at_sec: f64, initial_gain: f64) {
        let id = deck_id(deck);
        // Apply the entry gain before starting so the first samples are not
        // rendered at the deck's stale gain.
        self.engine
            .set_gain(id, initial_gain.clamp(0.0, 1.0) as f32, 0.0, GainCurve::Linear);
        self.engine.play_deck(id, at_sec);
    }

    fn stop(&mut self, deck: &str) {
        self.engine.stop_deck(deck_id(deck));
    }

    fn set_volume(&mut self, deck: &str, gain: f64, duration_ms: f64, curve: &str) {
        // Original cuefield crossfades use `sin/cos` over a smoothstepped
        // progress (`cuefieldRunEqualPowerCrossfade`), not the plain
        // equal-power curve, so the recipe's equal-power names map to it.
        let curve = match curve {
            "equal-power-in" | "equal-power-out" | "equal" => GainCurve::EqualPowerEased,
            other => gain_curve(other),
        };
        self.engine.set_gain(
            deck_id(deck),
            gain.clamp(0.0, 1.0) as f32,
            duration_ms.max(0.0) as f32,
            curve,
        );
    }

    fn handoff(&mut self) {
        self.engine.handoff();
    }

    fn set_rate(&mut self, deck: &str, rate: f64, _glide_ms: f64) {
        self.engine.set_rate(deck_id(deck), rate as f32);
    }

    fn set_filter(&mut self, deck: &str, kind: &str, value: f64, _duration_ms: f64) {
        let id = deck_id(deck);
        match kind {
            "none" | "off" | "" => {
                // Re-open the whole chain: highpass to its floor, shelves flat.
                self.engine.set_filter(id, FilterKind::Highpass, 20.0, 0.0, 0.7);
                self.engine.set_filter(id, FilterKind::Lowshelf, 180.0, 0.0, 0.7);
                self.engine.set_filter(id, FilterKind::Peaking, 1200.0, 0.0, 0.72);
                self.engine.set_filter(id, FilterKind::Highshelf, 5200.0, 0.0, 0.7);
            }
            "highpass" => {
                // The original cuefield filter is a sweeping highpass; move
                // the 20 Hz stage up to the requested corner.
                let freq = (value.max(20.0)).min(8000.0) as f32;
                self.engine
                    .set_filter(id, FilterKind::Highpass, freq, 0.0, 0.7);
            }
            "lowshelf" => {
                self.engine
                    .set_filter(id, FilterKind::Lowshelf, 180.0, value as f32, 0.7);
            }
            "peaking" => {
                self.engine
                    .set_filter(id, FilterKind::Peaking, 1200.0, value as f32, 0.72);
            }
            "highshelf" => {
                self.engine
                    .set_filter(id, FilterKind::Highshelf, 5200.0, value as f32, 0.7);
            }
            _ => {}
        }
    }

    fn set_echo(
        &mut self,
        deck: &str,
        enabled: bool,
        feedback: f64,
        wet: f64,
        delay_beats: f64,
        bpm: f64,
        _tail_ms: f64,
    ) {
        let id = deck_id(deck);
        if enabled {
            let bpm = if bpm > 0.0 { bpm } else { 120.0 };
            let delay = (delay_beats.max(0.0) * 60.0 / bpm) as f32;
            self.engine.set_echo_delay(id, delay);
            self.engine
                .set_echo(id, feedback as f32, wet as f32);
        } else {
            self.engine.set_echo(id, 0.0, 0.0);
        }
    }

    fn set_loop(
        &mut self,
        deck: &str,
        enabled: bool,
        start_at: f64,
        bpm: f64,
        loop_beats: f64,
        slip: bool,
    ) {
        // The deck engine has no loop-region support yet; the source-loop
        // recipe therefore degrades to the plain overlap. Keep the intent
        // visible in the log so the gap is diagnosable.
        tracing::debug!(
            deck,
            enabled,
            start_at,
            bpm,
            loop_beats,
            slip,
            "cuefield loop op not supported by the deck engine; skipping"
        );
    }

    fn set_bass(&mut self, deck: &str, value: f64, _duration_ms: f64) {
        // Map the 0..1 bass knob onto the lowshelf gain (1.0 = 0 dB,
        // 0.0 = -12 dB), matching the original bass-node gain range.
        let gain_db = ((value.clamp(0.0, 1.0) - 1.0) * 12.0) as f32;
        self.engine
            .set_filter(deck_id(deck), FilterKind::Lowshelf, 180.0, gain_db, 0.7);
    }

    fn duck(
        &mut self,
        deck: &str,
        bpm: f64,
        depth: f64,
        pulses: f64,
        beats: f64,
        attack_ms: f64,
        hold_ms: f64,
        release_ms: f64,
    ) {
        // No sample-accurate duck automation on the deck bus yet; the
        // outgoing deck already fades through its volume actions, so the
        // pump is skipped. Logged for diagnosability.
        tracing::debug!(
            deck, bpm, depth, pulses, beats, attack_ms, hold_ms, release_ms,
            "cuefield duck op not supported by the deck engine; skipping"
        );
    }

    fn spectrum(&mut self, deck: &str, low: f64, mid: f64, high: f64, duration_ms: f64) {
        // Three-band gain mapping onto the shelf/bell chain. The ramp is
        // applied immediately (the deck engine ramps only volume).
        let _ = duration_ms;
        let id = deck_id(deck);
        let to_db = |v: f64| ((v.clamp(0.0, 1.0) - 1.0) * 12.0) as f32;
        self.engine
            .set_filter(id, FilterKind::Lowshelf, 180.0, to_db(low), 0.7);
        self.engine
            .set_filter(id, FilterKind::Peaking, 1200.0, to_db(mid), 0.72);
        self.engine
            .set_filter(id, FilterKind::Highshelf, 5200.0, to_db(high), 0.7);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deck_names_map() {
        assert_eq!(deck_id("A"), DeckId::A);
        assert_eq!(deck_id("B"), DeckId::B);
        assert_eq!(deck_id("b"), DeckId::B);
    }

    #[test]
    fn curve_names_map() {
        assert_eq!(gain_curve("equal-power-in"), GainCurve::EqualPower);
        assert_eq!(gain_curve("equal-power-out"), GainCurve::EqualPower);
        assert_eq!(gain_curve(""), GainCurve::Linear);
        assert_eq!(gain_curve("cubic-out"), GainCurve::CubicOut);
        assert_eq!(gain_curve("cubic-in"), GainCurve::CubicIn);
    }
}
