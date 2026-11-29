//! Shared data model for the cuefield planner (JS numeric semantics: all
//! values are f64, Math.round = f64::round, half-away-from-zero).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TrackMeta {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub duration: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Beat {
    pub time: f64,
    pub index: usize,
    #[serde(default)]
    pub strength: f64,
    #[serde(default = "default_half")]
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

fn default_half() -> f64 {
    0.5
}
fn default_true() -> bool {
    true
}

impl Beat {
    pub fn beat_energy(&self) -> f64 {
        self.impact.max(self.strength).max(self.body).max(self.snap).max(self.low)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Window {
    pub start: f64,
    pub end: f64,
    #[serde(default)]
    pub value: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Bar {
    pub index: usize,
    pub start: f64,
    pub end: f64,
    #[serde(default)]
    pub energy: f64,
    #[serde(default)]
    pub low_density: f64,
    #[serde(default)]
    pub body_density: f64,
    #[serde(default)]
    pub snap_density: f64,
    #[serde(default)]
    pub beat_stability: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Phrase {
    pub index: usize,
    pub start: f64,
    pub end: f64,
    #[serde(default)]
    pub bars: f64,
    #[serde(default)]
    pub energy: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Downbeat {
    pub time: f64,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub energy: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct GridQuality {
    pub downbeat_count: usize,
    pub downbeat_confidence: f64,
    pub beat_stability: f64,
    pub timing_stability: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct AudioMetrics {
    #[serde(default)]
    pub short_term_lufs: Option<f64>,
    #[serde(default)]
    pub true_peak_dbtp: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CueProfile {
    pub track: TrackMeta,
    pub duration: f64,
    pub bpm: f64,
    pub grid_step: f64,
    pub beats: Vec<Beat>,
    pub downbeats: Vec<Downbeat>,
    pub bars: Vec<Bar>,
    pub grid_quality: GridQuality,
    pub phrases: Vec<Phrase>,
    pub cue_points: CuePoints,
    pub windows: ProfileWindows,
    pub candidates: Vec<Candidate>,
    #[serde(default)]
    pub musical_profile: Option<MusicalProfile>,
    #[serde(default)]
    pub audio_metrics: AudioMetrics,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct CuePoints {
    pub intro_start: f64,
    pub intro_end: f64,
    pub first_strong_downbeat: f64,
    pub outro_start: f64,
    pub outro_end: f64,
    pub last_safe_phrase_end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ProfileWindows {
    pub energy: Vec<Window>,
    pub bass: Vec<Window>,
    pub vocal: Vec<Window>,
}

/// Structural candidate (exit/entry/avoid-exit). Mirrors the JS plain
/// objects flowing between section-candidates, structure-map and planners.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Candidate {
    #[serde(rename = "type")]
    pub kind: String,
    pub role: String,
    #[serde(default)]
    pub source: String,
    #[serde(default = "nan")]
    pub time: f64,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolves_to: Option<ResolveTo>,
    #[serde(default)]
    pub energy_before: f64,
    #[serde(default)]
    pub energy_after: f64,
    #[serde(default)]
    pub vocal_density: f64,
    #[serde(default)]
    pub low_density: f64,
    #[serde(default)]
    pub beat_stability: f64,
    #[serde(default)]
    pub play_from: f64,
    #[serde(default = "nan")]
    pub landing_at: f64,
    #[serde(default)]
    pub landing_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    #[serde(default)]
    pub exit_ratio: f64,
    #[serde(default)]
    pub late_penalty: f64,
    #[serde(default)]
    pub repeats: usize,
}

fn nan() -> f64 {
    f64::NAN
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ResolveTo {
    #[serde(rename = "type")]
    pub kind: String,
    pub time: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Evidence {
    #[serde(default)]
    pub repeated_line_count: f64,
    #[serde(default)]
    pub repeated_block_count: f64,
    #[serde(default)]
    pub energy_lift: f64,
    #[serde(default)]
    pub sustained_energy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct StructureMap {
    pub duration: f64,
    pub structure_source: String,
    pub structure_confidence: f64,
    pub protected_until: f64,
    pub sections: Vec<Candidate>,
    pub vocal_windows: Vec<Window>,
    pub exit_candidates: Vec<Candidate>,
    pub entry_candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Evaluation {
    pub recipe: String,
    pub score: f64,
    pub tier: String,
    pub dimensions: Dimensions,
    pub reasons: Vec<String>,
    pub risks: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct Dimensions {
    pub pair_compatibility: f64,
    pub exit_suitability: f64,
    pub entry_promise: f64,
    pub lyric_handoff: f64,
    pub directionality: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_compatibility: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct RoutePolicy {
    pub route: String,
    pub compatibility_class: String,
    pub contrast_direction: String,
    pub preferred_exit_range: Vec<f64>,
    pub entry_policy: String,
    pub overlap_class: String,
    pub recipe: String,
    pub reasons: Vec<String>,
    #[serde(default)]
    pub metrics: Metrics,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct Metrics {
    #[serde(default = "nan")]
    pub from_snap: f64,
    #[serde(default = "nan")]
    pub to_snap: f64,
    #[serde(default = "nan")]
    pub snap_delta: f64,
    #[serde(default = "nan")]
    pub energy_delta: f64,
    #[serde(default)]
    pub tempo_delta: f64,
    #[serde(default)]
    pub tempo_known: f64,
    #[serde(default)]
    pub directionality_mismatch: f64,
}

// Musical profile (subset used for compatibility evidence).
pub const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MusicalKey {
    pub root: usize,
    pub mode: String,
    pub name: String,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MusicalProfile {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub note_count: f64,
    #[serde(default)]
    pub note_density: f64,
    #[serde(default)]
    pub pitch_class_profile: Vec<f64>,
    #[serde(default)]
    pub key: Option<MusicalKey>,
    #[serde(default)]
    pub interval_profile: Vec<f64>,
    #[serde(default)]
    pub melody_contour: Vec<f64>,
    #[serde(default)]
    pub pitch_range: f64,
    #[serde(default)]
    pub confidence: f64,
    /// Local windows for `compareLocalMusicalWindows` (start, duration,
    /// confidence, noteCount, pitchClassProfile, intervalProfile).
    #[serde(default)]
    pub windows: Vec<MusicalWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MusicalWindow {
    pub start: f64,
    pub duration: f64,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub note_count: f64,
    #[serde(default)]
    pub pitch_class_profile: Vec<f64>,
    #[serde(default)]
    pub interval_profile: Vec<f64>,
}

// ---- timeline ----

pub const ACTION_FIELDS: [&str; 29] = [
    "t", "deck", "op", "at", "volume", "value", "duration", "curve", "type", "bpm", "delay_beats",
    "feedback", "wet", "tail_ms", "depth", "pulses", "beats", "attack", "hold", "release", "low",
    "mid", "high", "enabled", "start_at", "loop_beats", "slip", "optional_when_late", "max_late_ms",
];

/// Timeline action. Field names are snake_case equivalents of the JS op
/// payloads; all optional numeric/string payloads are flattened through a
/// generic serde map so arbitrary recipes serialize losslessly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TimelineAction {
    pub t: f64,
    pub deck: String,
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub filter_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_beats: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pulses: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beats: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attack: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_beats: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slip: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional_when_late: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_late_ms: Option<f64>,
}

impl TimelineAction {
    /// Convenience builder used by the recipe constructors.
    pub fn new(t: f64, deck: &str, op: &str) -> Self {
        Self {
            t,
            deck: deck.to_string(),
            op: op.to_string(),
            at: None,
            volume: None,
            value: None,
            duration: None,
            curve: None,
            filter_type: None,
            bpm: None,
            delay_beats: None,
            feedback: None,
            wet: None,
            tail_ms: None,
            depth: None,
            pulses: None,
            beats: None,
            attack: None,
            hold: None,
            release: None,
            low: None,
            mid: None,
            high: None,
            enabled: None,
            start_at: None,
            loop_beats: None,
            slip: None,
            optional_when_late: None,
            max_late_ms: None,
        }
    }
}

/// Overlap contract for a recipe ({min,max} audible overlap seconds).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct OverlapContract {
    pub min: f64,
    pub max: f64,
}
