//! Cinematic beat map types and the v1 cache layout.
//!
//! Port of the beat-map model in `public/js/modules/03-beat/` (the map the
//! audio worker posts back to the main thread and caches under
//! `beatmaps/<key>-<sha1>.json`). Events travel as 12-number tuples
//! `[time, strength, confidence, impact, low, body, snap, comboIdx, flags,
//! mass, sharpness, step]`; combos are `['', 'downbeat', 'push', 'drop',
//! 'rebound', 'accent']`.

use serde::{Deserialize, Serialize};

pub const COMBO_NAMES: [&str; 6] = ["", "downbeat", "push", "drop", "rebound", "accent"];

pub const FLAG_PRIMARY: u8 = 1;
pub const FLAG_CAMERA: u8 = 2;
pub const FLAG_PULSE: u8 = 4;
pub const FLAG_DJ: u8 = 8;
pub const FLAG_GRID: u8 = 16;
pub const FLAG_KICK_ONLY: u8 = 32;

/// One beat event (the tuple's Rust shape).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BeatEvent {
    pub time: f64,
    pub strength: f64,
    pub confidence: f64,
    pub impact: f64,
    pub low: f64,
    pub body: f64,
    pub snap: f64,
    /// Index into [`COMBO_NAMES`].
    pub combo_idx: u8,
    pub flags: u8,
    pub mass: f64,
    pub sharpness: f64,
    pub step: f64,
}

impl BeatEvent {
    pub fn primary(&self) -> bool {
        self.flags & FLAG_PRIMARY != 0
    }
    pub fn camera(&self) -> bool {
        self.flags & FLAG_CAMERA != 0
    }
    pub fn pulse(&self) -> bool {
        self.flags & FLAG_PULSE != 0
    }
    pub fn dj(&self) -> bool {
        self.flags & FLAG_DJ != 0
    }
    pub fn grid(&self) -> bool {
        self.flags & FLAG_GRID != 0
    }
    pub fn kick_only(&self) -> bool {
        self.flags & FLAG_KICK_ONLY != 0
    }
    pub fn combo(&self) -> &'static str {
        COMBO_NAMES
            .get(self.combo_idx as usize)
            .copied()
            .unwrap_or("")
    }

    /// v1 tuple form used by the cache and the cuefield bridge.
    pub fn to_tuple(self) -> [f64; 12] {
        [
            self.time,
            self.strength,
            self.confidence,
            self.impact,
            self.low,
            self.body,
            self.snap,
            self.combo_idx as f64,
            self.flags as f64,
            self.mass,
            self.sharpness,
            self.step,
        ]
    }

    /// Parses one v1 tuple, tolerating missing entries.
    pub fn from_tuple(t: &[f64]) -> Self {
        let get = |i: usize| t.get(i).copied().unwrap_or(0.0);
        Self {
            time: get(0),
            strength: get(1),
            confidence: get(2),
            impact: get(3),
            low: get(4),
            body: get(5),
            snap: get(6),
            combo_idx: (get(7).round().max(0.0) as usize).min(COMBO_NAMES.len() - 1) as u8,
            flags: (get(8).round().max(0.0) as usize).min(63) as u8,
            mass: get(9),
            sharpness: get(10),
            step: get(11),
        }
    }
}

/// The full map handed to the runtime (original `beatMap` object).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeatMap {
    /// Low-band kick candidates before electrode filtering.
    #[serde(default)]
    pub kicks: Vec<BeatEvent>,
    /// Every beat on the grid.
    #[serde(default)]
    pub beats: Vec<BeatEvent>,
    /// Beats that drive the pulse envelope.
    #[serde(default)]
    pub pulse_beats: Vec<BeatEvent>,
    /// Beats that drive the camera schedule.
    #[serde(default)]
    pub camera_beats: Vec<BeatEvent>,
    #[serde(default)]
    pub grid_step: f64,
    #[serde(default)]
    pub tempo_source: String,
    /// `mr` / `dj` / `sunset-boulevard-soft-groove`.
    #[serde(default)]
    pub analysis_profile: String,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub visual_beat_count: usize,
}

impl BeatMap {
    pub fn is_empty(&self) -> bool {
        self.camera_beats.is_empty() && self.pulse_beats.is_empty()
    }

    /// Packed camera-tuple list (v1 cache / cuefield bridge).
    pub fn camera_tuples(&self) -> Vec<[f64; 12]> {
        self.camera_beats.iter().map(|b| b.to_tuple()).collect()
    }

    pub fn pulse_tuples(&self) -> Vec<[f64; 12]> {
        self.pulse_beats.iter().map(|b| b.to_tuple()).collect()
    }

    /// Rebuilds a map from packed tuples (cache read).
    pub fn from_tuples(
        camera: &[[f64; 12]],
        pulse: &[[f64; 12]],
        grid_step: f64,
        duration: f64,
        tempo_source: &str,
        analysis_profile: &str,
    ) -> Self {
        let camera_beats: Vec<BeatEvent> =
            camera.iter().map(|t| BeatEvent::from_tuple(t)).collect();
        let pulse_beats: Vec<BeatEvent> = pulse.iter().map(|t| BeatEvent::from_tuple(t)).collect();
        Self {
            beats: camera_beats.clone(),
            kicks: Vec::new(),
            visual_beat_count: camera_beats.len(),
            pulse_beats,
            camera_beats,
            grid_step,
            tempo_source: tempo_source.to_string(),
            analysis_profile: analysis_profile.to_string(),
            duration,
        }
    }
}
