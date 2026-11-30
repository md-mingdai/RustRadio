//! Port of cuefield/adapter-mineradio.js plus the packed beat-map JSON v1
//! normalization (tuple layout from the local beat cache):
//! `[time, strength, confidence, impact, low, body, snap, comboIdx, flags,
//!   mass, sharpness, step]`
//! with combos `['', 'downbeat', 'push', 'drop', 'rebound', 'accent']` and
//! flags bit 1 primary / 2 camera / 4 pulse / 8 dj / 16 grid / 32 kickOnly.

use serde::{Deserialize, Serialize};

use crate::numeric::{clamp01, median};
use crate::types::{Beat, TrackMeta, Window};

pub const MINERADIO_BEAT_COMBOS: [&str; 6] = ["", "downbeat", "push", "drop", "rebound", "accent"];

/// Exit selection bias (server default: late).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExitBias {
    #[default]
    Late,
    Neutral,
}

pub const FLAG_PRIMARY: i64 = 1;
pub const FLAG_CAMERA: i64 = 2;
pub const FLAG_PULSE: i64 = 4;
pub const FLAG_DJ: i64 = 8;
pub const FLAG_GRID: i64 = 16;
pub const FLAG_KICK_ONLY: i64 = 32;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct BeatMap {
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub grid_step: f64,
    #[serde(default)]
    pub section_steps: Vec<f64>,
    #[serde(default)]
    pub camera_beats: Vec<CameraBeat>,
    /// Raw v1 tuples (used when `camera_beats` is empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_beat_tuples: Option<Vec<BeatTuple>>,
    #[serde(default)]
    pub pulse_beat_tuples: Option<Vec<BeatTuple>>,
    #[serde(default)]
    pub tempo_source: String,
    #[serde(default)]
    pub visual_beat_count: usize,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub partial_until_sec: f64,
    #[serde(default)]
    pub analyzed_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub musical_profile: Option<crate::types::MusicalProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_metrics: Option<crate::types::AudioMetrics>,
    /// Optional metadata for the track (title/artist/id) used by the bridge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<TrackMeta>,
    /// Pre-analyzed compatibility data (camelot/key strings), kept for parity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camelot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Measured audible edges of the cached file (JS: `map.edgeEvidence`,
    /// consumed by mineradio-bridge.js `cachedEdgeEvidence`).
    #[serde(default, alias = "edgeEvidence", skip_serializing_if = "Option::is_none")]
    pub edge_evidence: Option<EdgeEvidence>,
}

/// Audible-edge measurement stored alongside a beat map (JS
/// `edgeEvidence`): where sound actually starts/ends inside the container.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct EdgeEvidence {
    #[serde(default)]
    pub audible_start: Option<f64>,
    #[serde(default)]
    pub audible_end: Option<f64>,
    #[serde(default)]
    pub container_end: Option<f64>,
    #[serde(default)]
    pub confidence: Option<f64>,
}

/// Raw beat tuple as stored in packed beat-map JSON v1.
pub type BeatTuple = [f64; 12];

/// High-level camera beat input (already unpacked by the caller).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CameraBeat {
    pub time: f64,
    #[serde(default = "default_strength")]
    pub strength: f64,
    #[serde(default = "default_strength")]
    pub confidence: f64,
    #[serde(default)]
    pub impact: f64,
    #[serde(default)]
    pub low: f64,
    #[serde(default)]
    pub body: f64,
    #[serde(default)]
    pub snap: f64,
    #[serde(default)]
    pub combo: String,
    #[serde(default)]
    pub downbeat: bool,
    #[serde(default)]
    pub phrase: bool,
    #[serde(default = "default_true")]
    pub primary: bool,
    #[serde(default = "default_true")]
    pub camera: bool,
    #[serde(default = "default_true")]
    pub pulse: bool,
    #[serde(default)]
    pub dj: bool,
    #[serde(default)]
    pub grid: bool,
    #[serde(default)]
    pub kick_only: bool,
    #[serde(default)]
    pub mass: f64,
    #[serde(default)]
    pub sharpness: f64,
    #[serde(default)]
    pub step: f64,
}

fn default_strength() -> f64 {
    0.5
}
fn default_true() -> bool {
    true
}

impl CameraBeat {
    fn from_tuple(raw: &BeatTuple, grid_step: f64) -> Self {
        let flags = raw[8].round().max(0.0) as i64;
        let combo_index = (raw[7].round().max(0.0)) as usize;
        let combo = MINERADIO_BEAT_COMBOS
            .get(combo_index.min(MINERADIO_BEAT_COMBOS.len() - 1))
            .copied()
            .unwrap_or("");
        let strength = raw[1];
        CameraBeat {
            time: raw[0],
            strength,
            confidence: raw[2],
            impact: if raw[3] != 0.0 { raw[3] } else { if strength != 0.0 { strength } else { 0.25 } },
            low: if raw[4] != 0.0 { raw[4] } else { raw[9] },
            body: raw[5],
            snap: if raw[6] != 0.0 { raw[6] } else { raw[10] },
            combo: combo.to_string(),
            downbeat: combo == "downbeat",
            phrase: false,
            primary: flags & FLAG_PRIMARY != 0,
            camera: flags & FLAG_CAMERA != 0,
            pulse: flags & FLAG_PULSE != 0,
            dj: flags & FLAG_DJ != 0,
            grid: flags & FLAG_GRID != 0,
            kick_only: flags & FLAG_KICK_ONLY != 0,
            mass: raw[9],
            sharpness: raw[10],
            step: if raw[11] != 0.0 { raw[11] } else { grid_step },
        }
    }
}

impl BeatMap {
    /// Expand raw tuples into `camera_beats` when only the packed form is
    /// present. Mirrors normalizeBeatEvent for the array layout.
    pub fn expand_tuples(&mut self) {
        if self.camera_beats.is_empty() {
            let grid_step = self.grid_step;
            if let Some(tuples) = &self.camera_beat_tuples {
                let expanded: Vec<CameraBeat> = tuples
                    .iter()
                    .map(|raw| CameraBeat::from_tuple(raw, grid_step))
                    .collect();
                self.camera_beats = expanded;
            }
        }
    }

    pub fn camera_times_sorted(&self) -> Vec<f64> {
        let mut times: Vec<f64> = self.camera_beats.iter().map(|b| b.time).collect();
        times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        times
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct BeatGridQuality {
    pub step: f64,
    pub tempo_stability: f64,
    pub beat_confidence: f64,
    pub downbeat_stability: f64,
    pub data_confidence: f64,
}

pub fn beat_grid_quality(
    beats: &[Beat],
    grid_step: f64,
    downbeats: &[Beat],
    partial: bool,
) -> BeatGridQuality {
    let mut intervals = Vec::new();
    for pair in beats.windows(2) {
        let delta = pair[1].time - pair[0].time;
        if delta > 0.18 && delta < 1.8 {
            intervals.push(delta);
        }
    }
    let step = if grid_step > 0.0 {
        grid_step
    } else {
        median(&intervals).unwrap_or(0.0)
    };
    let deviations: Vec<f64> = intervals.iter().map(|value| (value - step).abs()).collect();
    let relative_mad = if step > 0.0 {
        median(&deviations).unwrap_or(0.0) / step
    } else {
        1.0
    };
    let tempo_stability = clamp01(1.0 - relative_mad / 0.12);
    let confidence = if beats.is_empty() {
        0.0
    } else {
        clamp01(beats.iter().map(|b| clamp01(b.confidence)).sum::<f64>() / beats.len() as f64)
    };
    let mut downbeat_intervals = Vec::new();
    for pair in downbeats.windows(2) {
        let delta = pair[1].time - pair[0].time;
        if delta > 0.0 {
            downbeat_intervals.push(delta);
        }
    }
    let expected_bar = if step > 0.0 { step * 4.0 } else { 0.0 };
    let downbeat_error = if expected_bar > 0.0 && !downbeat_intervals.is_empty() {
        let errors: Vec<f64> = downbeat_intervals
            .iter()
            .map(|value| (value - expected_bar).abs() / expected_bar)
            .collect();
        median(&errors).unwrap_or(0.0)
    } else {
        1.0
    };
    let downbeat_stability = clamp01(1.0 - downbeat_error / 0.18);
    let enough_beats = clamp01(beats.len() as f64 / 48.0);
    let range_valid = if step >= 0.3 && step <= 1.0 { 1.0 } else { 0.0 };
    let partial_penalty = if partial { 0.72 } else { 1.0 };
    BeatGridQuality {
        step,
        tempo_stability,
        beat_confidence: confidence,
        downbeat_stability,
        data_confidence: clamp01(
            (tempo_stability * 0.36 + confidence * 0.22 + downbeat_stability * 0.24 + enough_beats * 0.18)
                * range_valid
                * partial_penalty,
        ),
    }
}

pub fn normalize_windows(windows: &[Window]) -> Vec<Window> {
    let mut out: Vec<Window> = windows
        .iter()
        .map(|w| Window {
            start: w.start.max(0.0),
            end: w.end.max(0.0),
            value: w.value,
        })
        .filter(|w| w.end > w.start)
        .collect();
    out.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// Normalize a beat map into the analysis shape: sorted `Vec<Beat>`,
/// explicit-meter-aware downbeats, quality metrics and energy curves.
pub fn normalize_beat_map(track: &TrackMeta, map: &BeatMap) -> NormalizedAnalysis {
    let mut map = map.clone();
    map.expand_tuples();
    let grid_step = map.grid_step;
    let mut beats: Vec<Beat> = map
        .camera_beats
        .iter()
        .enumerate()
        .map(|(index, raw)| to_beat(raw, index, grid_step))
        .filter(|beat| beat.time.is_finite())
        .collect();
    beats.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
    for (index, beat) in beats.iter_mut().enumerate() {
        beat.index = index;
    }
    let mut grid_beats: Vec<Beat> = beats.clone();
    for (index, beat) in grid_beats.iter_mut().enumerate() {
        beat.index = index;
    }

    let last_time = beats.last().map(|b| b.time).unwrap_or(0.0);
    let duration = if map.duration != 0.0 {
        map.duration
    } else if track.duration != 0.0 {
        track.duration
    } else if !beats.is_empty() {
        last_time
    } else {
        0.0
    };

    let has_explicit_meter = beats.iter().any(|b| b.downbeat || b.phrase || !b.combo.is_empty());
    let downbeat_indices: Vec<usize> = beats
        .iter()
        .enumerate()
        .filter(|(index, beat)| {
            beat.downbeat || beat.phrase || beat.combo == "downbeat" || (!has_explicit_meter && grid_step > 0.0 && index % 4 == 0)
        })
        .map(|(index, _)| index)
        .collect();
    let downbeats: Vec<Beat> = downbeat_indices.iter().map(|&i| beats[i].clone()).collect();

    let quality = beat_grid_quality(&beats, grid_step, &downbeats, map.partial);
    let phrase_boundaries: Vec<crate::types::Downbeat> = downbeats
        .iter()
        .map(|beat| crate::types::Downbeat {
            time: beat.time,
            confidence: beat.confidence.max(beat.strength),
            energy: 0.0,
        })
        .collect();
    let has_key_data = map.camelot.is_some() || map.key.is_some();
    let vocal_windows = Vec::new(); // vocal windows come from LRC in the bridge
    let effective_grid_step = if quality.step > 0.0 { quality.step } else { grid_step };
    let bpm = if effective_grid_step > 0.0 { 60.0 / effective_grid_step } else { 0.0 };

    NormalizedAnalysis {
        track: TrackMeta {
            duration,
            ..track.clone()
        },
        beats,
        downbeats,
        grid_beats,
        phrase_boundaries,
        grid_step: effective_grid_step,
        bpm,
        has_key_data,
        has_vocal_data: false,
        vocal_windows,
        quality,
        musical_profile: map.musical_profile.clone(),
        audio_metrics: map.audio_metrics.clone(),
        partial: map.partial,
    }
}

fn to_beat(raw: &CameraBeat, index: usize, grid_step: f64) -> Beat {
    let combo = raw.combo.clone();
    Beat {
        time: raw.time,
        index,
        strength: raw.strength,
        confidence: raw.confidence,
        impact: if raw.impact != 0.0 {
            raw.impact
        } else if raw.strength != 0.0 {
            raw.strength
        } else {
            0.25
        },
        low: raw.low,
        body: raw.body,
        snap: raw.snap,
        combo: combo.clone(),
        downbeat: raw.downbeat || combo == "downbeat",
        phrase: raw.phrase,
        primary: raw.primary,
        camera: raw.camera,
        pulse: raw.pulse,
        dj: raw.dj,
        grid: raw.grid,
        kick_only: raw.kick_only,
        mass: raw.mass,
        sharpness: raw.sharpness,
        step: if raw.step != 0.0 { raw.step } else { grid_step },
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NormalizedAnalysis {
    pub track: TrackMeta,
    pub beats: Vec<Beat>,
    pub downbeats: Vec<Beat>,
    pub grid_beats: Vec<Beat>,
    pub phrase_boundaries: Vec<crate::types::Downbeat>,
    pub grid_step: f64,
    pub bpm: f64,
    pub has_key_data: bool,
    pub has_vocal_data: bool,
    pub vocal_windows: Vec<Window>,
    pub quality: BeatGridQuality,
    pub musical_profile: Option<crate::types::MusicalProfile>,
    pub audio_metrics: Option<crate::types::AudioMetrics>,
    pub partial: bool,
}
