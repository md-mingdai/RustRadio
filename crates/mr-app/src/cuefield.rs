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

/// On-disk beat-analysis cache (the original keeps one too): keyed by
/// source + track id under `<config>/RustRadio/beats/`. A corrupt or
/// mismatched entry simply falls through to a fresh analysis.
fn beat_cache_path(track: &mr_providers::Track) -> Option<std::path::PathBuf> {
    let dir = crate::persist::config_dir()?.join("beats");
    let key: String = track
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if key.is_empty() {
        return None;
    }
    Some(dir.join(format!(
        "{}-{key}.json",
        track.source.tag().to_ascii_lowercase()
    )))
}

/// Decodes + analyzes a side's bytes, reusing the cached analysis when the
/// file already has one.
fn analyze_with_cache(
    track: &mr_providers::Track,
    bytes: &Arc<Vec<u8>>,
) -> Result<mr_audio::beat::BeatAnalysis, String> {
    let path = beat_cache_path(track);
    if let Some(path) = &path {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(cached) = serde_json::from_str::<mr_audio::beat::BeatAnalysis>(&text) {
                tracing::info!(path = %path.display(), "beat map cache hit");
                return Ok(cached);
            }
        }
    }
    let (samples, rate) =
        mr_audio::decode_bytes((**bytes).clone()).map_err(|e| format!("解码失败：{e}"))?;
    let analysis = mr_audio::beat::analyze_beats(&samples, rate);
    if let Some(path) = &path {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string(&analysis) {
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
pub(crate) fn beat_map_from(    analysis: &mr_audio::beat::BeatAnalysis,
    track: &mr_providers::Track,
) -> BeatMap {
    BeatMap {
        duration: analysis.duration_sec,
        grid_step: analysis.grid_step,
        section_steps: vec![analysis.grid_step.max(0.001)],
        camera_beats: analysis
            .beats
            .iter()
            .map(|b| CameraBeat {
                time: b.time,
                strength: b.strength,
                confidence: b.confidence,
                impact: b.impact,
                low: b.low,
                body: b.body,
                snap: b.snap,
                combo: b.combo.clone(),
                downbeat: b.downbeat,
                phrase: b.phrase,
                primary: b.primary,
                camera: b.camera,
                pulse: b.pulse,
                dj: b.dj,
                grid: b.grid,
                kick_only: b.kick_only,
                mass: b.mass,
                sharpness: b.sharpness,
                step: b.step,
            })
            .collect(),
        camera_beat_tuples: None,
        pulse_beat_tuples: None,
        tempo_source: "offline-autocorrelation".to_string(),
        visual_beat_count: analysis.beats.len(),
        partial: false,
        partial_until_sec: 0.0,
        analyzed_at: 0.0,
        musical_profile: None,
        audio_metrics: None,
        track: Some(TrackMeta {
            id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            duration: analysis.duration_sec,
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
