//! Cinematic beat map types and the offline analysis ported from
//! `public/js/modules/03-beat/01-audio-beat-analysis.js`.
//!
//! Two analyses run over a track:
//!
//! 1. **Local 4-band analysis** — four WebAudio-style band renders
//!    (38-155 / 130-420 / 420-2600 / 1800-9000 Hz), 10 ms frame RMS, onset
//!    envelopes, low-band peak picking with the 2.35σ / 120 ms rules and the
//!    strength/impact/confidence/tone formulas; a local tempo grid synthesizes
//!    ghost beats when the strong-beat spacing supports one.
//! 2. **`music-tempo` beat tracking** — the vendored worker bundle is the
//!    classic agent/IOI tracker (`calculateSF` → normalize → findPeaks →
//!    cluster IOIs → score clusters → agent beat tracking → `fillBeats`). This
//!    module re-implements that bundle step by step; when it yields ≥4 beats
//!    the phase-corrected grid replaces `cameraBeats` (tempoSource
//!    `music-tempo`), otherwise the local grid stands (`local`).
//!
//! The `sunset-boulevard-soft-groove` profile (title/artist containing
//! `日落大道` / `sunsetboulevard`) adds a soft-groove frame score, an extra
//! phase scan, local refinement and the sparse camera thinning / intro
//! pattern. Events travel as the v1 12-number tuples (see [`BeatEvent`]).

use serde::{Deserialize, Serialize};

use crate::biquad::Biquad;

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
    /// Groove evidence kept in memory only (the v1 tuple drops it, exactly
    /// like the original cache); used by the soft-groove sparse selection.
    #[serde(default, skip_serializing, skip_deserializing)]
    pub groove: f64,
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

    /// v1 tuple form used by the cache and the cuefield bridge. Values are
    /// rounded to three decimals like `localBeatRound`.
    pub fn to_tuple(self) -> [f64; 12] {
        let r = |v: f64| (v * 1000.0).round() / 1000.0;
        [
            r(self.time),
            r(self.strength),
            r(self.confidence),
            r(self.impact),
            r(self.low),
            r(self.body),
            r(self.snap),
            self.combo_idx as f64,
            self.flags as f64,
            r(self.mass),
            r(self.sharpness),
            r(self.step),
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
            groove: 0.0,
        }
    }

    fn with_flags(mut self, primary: bool, camera: bool, pulse: bool) -> Self {
        let mut flags = 0u8;
        if primary {
            flags |= FLAG_PRIMARY;
        }
        if camera {
            flags |= FLAG_CAMERA;
        }
        if pulse {
            flags |= FLAG_PULSE;
        }
        self.flags = flags;
        self
    }
}

/// The full map handed to the runtime (original `beatMap` object).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeatMap {
    /// Local candidate kick times (seconds) — `kicks` in the original.
    #[serde(default)]
    pub kicks: Vec<f64>,
    /// Every beat on the local grid (original `beats`).
    #[serde(default)]
    pub beats: Vec<BeatEvent>,
    #[serde(default)]
    pub pulse_beats: Vec<BeatEvent>,
    #[serde(default)]
    pub camera_beats: Vec<BeatEvent>,
    #[serde(default)]
    pub grid_step: f64,
    #[serde(default)]
    pub section_steps: Vec<f64>,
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

    pub fn camera_tuples(&self) -> Vec<[f64; 12]> {
        self.camera_beats.iter().map(|b| b.to_tuple()).collect()
    }

    pub fn pulse_tuples(&self) -> Vec<[f64; 12]> {
        self.pulse_beats.iter().map(|b| b.to_tuple()).collect()
    }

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
            kicks: camera_beats.iter().map(|b| b.time).collect(),
            visual_beat_count: camera_beats.len(),
            pulse_beats,
            camera_beats,
            grid_step,
            section_steps: Vec::new(),
            tempo_source: tempo_source.to_string(),
            analysis_profile: analysis_profile.to_string(),
            duration,
        }
    }
}

// ---------------------------------------------------------------------------
// profile
// ---------------------------------------------------------------------------

/// `analysisProfile` flags (`02-beat-camera-runtime.js:115-130`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnalysisProfile {
    pub soft_groove: bool,
    pub phase_scan: bool,
    pub local_refine: bool,
    pub sparse_camera: bool,
    pub intro_pattern: bool,
    pub id: &'static str,
}

impl AnalysisProfile {
    pub const DEFAULT: Self = Self {
        soft_groove: false,
        phase_scan: false,
        local_refine: false,
        sparse_camera: false,
        intro_pattern: false,
        id: "default",
    };
    pub const SOFT_GROOVE: Self = Self {
        soft_groove: true,
        phase_scan: true,
        local_refine: true,
        sparse_camera: true,
        intro_pattern: true,
        id: "sunset-boulevard-soft-groove",
    };

    /// Matches `日落大道|sunsetboulevard` against lowercased, whitespace-free
    /// `title + ' ' + artist`.
    pub fn detect(title: &str, artist: &str) -> Self {
        let hay: String = format!("{title} {artist}")
            .to_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if hay.contains("日落大道") || hay.contains("sunsetboulevard") {
            Self::SOFT_GROOVE
        } else {
            Self::DEFAULT
        }
    }

    fn label(&self) -> &'static str {
        if self.soft_groove {
            "sunset-boulevard-soft-groove"
        } else {
            "default"
        }
    }
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

const FRAME_SEC: f64 = 0.010;

fn percentile(arr: &[f64], p: f64) -> f64 {
    if arr.is_empty() {
        return 0.001;
    }
    let mut copy = arr.to_vec();
    copy.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((copy.len() as f64 * p) as usize).min(copy.len() - 1);
    let v = copy[idx];
    if v.is_finite() { v } else { 0.001 }
}

fn band_at(arr: &[f64], f: usize) -> f64 {
    let n = arr.len();
    if n == 0 {
        return 0.0;
    }
    let at = |i: i64| arr[(i.clamp(0, n as i64 - 1)) as usize];
    (at(f as i64 - 1) + 2.0 * at(f as i64) + at(f as i64 + 1)) * 0.25
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    if values.len() % 2 == 0 {
        (values[mid - 1] + values[mid]) * 0.5
    } else {
        values[mid]
    }
}

/// `medianGap(times, min, max)`: median of finite consecutive gaps inside the
/// window.
fn median_gap(times: &[f64], min: f64, max: f64) -> f64 {
    let mut gaps: Vec<f64> = times
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|g| g.is_finite() && *g >= min && *g <= max)
        .collect();
    if gaps.is_empty() {
        return 0.0;
    }
    median(&mut gaps)
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// band rendering (WebAudio BiquadFilterNode semantics)
// ---------------------------------------------------------------------------

/// One WebAudio-style band: high-pass then low-pass, Q given in dB (the
/// WebAudio interpretation) converted to the RBJ linear Q.
fn render_band(mono: &[f32], sr: f64, hp_hz: f64, hp_q_db: f64, lp_hz: f64, lp_q_db: f64) -> Vec<f64> {
    let mut hp = Biquad::high_pass(sr, hp_hz, 10f64.powf(hp_q_db / 20.0));
    let mut lp = Biquad::low_pass(sr, lp_hz, 10f64.powf(lp_q_db / 20.0));
    let mut out = Vec::with_capacity(mono.len());
    for &s in mono {
        let v = s as f64;
        out.push(lp.tick(hp.tick(v)));
    }
    out
}

fn frame_energy(pcm: &[f64], win: usize) -> Vec<f64> {
    if win == 0 {
        return Vec::new();
    }
    let frames = pcm.len() / win;
    (0..frames)
        .map(|f| {
            let start = f * win;
            let sum: f64 = pcm[start..start + win].iter().map(|v| v * v).sum();
            (sum / win as f64).sqrt()
        })
        .collect()
}

fn onset_array(arr: &[f64]) -> Vec<f64> {
    let mut onset = vec![0.0; arr.len()];
    for i in 1..arr.len() {
        onset[i] = (arr[i] - arr[i - 1]).max(0.0);
    }
    onset
}

// ---------------------------------------------------------------------------
// local 4-band analysis
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct LocalBeat {
    frame: usize,
    time: f64,
    score: f64,
    strength: f64,
    confidence: f64,
    primary: bool,
    camera: bool,
    low: f64,
    body: f64,
    snap: f64,
    mass: f64,
    sharpness: f64,
    ghost: bool,
    drum_like: bool,
}

struct BandData {
    energy: Vec<f64>,
    body_energy: Vec<f64>,
    vocal_energy: Vec<f64>,
    snap_energy: Vec<f64>,
    onset: Vec<f64>,
    body_onset: Vec<f64>,
    vocal_onset: Vec<f64>,
    snap_onset: Vec<f64>,
    low_ref: f64,
    body_ref: f64,
    vocal_ref: f64,
    snap_ref: f64,
    low_onset_ref: f64,
    body_onset_ref: f64,
    vocal_onset_ref: f64,
    snap_onset_ref: f64,
    n_frames: usize,
}

fn band_data(mono: &[f32], sr: u32) -> BandData {
    let sr = sr as f64;
    let win = ((sr * FRAME_SEC).floor() as usize).max(1);
    let energy = frame_energy(&render_band(mono, sr, 38.0, 0.85, 155.0, 0.9), win);
    let body_energy = frame_energy(&render_band(mono, sr, 130.0, 0.85, 420.0, 0.9), win);
    let vocal_energy = frame_energy(&render_band(mono, sr, 420.0, 0.85, 2600.0, 0.9), win);
    let snap_energy = frame_energy(&render_band(mono, sr, 1800.0, 0.85, 9000.0, 0.9), win);
    let onset = onset_array(&energy);
    let body_onset = onset_array(&body_energy);
    let vocal_onset = onset_array(&vocal_energy);
    let snap_onset = onset_array(&snap_energy);
    let n_frames = energy
        .len()
        .min(body_energy.len())
        .min(vocal_energy.len())
        .min(snap_energy.len());
    BandData {
        low_ref: percentile(&energy, 0.86).max(0.0008),
        body_ref: percentile(&body_energy, 0.86).max(0.0008),
        vocal_ref: percentile(&vocal_energy, 0.86).max(0.0008),
        snap_ref: percentile(&snap_energy, 0.86).max(0.0008),
        low_onset_ref: percentile(&onset, 0.88).max(0.00025),
        body_onset_ref: percentile(&body_onset, 0.88).max(0.00025),
        vocal_onset_ref: percentile(&vocal_onset, 0.88).max(0.00025),
        snap_onset_ref: percentile(&snap_onset, 0.88).max(0.00025),
        energy,
        body_energy,
        vocal_energy,
        snap_energy,
        onset,
        body_onset,
        vocal_onset,
        snap_onset,
        n_frames,
    }
}

const WIN_N: usize = 50;
const MIN_KICK_FRAMES: usize = 12;

/// Low-band peak picking (`01-audio-beat-analysis.js:429-460`).
fn local_events(bands: &BandData, duration: f64) -> Vec<LocalBeat> {
    let n = bands.n_frames;
    if n <= WIN_N + 6 {
        return Vec::new();
    }
    let mut candidates: Vec<(usize, f64, f64)> = Vec::new(); // (frame, score, raw)
    let mut last_kick = -(WIN_N as i64);
    for f in WIN_N..n - 6 {
        let window = &bands.onset[f - WIN_N..f];
        let mean = window.iter().sum::<f64>() / WIN_N as f64;
        let mean_sq = window.iter().map(|v| v * v).sum::<f64>() / WIN_N as f64;
        let std = (mean_sq - mean * mean).max(0.0).sqrt();
        let thresh = mean + std * 2.35 + 0.0045;
        let o = bands.onset[f];
        if o > thresh
            && o > bands.onset[f - 1]
            && o >= bands.onset[f + 1]
            && f as i64 - last_kick >= MIN_KICK_FRAMES as i64
        {
            last_kick = f as i64;
            let score = (o - thresh) / (std + mean * 0.35).max(0.006);
            candidates.push((f, score, o));
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let scores: Vec<f64> = candidates.iter().map(|(_, s, _)| *s).collect();
    let p75 = percentile(&scores, 0.75);
    let p92_raw = percentile(&scores, 0.92);
    let p92 = if p92_raw <= 0.0 { 1.0f64.max(p75) } else { p92_raw };
    let mut out = Vec::with_capacity(candidates.len());
    for (frame, score, _) in candidates {
        let time = frame as f64 * FRAME_SEC;
        let low_tone = (band_at(&bands.energy, frame) / bands.low_ref).min(2.0);
        let body_tone = (band_at(&bands.body_energy, frame) / bands.body_ref).min(2.0);
        let vocal_tone = (band_at(&bands.vocal_energy, frame) / bands.vocal_ref).min(2.0);
        let snap_tone = (band_at(&bands.snap_energy, frame) / bands.snap_ref).min(2.0);
        let strength = ((score - p75 * 0.36) / (p92 - p75 * 0.36).max(0.001))
            .clamp(0.18, 1.0);
        let low_dominance =
            low_tone / (vocal_tone * 0.84 + body_tone * 0.36 + snap_tone * 0.10).max(0.001);
        let tone_total = (low_tone + body_tone * 0.72 + snap_tone * 0.58).max(0.001);
        let low_mix = low_tone / tone_total;
        let body_mix = body_tone * 0.72 / tone_total;
        let snap_mix = snap_tone * 0.58 / tone_total;
        let drum_like = low_tone > 0.38 && (low_mix > 0.42 || low_dominance > 0.72);
        let drum_like_final = drum_like;
        let sharpness = (snap_mix * 1.55 + strength * 0.10).clamp(0.08, 1.0);
        let mass = (low_mix * 0.72 + body_mix * 0.36 + strength * 0.20).clamp(0.25, 1.0);
        let confidence = (score / p92.max(0.001)).clamp(0.22, 1.0);
        let primary = drum_like && strength >= 0.50;
        let camera = drum_like && strength >= 0.42;
        out.push(LocalBeat {
            frame,
            time,
            score,
            strength,
            confidence,
            primary,
            camera,
            low: low_tone,
            body: body_tone,
            snap: snap_tone,
            mass,
            sharpness,
            ghost: false,
            drum_like: drum_like_final,
        });
    }
    let _ = duration;
    out
}

/// Local grid (`01-audio-beat-analysis.js:494-559`): median strong gap,
/// per-beat gridLike, then ghost synthesis when the spacing supports it.
fn local_grid(events: &mut [LocalBeat], bands: &BandData, duration: f64) -> Vec<LocalBeat> {
    let mut strong_times: Vec<f64> = events
        .iter()
        .filter(|e| e.drum_like && e.strength > 0.55)
        .map(|e| e.time)
        .collect();
    strong_times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut gaps: Vec<f64> = strong_times
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|g| (0.26..=0.86).contains(g))
        .collect();
    let grid_step = if gaps.is_empty() { 0.0 } else { median(&mut gaps) };
    for i in 0..events.len() {
        let prev_gap = if i > 0 { events[i].time - events[i - 1].time } else { 0.0 };
        let next_gap = if i + 1 < events.len() {
            events[i + 1].time - events[i].time
        } else {
            0.0
        };
        let grid_like = (grid_step > 0.0)
            && ((prev_gap - grid_step).abs() < grid_step * 0.32
                || (next_gap - grid_step).abs() < grid_step * 0.32);
        let threshold = if grid_like { 0.42 } else { 0.58 };
        events[i].primary = events[i].camera && events[i].strength >= threshold;
    }
    if !(0.38..=0.88).contains(&grid_step) || strong_times.len() < 4 {
        return events.to_vec();
    }
    let mut anchor = strong_times[0];
    while anchor - grid_step > 0.20 {
        anchor -= grid_step;
    }
    let window = (grid_step * 0.30).min(0.18);
    let mut out: Vec<LocalBeat> = Vec::new();
    let mut gt = anchor;
    while gt < duration - 0.05 {
        // Nearest local beat within the snap window.
        let nearest = events
            .iter()
            .filter(|e| (e.time - gt).abs() <= window)
            .min_by(|a, b| {
                (a.time - gt)
                    .abs()
                    .partial_cmp(&(b.time - gt).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .cloned();
        if let Some(mut beat) = nearest {
            if beat.camera {
                beat.primary = true;
                beat.strength = beat.strength.max(0.54);
                beat.confidence = beat.confidence.max(0.58);
            }
            out.push(beat);
        } else {
            let frame = (gt / FRAME_SEC).round().max(0.0) as usize;
            let low = (band_at(&bands.energy, frame) / bands.low_ref).min(2.0);
            let body = (band_at(&bands.body_energy, frame) / bands.body_ref).min(2.0);
            let snap = (band_at(&bands.snap_energy, frame) / bands.snap_ref).min(2.0);
            let tone_total = (low + body * 0.72 + snap * 0.58).max(0.001);
            let low_mix = low / tone_total;
            let body_mix = body * 0.72 / tone_total;
            let snap_mix = snap * 0.58 / tone_total;
            let vocal = (band_at(&bands.vocal_energy, frame) / bands.vocal_ref).min(2.0);
            let low_dominance = low / (vocal * 0.84 + body * 0.36 + snap * 0.10).max(0.001);
            if low > 0.38 && (low_mix > 0.42 || low_dominance > 0.72) {
                out.push(LocalBeat {
                    frame,
                    time: gt,
                    score: 0.0,
                    strength: 0.53,
                    confidence: 0.60,
                    primary: true,
                    camera: true,
                    low,
                    body,
                    snap,
                    mass: (low_mix * 0.72 + body_mix * 0.36 + 0.16).clamp(0.35, 0.82),
                    sharpness: (snap_mix * 1.25).clamp(0.08, 0.65),
                    ghost: true,
                    drum_like: true,
                });
            }
        }
        gt += grid_step;
    }
    out
}

// ---------------------------------------------------------------------------
// music-tempo port
// ---------------------------------------------------------------------------

/// The vendored `music-tempo` bundle, ported step by step.
mod music_tempo {
    use super::{clamp01, median_gap};
    use rustfft::num_complex::Complex;
    use rustfft::FftPlanner;

    fn hamming(n: usize) -> Vec<f64> {
        let scale = 1.0 / n as f64 / 0.54;
        let root = (n as f64).sqrt();
        let k = std::f64::consts::TAU / n as f64;
        (0..n)
            .map(|i| root * (scale * (25.0 / 46.0 - 21.0 / 46.0 * (k * i as f64).cos())))
            .collect()
    }

    /// `OnsetDetection.calculateSF`: spectral flux per hop.
    pub fn spectral_flux(mono: &[f32], sample_rate: u32, buffer: usize, hop: usize) -> Vec<f64> {
        let n = buffer.max(2);
        let hop = hop.max(1);
        let window = hamming(n);
        // The bundle prepends `n - hop` zeros; the extra leading frame
        // captures the attack of the first samples.
        let mut padded: Vec<f64> = vec![0.0; n - hop];
        padded.extend(mono.iter().map(|v| *v as f64));
        let rem = padded.len() % hop;
        if rem != 0 {
            padded.extend(std::iter::repeat_n(0.0, hop - rem));
        }
        let frames = mono.len().div_ceil(hop);
        let bins = n / 2 + 1;
        let mut planner = FftPlanner::<f64>::new();
        let fft = planner.plan_fft_forward(n);
        let mut prev = vec![0.0f64; bins];
        let mut out = Vec::with_capacity(frames);
        let mut buf: Vec<Complex<f64>> = vec![Complex::default(); n];
        for f in 0..frames {
            let start = f * hop;
            for i in 0..n {
                buf[i] = Complex::new(window[i] * padded[start + i], 0.0);
            }
            fft.process(&mut buf);
            let mut flux = 0.0;
            let mut mags = vec![0.0f64; bins];
            for x in 0..bins {
                let m = (buf[x].re * buf[x].re + buf[x].im * buf[x].im).sqrt();
                mags[x] = m;
                let d = m - prev[x];
                if d > 0.0 {
                    flux += d;
                }
            }
            out.push(flux);
            prev = mags;
        }
        let _ = sample_rate;
        out
    }

    /// `OnsetDetection.normalize`.
    pub fn normalize(data: &mut [f64]) {
        if data.is_empty() {
            return;
        }
        let len = data.len() as f64;
        let total: f64 = data.iter().sum();
        let total_sq: f64 = data.iter().map(|v| v * v).sum();
        let mean = total / len;
        let mut std = ((total_sq - total * mean) / len).sqrt();
        if std == 0.0 {
            std = 1.0;
        }
        for v in data.iter_mut() {
            *v = (*v - mean) / std;
        }
    }

    /// `OnsetDetection.findPeaks` (decayRate .84, window 6, mean multiplier
    /// 3, threshold .35).
    pub fn find_peaks(data: &[f64]) -> Vec<usize> {
        let r = data.len();
        let decay = 0.84f64;
        let window = 6usize;
        let mult = 3usize;
        let threshold = 0.35f64;
        let mut l = data.first().copied().unwrap_or(0.0);
        let mut peaks = Vec::new();
        for u in 0..r {
            l = decay * l + (1.0 - decay) * data[u];
            if data[u] < l {
                continue;
            }
            let mut lo = u.saturating_sub(window);
            let hi = (u + window + 1).min(r);
            if l < data[u] {
                l = data[u];
            }
            let mut is_peak = true;
            for d in lo..hi {
                if data[d] > data[u] {
                    is_peak = false;
                }
            }
            if !is_peak {
                continue;
            }
            lo = u.saturating_sub(window * mult);
            let hi2 = (u + window).min(r);
            let count = (hi2 - lo).max(1);
            let mean: f64 = data[lo..hi2].iter().sum::<f64>() / count as f64;
            if data[u] > mean + threshold {
                peaks.push(u);
            }
        }
        peaks
    }

    /// `TempoInduction.processRhythmicEvents` + `mergeClusters`.
    pub fn rhythmic_intervals(events: &[f64]) -> (Vec<f64>, Vec<f64>) {
        let width = 0.025;
        let max_ioi = 2.5;
        let min_ioi = 0.07;
        let mut intervals: Vec<f64> = Vec::new();
        let mut sizes: Vec<f64> = Vec::new();
        for i in 0..events.len().saturating_sub(1) {
            for j in i + 1..events.len() {
                let d = events[j] - events[i];
                if d < min_ioi {
                    continue;
                }
                if d > max_ioi {
                    break;
                }
                let mut merged = false;
                for h in 0..intervals.len() {
                    if (intervals[h] - d).abs() < width {
                        let mut hh = h;
                        if h + 1 < intervals.len()
                            && (intervals[h + 1] - d).abs() < (intervals[h] - d).abs()
                        {
                            hh = h + 1;
                        }
                        intervals[hh] = (intervals[hh] * sizes[hh] + d) / (sizes[hh] + 1.0);
                        sizes[hh] += 1.0;
                        merged = true;
                        break;
                    }
                }
                if !merged {
                    let mut pos = intervals.len();
                    while pos > 0 && intervals[pos - 1] > d {
                        pos -= 1;
                    }
                    intervals.insert(pos, d);
                    sizes.insert(pos, 1.0);
                }
            }
        }
        // mergeClusters.
        let mut i = 0;
        while i < intervals.len() {
            let mut j = i + 1;
            while j < intervals.len() {
                if (intervals[i] - intervals[j]).abs() < width {
                    intervals[i] = (intervals[i] * sizes[i] + intervals[j] * sizes[j])
                        / (sizes[i] + sizes[j]);
                    sizes[i] += sizes[j];
                    intervals.remove(j);
                    sizes.remove(j);
                    // The bundle's `s++` skips the shifted element.
                    j += 1;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        (intervals, sizes)
    }

    /// `TempoInduction.calculateScore`.
    pub fn cluster_scores(intervals: &[f64], sizes: &[f64]) -> (Vec<f64>, Vec<usize>) {
        let width = 0.025;
        let max_tempos = 10usize;
        let mut scores: Vec<f64> = sizes.iter().map(|s| s * 10.0).collect();
        let mut ranked: Vec<(f64, usize)> = scores
            .iter()
            .enumerate()
            .map(|(i, s)| (*s, i))
            .collect();
        ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut keep = max_tempos;
        if ranked.len() > keep {
            let mut u = keep - 1;
            while u < ranked.len() - 1 && ranked[u].0 == ranked[u + 1].0 {
                keep += 1;
                u += 1;
            }
            ranked.truncate(keep);
        }
        let idxs: Vec<usize> = ranked.iter().map(|(_, i)| *i).collect();
        for c in 0..intervals.len() {
            for h in c + 1..intervals.len() {
                let v = intervals[c] / intervals[h];
                let down = v < 1.0;
                let p = if down {
                    (1.0 / v).round()
                } else {
                    v.round()
                };
                if !(2.0..=8.0).contains(&p) {
                    continue;
                }
                let d = if down {
                    (intervals[c] * p - intervals[h]).abs()
                } else {
                    (intervals[c] - intervals[h] * p).abs()
                };
                let g = if down { width } else { width * p };
                if d >= g {
                    continue;
                }
                let p = if p >= 5.0 { 1.0 } else { 6.0 - p };
                scores[c] += p * sizes[h];
                scores[h] += p * sizes[c];
            }
        }
        (scores, idxs)
    }

    /// `TempoInduction.createTempoList`.
    pub fn tempo_list(
        intervals: &[f64],
        sizes: &[f64],
        scores: &[f64],
        idxs: &[usize],
        min_beat_interval: f64,
        max_beat_interval: f64,
    ) -> Vec<f64> {
        let width = 0.025;
        let mut list = Vec::with_capacity(idxs.len());
        for &c in idxs {
            let mut weighted = intervals[c] * scores[c];
            let mut weight = scores[c];
            for (m, &interval) in intervals.iter().enumerate() {
                if m == c {
                    continue;
                }
                let g = intervals[c] / interval;
                let down = g < 1.0;
                let b = if down { (1.0 / g).round() } else { g.round() };
                if !(2.0..=8.0).contains(&b) {
                    continue;
                }
                let (d, p) = if down {
                    ((intervals[c] * b - intervals[m]).abs(), width)
                } else {
                    ((intervals[c] - b * intervals[m]).abs(), width * b)
                };
                if d >= p {
                    continue;
                }
                if down {
                    weighted += intervals[m] / b * scores[m];
                } else {
                    weighted += intervals[m] * b * scores[m];
                }
                weight += scores[m];
            }
            let mut x = if weight > 0.0 { weighted / weight } else { 0.0 };
            let _ = sizes;
            while x < min_beat_interval {
                x *= 2.0;
            }
            while x > max_beat_interval {
                x /= 2.0;
            }
            if x.is_finite() && x > 0.0 {
                list.push(x);
            }
        }
        list
    }

    #[derive(Clone, Debug)]
    struct Agent {
        expiry: f64,
        tol_inner: f64,
        tol_pre: f64,
        tol_post: f64,
        correction: f64,
        max_change: f64,
        penalty: f64,
        beat_interval: f64,
        initial_interval: f64,
        beat_time: f64,
        total_beat_count: f64,
        events: Vec<f64>,
        score: f64,
    }

    impl Agent {
        fn new(interval: f64, beat_time: f64, score: f64) -> Self {
            let pre = 0.15;
            let post = 0.30;
            Self {
                expiry: 8.0,
                tol_inner: 0.04,
                tol_pre: pre * interval,
                tol_post: post * interval,
                correction: 50.0,
                max_change: 0.2,
                penalty: 0.5,
                beat_interval: interval,
                initial_interval: interval,
                beat_time,
                total_beat_count: 1.0,
                events: vec![beat_time],
                score,
            }
        }

        /// `Agent.considerEvent`. Returns whether the event was accepted and
        /// appends a cloned agent when the deviation leaves the inner window.
        fn consider(&mut self, e: f64, t: f64, agents: &mut Vec<Agent>) -> bool {
            if e - self.events.last().copied().unwrap_or(self.beat_time) > self.expiry {
                self.score = -1.0;
                return false;
            }
            let r = ((e - self.beat_time) / self.beat_interval).round();
            let n = e - self.beat_time - r * self.beat_interval;
            if r > 0.0 && n >= -self.tol_pre && n <= self.tol_post {
                if n.abs() > self.tol_inner {
                    agents.push(self.clone());
                }
                self.accept(e, t, n, r);
                true
            } else {
                false
            }
        }

        fn accept(&mut self, e: f64, t: f64, n: f64, r: f64) {
            self.beat_time = e;
            self.events.push(e);
            let a = n / self.correction;
            if (self.initial_interval - self.beat_interval - a).abs()
                < self.max_change * self.initial_interval
            {
                self.beat_interval += a;
            }
            self.total_beat_count += r;
            let o = if r > 0.0 {
                r / self.tol_post
            } else {
                r / -self.tol_pre
            };
            let i = 1.0 - self.penalty * o;
            self.score += t * i;
        }

        fn fill_beats(&mut self) {
            let original = self.events.clone();
            let mut e = if original.len() > 2 { original[0] } else { 0.0 };
            let mut out: Vec<f64> = Vec::with_capacity(original.len());
            for t in original {
                if !t.is_finite() || !self.beat_interval.is_finite() || self.beat_interval <= 0.0 {
                    out.push(t);
                    e = t;
                    continue;
                }
                let mut n = ((t - e) / self.beat_interval - 0.01).round();
                if n <= 0.0 || !n.is_finite() {
                    out.push(t);
                    e = t;
                    continue;
                }
                let r = (t - e) / n;
                while n > 1.0 {
                    e += r;
                    out.push(e);
                    n -= 1.0;
                }
                out.push(t);
                e = t;
            }
            self.events = out;
        }
    }

    fn change_state(agents: &mut Vec<Agent>) {
        agents.sort_by(|a, b| {
            a.beat_interval
                .partial_cmp(&b.beat_interval)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let len = agents.len();
        for t in 0..len {
            if agents[t].score < 0.0 {
                continue;
            }
            let mut r = t + 1;
            while r < len && agents[r].beat_interval - agents[t].beat_interval <= 0.02 {
                if (agents[r].beat_time - agents[t].beat_time).abs() <= 0.04 {
                    if agents[t].score < agents[r].score {
                        agents[t].score = -1.0;
                    } else {
                        agents[r].score = -1.0;
                    }
                }
                r += 1;
            }
        }
        agents.retain(|a| a.score >= 0.0);
    }

    /// `BeatTracking.trackBeat`; returns the filled beat times of the best
    /// agent, or `None` when every agent failed.
    pub fn track(events: &[f64], strengths: &[f64], tempos: &[f64]) -> Option<Vec<f64>> {
        if events.is_empty() || tempos.is_empty() {
            return None;
        }
        let init_period = 5.0;
        let mut agents: Vec<Agent> = tempos
            .iter()
            .map(|t| Agent::new(*t, events[0], strengths.first().copied().unwrap_or(0.0)))
            .collect();
        change_state(&mut agents);
        let mut c = 1usize;
        while c < events.len() && events[c] < init_period {
            let h = agents.len();
            let mut v = f64::NAN;
            let mut d = true;
            for p in 0..h {
                if agents[p].beat_interval != v {
                    if !d && v.is_finite() {
                        agents.push(Agent::new(v, events[c], strengths[c]));
                    }
                    v = agents[p].beat_interval;
                    d = false;
                }
                let mut agent = agents[p].clone();
                let accepted = agent.consider(events[c], strengths[c], &mut agents);
                agents[p] = agent;
                d = accepted || d;
            }
            change_state(&mut agents);
            c += 1;
        }
        let m = events.len();
        for g in c..m {
            let y = agents.len();
            for b in 0..y {
                let mut agent = agents[b].clone();
                agent.consider(events[g], strengths[g], &mut agents);
                agents[b] = agent;
            }
            change_state(&mut agents);
        }
        let mut best: Option<&Agent> = None;
        for agent in &agents {
            if best.map(|b| agent.score > b.score).unwrap_or(true) {
                best = Some(agent);
            }
        }
        let mut best = best?.clone();
        if best.score < 0.0 {
            return None;
        }
        best.fill_beats();
        Some(best.events)
    }

    /// Full bundle run with the MR worker options.
    pub fn music_tempo_beats(mono: &[f32], sample_rate: u32) -> Vec<f64> {
        let sr = sample_rate as f64;
        let buffer = 2048usize;
        let hop = ((sr * 0.010).round() as usize).max(128);
        let mut flux = spectral_flux(mono, sample_rate, buffer, hop);
        if flux.len() < 8 {
            return Vec::new();
        }
        normalize(&mut flux);
        let peaks = find_peaks(&flux);
        if peaks.len() < 2 {
            return Vec::new();
        }
        let events: Vec<f64> = peaks.iter().map(|p| *p as f64 * 0.010).collect();
        let (intervals, sizes) = rhythmic_intervals(&events);
        if intervals.is_empty() {
            return Vec::new();
        }
        let (scores, idxs) = cluster_scores(&intervals, &sizes);
        let tempos = tempo_list(&intervals, &sizes, &scores, &idxs, 0.3, 1.0);
        let min_flux = flux.iter().cloned().fold(f64::INFINITY, f64::min);
        let strengths: Vec<f64> = peaks.iter().map(|p| flux[*p] - min_flux).collect();
        track(&events, &strengths, &tempos).unwrap_or_default()
    }

    /// `normalizeMusicTempoBeats`.
    pub fn normalize_beats(mut times: Vec<f64>, duration: f64) -> Vec<f64> {
        times.retain(|t| t.is_finite() && *t >= 0.05 && *t < duration - 0.05);
        times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        if times.len() < 4 {
            return times;
        }
        let gap = median_gap(&times, 0.20, 1.20);
        let min_main_gap = if gap > 0.0 && gap < 0.42 {
            (gap * 1.65).min(0.44)
        } else {
            0.36
        };
        let mut out: Vec<f64> = Vec::new();
        let mut last = f64::NEG_INFINITY;
        for t in times {
            if t - last >= min_main_gap {
                out.push(t);
                last = t;
            }
        }
        out
    }

    /// `estimateTempoPhaseOffset` (`00-tempo-worker-cache-prefetch.js:32-85`).
    pub fn phase_offset(
        tempo_beats: &[f64],
        candidates: &[(f64, f64, bool, bool, f64, f64)], // (time, strength, primary, camera, mass, low)
        duration: f64,
        step: f64,
    ) -> f64 {
        if tempo_beats.len() < 8 || candidates.len() < 4 || step <= 0.0 {
            return 0.0;
        }
        let max_offset = (step * 0.58).clamp(0.12, 0.26);
        let bin = 0.025;
        let mut hist: std::collections::BTreeMap<i64, f64> = std::collections::BTreeMap::new();
        let mut total = 0.0;
        let mut samples: Vec<(i64, f64, f64)> = Vec::new(); // (key, offset, weight)
        for (time, strength, primary, camera, mass, low) in candidates {
            let t = *time;
            if !(1.0..=duration - 0.5).contains(&t) {
                continue;
            }
            let s = clamp01(*strength);
            if !*camera && s < 0.54 {
                continue;
            }
            if *low < 0.18 && s < 0.66 {
                continue;
            }
            let nearest = tempo_beats
                .iter()
                .min_by(|a, b| {
                    ((*a - t).abs())
                        .partial_cmp(&(*b - t).abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            let Some(&base) = nearest else { continue };
            let offset = t - base;
            if offset.abs() > max_offset {
                continue;
            }
            let mut weight = 0.20 + s * s * 1.35;
            if *primary {
                weight *= 1.35;
            }
            if *camera {
                weight *= 1.18;
            }
            weight *= 0.82 + mass * 0.42;
            if offset.abs() < 0.025 {
                weight *= 0.72;
            }
            let key = (offset / bin).round() as i64;
            *hist.entry(key).or_insert(0.0) += weight;
            total += weight;
            samples.push((key, offset, weight));
        }
        if total <= 0.0 {
            return 0.0;
        }
        let mut best_key = 0i64;
        let mut best = f64::NEG_INFINITY;
        for (&key, &weight) in &hist {
            let prev = hist.get(&(key - 1)).copied().unwrap_or(0.0);
            let next = hist.get(&(key + 1)).copied().unwrap_or(0.0);
            let score = weight + 0.72 * (prev + next);
            if score > best {
                best = score;
                best_key = key;
            }
        }
        let best_weight: f64 = hist
            .iter()
            .filter(|(key, _)| (**key - best_key).abs() <= 1)
            .map(|(_, w)| *w)
            .sum();
        if best_weight < total * 0.26 {
            return 0.0;
        }
        let mut sum = 0.0;
        let mut weight = 0.0;
        for (key, offset, w) in samples {
            if (key - best_key).abs() <= 1 {
                sum += offset * w;
                weight += w;
            }
        }
        let out = if weight > 0.0 { sum / weight } else { 0.0 };
        if out.abs() < 0.045 {
            0.0
        } else {
            out.clamp(-max_offset, max_offset)
        }
    }
}

// ---------------------------------------------------------------------------
// full analysis entry point
// ---------------------------------------------------------------------------

/// Runs the complete 4-band + music-tempo analysis and returns the map the
/// runtime/cuefield consume.
pub fn analyze(mono: &[f32], sample_rate: u32, profile: AnalysisProfile) -> BeatMap {
    if mono.is_empty() || sample_rate == 0 {
        return BeatMap::default();
    }
    let duration = mono.len() as f64 / sample_rate as f64;
    let bands = band_data(mono, sample_rate);
    let mut local = local_events(&bands, duration);
    let local_kicks: Vec<f64> = local.iter().map(|b| b.time).collect();
    let grid_beats = local_grid(&mut local, &bands, duration);
    let mut map = BeatMap {
        kicks: local_kicks,
        beats: local
            .iter()
            .map(|b| {
                BeatEvent {
                    time: b.time,
                    strength: b.strength,
                    confidence: b.confidence,
                    impact: b.strength,
                    low: b.low,
                    body: b.body,
                    snap: b.snap,
                    combo_idx: 0,
                    flags: 0,
                    mass: b.mass,
                    sharpness: b.sharpness,
                    step: 0.0,
                    groove: 0.0,
                }
                .with_flags(b.primary, b.camera, true)
            })
            .collect(),
        pulse_beats: Vec::new(),
        camera_beats: Vec::new(),
        grid_step: 0.0,
        section_steps: Vec::new(),
        tempo_source: "local".to_string(),
        analysis_profile: profile.label().to_string(),
        duration,
        visual_beat_count: 0,
    };

    // music-tempo pass.
    let tempo_beats =
        music_tempo::normalize_beats(music_tempo::music_tempo_beats(mono, sample_rate), duration);
    if tempo_beats.len() >= 4 {
        let step = median_gap(&tempo_beats, 0.36, 1.00);
        if step > 0.0 {
            let candidates: Vec<(f64, f64, bool, bool, f64, f64)> = grid_beats
                .iter()
                .map(|b| (b.time, b.strength, b.primary, b.camera, b.mass, b.low))
                .collect();
            let offset = music_tempo::phase_offset(&tempo_beats, &candidates, duration, step);
            let mut shifted: Vec<f64> = tempo_beats.iter().map(|t| t + offset).collect();
            shifted.retain(|t| *t >= 0.05 && *t < duration - 0.05);
            if profile.phase_scan {
                let extra = estimate_soft_groove_offset(&shifted, step, &bands, duration, profile);
                if extra != 0.0 {
                    for t in shifted.iter_mut() {
                        *t += extra;
                    }
                }
            }
            let camera = build_tempo_events(
                &shifted,
                &grid_beats,
                &bands,
                step,
                duration,
                profile,
            );
            if !camera.is_empty() {
                map.camera_beats = camera;
                map.grid_step = step;
                map.tempo_source = "music-tempo".to_string();
            }
        }
    }
    if map.camera_beats.is_empty() {
        map.camera_beats = grid_beats
            .iter()
            .map(|b| BeatEvent {
                time: b.time,
                strength: b.strength,
                confidence: b.confidence,
                impact: b.strength,
                low: b.low,
                body: b.body,
                snap: b.snap,
                combo_idx: 0,
                flags: 0,
                mass: b.mass,
                sharpness: b.sharpness,
                step: 0.0,
                groove: 0.0,
            }
            .with_flags(b.primary, b.camera, true))
            .collect();
        map.grid_step = median_gap(
            &map.camera_beats.iter().map(|b| b.time).collect::<Vec<_>>(),
            0.26,
            0.86,
        );
    }

    // Soft-groove sparse camera thinning.
    if profile.sparse_camera && map.tempo_source == "music-tempo" {
        if let Some(sparse) = sparse_camera_beats(&map.camera_beats, &bands, duration, profile) {
            map.camera_beats = sparse;
        }
    }

    // pulseBeats + visualBeatCount.
    let mut visual = 0usize;
    map.pulse_beats = map
        .camera_beats
        .iter()
        .filter_map(|b| {
            let active = b.primary() && b.camera() && b.pulse();
            if active {
                visual += 1;
            }
            if active && (b.strength >= 0.38 || b.impact >= 0.20) {
                Some(*b)
            } else {
                None
            }
        })
        .collect();
    map.visual_beat_count = visual;
    map
}

// ---------------------------------------------------------------------------
// tempo grid event construction (`01-audio-beat-analysis.js:584-724`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn build_tempo_events(
    times: &[f64],
    local: &[LocalBeat],
    bands: &BandData,
    step: f64,
    _duration: f64,
    profile: AnalysisProfile,
) -> Vec<BeatEvent> {
    // Soft-groove frame score table, computed once for the profile.
    let soft_scores = if profile.soft_groove {
        Some(soft_frame_scores(bands))
    } else {
        None
    };
    let tempo_window = (step * 0.24).clamp(0.095, 0.16);
    struct Raw {
        time: f64,
        slot: usize,
        power: f64,
        low: f64,
        body: f64,
        snap: f64,
        low_rise: f64,
        body_rise: f64,
        snap_rise: f64,
        vocal_rise: f64,
        low_dominance: f64,
        low_mix: f64,
        body_mix: f64,
        snap_mix: f64,
        nearest_strength: f64,
        nearest_primary: bool,
        nearest_confidence: f64,
        has_nearest: bool,
    }
    let mut raws: Vec<Raw> = Vec::with_capacity(times.len());
    for (si, &time) in times.iter().enumerate() {
        let refined = if profile.local_refine {
            refine_soft_groove_time(time, step, bands, soft_scores.as_deref())
        } else {
            time
        };
        let nearest = local
            .iter()
            .filter(|b| (b.time - refined).abs() <= tempo_window)
            .min_by(|a, b| {
                (a.time - refined)
                    .abs()
                    .partial_cmp(&(b.time - refined).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .cloned();
        let frame = (refined / FRAME_SEC).round().max(0.0) as usize;
        let low = (band_at(&bands.energy, frame) / bands.low_ref).min(2.0);
        let body = (band_at(&bands.body_energy, frame) / bands.body_ref).min(2.0);
        let vocal = (band_at(&bands.vocal_energy, frame) / bands.vocal_ref).min(2.0);
        let snap = (band_at(&bands.snap_energy, frame) / bands.snap_ref).min(2.0);
        let low_rise = (bands.onset[frame.min(bands.onset.len().saturating_sub(1))]
            / bands.low_onset_ref)
            .min(2.5);
        let body_rise = (bands.body_onset[frame.min(bands.body_onset.len().saturating_sub(1))]
            / bands.body_onset_ref)
            .min(2.5);
        let vocal_rise = (bands.vocal_onset[frame.min(bands.vocal_onset.len().saturating_sub(1))]
            / bands.vocal_onset_ref)
            .min(2.5);
        let snap_rise = (bands.snap_onset[frame.min(bands.snap_onset.len().saturating_sub(1))]
            / bands.snap_onset_ref)
            .min(2.5);
        let low_dominance = low / (vocal * 0.84 + body * 0.36 + snap * 0.10).max(0.001);
        let tone_total = (low + body * 0.72 + snap * 0.58).max(0.001);
        let low_mix = low / tone_total;
        let body_mix = body * 0.72 / tone_total;
        let snap_mix = snap * 0.58 / tone_total;
        let power = if profile.soft_groove {
            let vocal_leak = (vocal_rise + vocal * 0.22
                - (low_rise + body_rise) * 0.50
                - 0.14)
                .max(0.0);
            low * 0.26
                + body * 0.24
                + low_rise * 0.34
                + body_rise * 0.32
                + snap_rise * 0.06
                + low_dominance.min(1.7) * 0.10
                + nearest.as_ref().map(|n| n.strength).unwrap_or(0.0) * 0.30
                - vocal_leak * 0.16
        } else {
            low * 0.44
                + body * 0.16
                + snap * 0.08
                + low_dominance.min(1.8) * 0.16
                + nearest.as_ref().map(|n| n.strength).unwrap_or(0.0) * 0.46
        };
        raws.push(Raw {
            time: refined,
            slot: si % 4,
            power,
            low,
            body,
            snap,
            low_rise,
            body_rise,
            snap_rise,
            vocal_rise,
            low_dominance,
            low_mix,
            body_mix,
            snap_mix,
            nearest_strength: nearest.as_ref().map(|n| n.strength).unwrap_or(0.0),
            nearest_primary: nearest.as_ref().map(|n| n.primary).unwrap_or(false),
            nearest_confidence: nearest.as_ref().map(|n| n.confidence).unwrap_or(0.0),
            has_nearest: nearest.is_some(),
        });
    }
    // Percentile normalization table.
    let powers: Vec<f64> = raws.iter().map(|r| r.power).collect();
    let lows: Vec<f64> = raws.iter().map(|r| r.low).collect();
    let bodies: Vec<f64> = raws.iter().map(|r| r.body).collect();
    let snaps: Vec<f64> = raws.iter().map(|r| r.snap).collect();
    let low_rises: Vec<f64> = raws.iter().map(|r| r.low_rise).collect();
    let body_rises: Vec<f64> = raws.iter().map(|r| r.body_rise).collect();
    let snap_rises: Vec<f64> = raws.iter().map(|r| r.snap_rise).collect();
    let rel = |values: &[f64], floor_p: f64, ceil_p: f64, v: f64| -> f64 {
        let floor = percentile(values, floor_p).max(0.001);
        let ceil = percentile(values, ceil_p).max(floor + 0.001);
        clamp01((v - floor) / (ceil - floor))
    };
    let mut out = Vec::with_capacity(raws.len());
    for r in raws {
        let power_rel = rel(&powers, 0.25, 0.90, r.power);
        let low_rel = rel(&lows, 0.25, 0.88, r.low);
        let body_rel = rel(&bodies, 0.25, 0.90, r.body);
        let snap_rel = rel(&snaps, 0.25, 0.90, r.snap);
        let low_rise_rel = rel(&low_rises, 0.25, 0.90, r.low_rise);
        let body_rise_rel = rel(&body_rises, 0.25, 0.90, r.body_rise);
        let snap_rise_rel = rel(&snap_rises, 0.25, 0.90, r.snap_rise);
        let slot = r.slot;
        let groove_evidence =
            low_rise_rel * 0.52 + body_rise_rel * 0.48 + low_rel * 0.20 + body_rel * 0.18;
        let (impact, active_camera, active_pulse, strength, downbeat_lift) = if profile.soft_groove {
            let mut impact = clamp01(
                power_rel * 0.34
                    + low_rel * 0.18
                    + body_rel * 0.18
                    + low_rise_rel * 0.24
                    + body_rise_rel * 0.24
                    + snap_rise_rel * 0.04,
            );
            if r.has_nearest {
                impact = impact.max(
                    (r.nearest_strength * 0.42 + if r.nearest_primary { 0.06 } else { 0.0 })
                        .min(0.72),
                );
            }
            let active_camera = impact >= 0.19
                || (slot == 0 && impact >= 0.135 && groove_evidence >= 0.32);
            let active_pulse =
                impact >= 0.23 || (slot == 0 && impact >= 0.165 && groove_evidence >= 0.28);
            let downbeat_lift = if active_camera {
                if slot == 0 {
                    0.14
                } else if slot == 2 {
                    0.06
                } else {
                    0.0
                }
            } else {
                0.0
            };
            let mut strength = 0.24
                + power_rel * 0.18
                + low_rel * 0.08
                + body_rel * 0.08
                + low_rise_rel * 0.13
                + body_rise_rel * 0.12
                + downbeat_lift * 0.90;
            if r.has_nearest {
                strength = strength.max(0.36 + r.nearest_strength * 0.22);
            }
            if slot == 0 && active_camera {
                strength = strength.max(0.50 + impact * 0.15);
            }
            if slot == 2 && active_camera {
                strength = strength.max(0.43 + impact * 0.10);
            }
            if !active_camera {
                strength = strength.min(0.34);
            }
            (
                impact,
                active_camera,
                active_pulse,
                strength.clamp(0.28, 0.76),
                downbeat_lift,
            )
        } else {
            let mut impact =
                clamp01(power_rel * 0.50 + low_rel * 0.24 + body_rel * 0.18 + snap_rel * 0.08);
            if r.has_nearest {
                impact = impact.max(
                    (r.nearest_strength * 0.58 + if r.nearest_primary { 0.08 } else { 0.0 })
                        .min(1.0),
                );
            }
            let active_camera = impact >= 0.20
                || (slot == 0 && impact >= 0.15 && (low_rel > 0.20 || body_rel > 0.26));
            let active_pulse = impact >= 0.24 || (slot == 0 && impact >= 0.18);
            let downbeat_lift = if active_camera {
                if slot == 0 {
                    0.14
                } else if slot == 2 {
                    0.06
                } else {
                    0.0
                }
            } else {
                0.0
            };
            let mut strength = 0.26
                + power_rel * 0.23
                + low_rel * 0.10
                + body_rel * 0.08
                + snap_rel * 0.04
                + downbeat_lift;
            if r.has_nearest {
                strength = strength.max(0.42 + r.nearest_strength * 0.28);
            }
            if slot == 0 && active_camera {
                strength = strength.max(0.54 + impact * 0.16);
            }
            if !active_camera {
                strength = strength.min(0.36);
            }
            (
                impact,
                active_camera,
                active_pulse,
                strength.clamp(0.30, 0.82),
                downbeat_lift,
            )
        };
        let _ = downbeat_lift;
        let combo_idx = (slot + 1) as u8; // 1 downbeat, 2 push, 3 drop, 4 rebound
        let confidence = if r.has_nearest {
            r.nearest_confidence.max(0.60)
        } else {
            (0.48 + power_rel * 0.28).max(0.52)
        };
        let low_for_camera = (r.low_mix * 0.82 + low_rel * 0.18).clamp(0.22, 0.78);
        let mass = (low_for_camera * 0.68 + r.body_mix * 0.24 + strength * 0.16)
            .clamp(0.35, 0.86);
        let sharpness = (r.snap_mix * 1.18).clamp(0.08, 0.65);
        let _ = r.low_dominance;
        out.push(
            BeatEvent {
                time: r.time,
                strength,
                confidence,
                impact,
                low: low_for_camera,
                body: r.body_mix,
                snap: r.snap_mix,
                combo_idx,
                flags: 0,
                mass,
                sharpness,
                step,
                groove: groove_evidence,
            }
            .with_flags(true, active_camera, active_pulse),
        );
    }
    out
}

// ---------------------------------------------------------------------------
// soft-groove helpers
// ---------------------------------------------------------------------------

/// Soft-groove frame score table (`01-audio-beat-analysis.js:142-173`).
fn soft_frame_scores(bands: &BandData) -> Vec<f64> {
    let n = bands.n_frames;
    let mut scores = Vec::with_capacity(n);
    for f in 0..n {
        let low = (band_at(&bands.energy, f) / bands.low_ref).min(2.2);
        let body = (band_at(&bands.body_energy, f) / bands.body_ref).min(2.2);
        let vocal = (band_at(&bands.vocal_energy, f) / bands.vocal_ref).min(2.2);
        let snap = (band_at(&bands.snap_energy, f) / bands.snap_ref).min(2.2);
        let fi = f.min(bands.onset.len().saturating_sub(1));
        let low_rise = (bands.onset[fi] / bands.low_onset_ref).min(2.6);
        let body_rise = (bands.body_onset[fi] / bands.body_onset_ref).min(2.6);
        let vocal_rise = (bands.vocal_onset[fi] / bands.vocal_onset_ref).min(2.6);
        let snap_rise = (bands.snap_onset[fi] / bands.snap_onset_ref).min(2.6);
        let drum_rise = low_rise * 0.52 + body_rise * 0.42 + snap_rise * 0.08;
        let drum_tone = low * 0.24 + body * 0.22 + snap * 0.05;
        let vocal_leak =
            (vocal_rise + vocal * 0.30 - (low_rise + body_rise) * 0.54 - 0.18).max(0.0);
        scores.push((drum_rise + drum_tone - vocal_leak * 0.18).max(0.0));
    }
    scores
}

/// `bestSoftGrooveFrameNear`: returns (frame, score, base).
fn best_soft_frame_near(scores: &[f64], time: f64, radius_sec: f64) -> (usize, f64, f64) {
    if scores.is_empty() {
        return (0, 0.0, 0.0);
    }
    let center = ((time / FRAME_SEC).round() as i64).clamp(0, scores.len() as i64 - 1) as usize;
    let radius = ((radius_sec.max(0.010) / FRAME_SEC).round() as i64).max(1) as i64;
    let base = scores[center];
    let lo = (center as i64 - radius).max(0);
    let hi = (center as i64 + radius).min(scores.len() as i64 - 1);
    let mut best = center;
    let mut best_score = f64::NEG_INFINITY;
    for f in lo..=hi {
        let candidate =
            scores[f as usize] * (1.0 - (f - center as i64).abs() as f64 / radius as f64 * 0.16);
        if candidate > best_score {
            best_score = candidate;
            best = f as usize;
        }
    }
    (best, best_score, base)
}

/// `refineSoftGrooveBeatTime`.
fn refine_soft_groove_time(
    time: f64,
    step: f64,
    _bands: &BandData,
    scores: Option<&[f64]>,
) -> f64 {
    let Some(scores) = scores else { return time };
    let radius = (step * 0.095).clamp(0.024, 0.058);
    let (frame, score, base) = best_soft_frame_near(scores, time, radius);
    let point_time = frame as f64 * FRAME_SEC;
    if (point_time - time).abs() < 0.011 {
        return time;
    }
    if score < base * 1.045 {
        return time;
    }
    point_time
}

/// `scoreSoftGrooveTempoOffset` + `estimateSoftGrooveTempoOffset`.
fn estimate_soft_groove_offset(
    times: &[f64],
    step: f64,
    bands: &BandData,
    duration: f64,
    profile: AnalysisProfile,
) -> f64 {
    if !profile.soft_groove || times.len() < 8 || step <= 0.0 {
        return 0.0;
    }
    let scores = soft_frame_scores(bands);
    let local_radius = (step * 0.045).clamp(0.014, 0.026);
    let stride = if times.len() > 720 { 2 } else { 1 };
    let score_offset = |offset: f64| -> f64 {
        let mut total = 0.0;
        let mut weight = 0.0;
        for (si, &t) in times.iter().enumerate().step_by(stride) {
            let shifted = t + offset;
            if !(1.0..=duration - 0.40).contains(&shifted) {
                continue;
            }
            let slot = si % 4;
            let w = match slot {
                0 => 1.22,
                2 => 1.06,
                _ => 0.88,
            };
            let (_, s, _) = best_soft_frame_near(&scores, shifted, local_radius);
            total += s * w;
            weight += w;
        }
        if weight > 0.0 { total / weight } else { 0.0 }
    };
    let max_offset = (step * 0.32).clamp(0.075, 0.20);
    let base = score_offset(0.0);
    let mut best_offset = 0.0;
    let mut best = base;
    let mut off = -max_offset;
    while off <= max_offset + 1e-9 {
        let s = score_offset(off);
        if s > best {
            best = s;
            best_offset = off;
        }
        off += 0.010;
    }
    if best_offset.abs() < 0.014 {
        return 0.0;
    }
    if best <= base * 1.055 {
        return 0.0;
    }
    best_offset.clamp(-max_offset, max_offset)
}

/// Sparse camera thinning (`01-audio-beat-analysis.js:219-427`).
fn sparse_camera_beats(
    camera: &[BeatEvent],
    bands: &BandData,
    duration: f64,
    profile: AnalysisProfile,
) -> Option<Vec<BeatEvent>> {
    let scores = soft_frame_scores(bands);
    if profile.intro_pattern {
        if let Some(intro) = build_intro_pattern(camera, &scores, bands, duration, profile) {
            if intro.len() >= 8 {
                return Some(intro);
            }
        }
    }
    let mood = |b: &BeatEvent| -> f64 {
        b.groove * 0.56 + b.impact * 0.34 + b.strength * 0.18 + b.low * 0.10 + b.body * 0.08
    };
    let step = camera
        .windows(2)
        .map(|w| w[1].time - w[0].time)
        .find(|g| *g > 0.0)
        .unwrap_or(0.5);
    let mut rail_step = if step > 0.0 { step } else { 0.5 };
    while rail_step < 1.35 {
        rail_step *= 2.0;
    }
    rail_step = rail_step.clamp(1.42, 2.12);
    let mut rail_multiple = ((rail_step / step).round() as i64).max(1);
    if rail_multiple < 2 && step < 1.20 {
        rail_multiple = 2;
    }
    let mut phase_scores = vec![0.0f64; rail_multiple as usize];
    let mut indices: Vec<usize> = Vec::new();
    {
        let events: Vec<&BeatEvent> = camera
            .iter()
            .filter(|b| b.time >= 1.0 && b.time <= duration - 0.65)
            .collect();
        for (ei, b) in events.iter().enumerate() {
            indices.push(ei);
            let phase = (ei as i64 % rail_multiple).unsigned_abs() as usize;
            let early = if b.time < 70.0 {
                1.18
            } else if b.time < 205.0 {
                1.0
            } else {
                0.94
            };
            if let Some(slot) = phase_scores.get_mut(phase) {
                *slot += mood(b) * early;
            }
        }
    }
    let best_phase = phase_scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i as i64)
        .unwrap_or(0);
    let min_gap = (rail_step * 0.68).max(1.12);
    let clone_sparse = |b: &BeatEvent, score: f64, accent: bool, tag: u8| -> BeatEvent {
        let combo = if accent { 1 } else { 4 };
        let mut out = *b;
        out.combo_idx = combo;
        out.flags = 0;
        out.impact = ((b.impact.max(b.strength * 0.30)) * if accent { 0.76 } else { 0.66 }
            + score * 0.07)
            .clamp(0.18, if accent { 0.58 } else { 0.50 });
        out.strength = ((b.strength.max(0.34)) * if accent { 0.76 } else { 0.68 } + score * 0.055)
            .clamp(0.30, if accent { 0.64 } else { 0.56 });
        out.mass = (b.mass.max(0.48) * 0.78).clamp(0.28, 0.60);
        out.sharpness = (b.sharpness.max(0.10) * 0.66).clamp(0.05, 0.32);
        let _ = tag;
        out
            .with_flags(true, true, true)
    };
    let mut selected: Vec<BeatEvent> = Vec::new();
    let mut last_score: Vec<f64> = Vec::new();
    let mut push = |selected: &mut Vec<BeatEvent>, last_score: &mut Vec<f64>, b: &BeatEvent, score: f64, accent: bool| {
        if score < 0.28 {
            return;
        }
        let mut copy = clone_sparse(b, score, accent, 0);
        copy.combo_idx = if selected.len() % 2 == 0 { 1 } else { 4 };
        if let Some(last) = selected.last().copied() {
            if copy.time - last.time < min_gap {
                let last_s = last_score.last().copied().unwrap_or(0.0);
                if score > last_s + 0.05 {
                    if let Some(slot) = selected.last_mut() {
                        *slot = copy;
                        *last_score.last_mut().unwrap() = score;
                    }
                }
                return;
            }
        }
        selected.push(copy);
        last_score.push(score);
    };
    for (ei, b) in camera
        .iter()
        .filter(|b| b.time >= 1.0 && b.time <= duration - 0.65)
        .enumerate()
    {
        let score = mood(b);
        let phase = (ei as i64 % rail_multiple).unsigned_abs() as i64;
        if phase == best_phase {
            push(&mut selected, &mut last_score, b, score, false);
        } else if score >= 0.82 {
            let ok_gap = selected
                .last()
                .map(|last| b.time - last.time >= min_gap * 1.18)
                .unwrap_or(true);
            if ok_gap {
                push(&mut selected, &mut last_score, b, score, true);
            }
        }
    }
    let min_expected = ((duration / 3.2).floor() as usize).max(16);
    if selected.len() < min_expected {
        selected.clear();
        last_score.clear();
        for b in camera.iter().filter(|b| b.camera() && b.pulse()) {
            let score = mood(b);
            push(&mut selected, &mut last_score, b, score.max(0.30), false);
        }
    }
    let _ = indices;
    if selected.len() >= 4 {
        Some(selected)
    } else {
        Some(camera.iter().filter(|b| b.camera()).copied().collect())
    }
}

/// `learnIntroPattern` + `buildIntroPatternBeats`.
fn build_intro_pattern(
    camera: &[BeatEvent],
    scores: &[f64],
    bands: &BandData,
    duration: f64,
    profile: AnalysisProfile,
) -> Option<Vec<BeatEvent>> {
    if !profile.intro_pattern || duration < 34.0 {
        return None;
    }
    let window_end = duration.min(34.0);
    let rows: Vec<(f64, f64, f64)> = camera
        .iter()
        .filter(|b| b.time >= 1.2 && b.time <= window_end)
        .map(|b| {
            let (_, score, _) = best_soft_frame_near(scores, b.time, 0.040);
            (b.time, score, b.low)
        })
        .collect();
    if rows.len() < 6 {
        return None;
    }
    let values: Vec<f64> = rows.iter().map(|(_, s, _)| *s).collect();
    let score_floor = percentile(&values, 0.58).max(0.34);
    let mut hits: Vec<(f64, f64)> = rows
        .iter()
        .filter(|(_, s, low)| *s >= score_floor || (*low > 0.42 && *s > score_floor * 0.78))
        .map(|(t, s, _)| (*t, *s))
        .collect();
    if hits.len() < 5 {
        return None;
    }
    // Greedy min gap 1.08 keeping the higher score.
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for (t, s) in hits.drain(..) {
        if let Some(last) = kept.last() {
            if t - last.0 < 1.08 {
                if s > last.1 {
                    *kept.last_mut().unwrap() = (t, s);
                }
                continue;
            }
        }
        kept.push((t, s));
    }
    if kept.len() < 5 {
        return None;
    }
    let mut gaps: Vec<f64> = kept
        .windows(2)
        .map(|w| w[1].0 - w[0].0)
        .filter(|g| (1.18..=2.45).contains(g))
        .collect();
    if gaps.len() < 4 {
        return None;
    }
    gaps.truncate(8);
    let even: Vec<f64> = gaps.iter().step_by(2).copied().collect();
    let odd: Vec<f64> = gaps.iter().skip(1).step_by(2).copied().collect();
    let mut m = |v: &[f64]| {
        let mut c = v.to_vec();
        if c.is_empty() {
            0.0
        } else {
            median(&mut c)
        }
    };
    let even_gap = m(&even);
    let odd_gap = m(&odd);
    let gaps = if even_gap > 0.0 && odd_gap > 0.0 && (even_gap - odd_gap).abs() > 0.16 {
        vec![even_gap.clamp(1.30, 2.22), odd_gap.clamp(1.30, 2.22)]
    } else {
        vec![m(&gaps).clamp(1.42, 2.12)]
    };
    let ref_score = percentile(&kept.iter().map(|(_, s)| *s).collect::<Vec<_>>(), 0.50).max(0.35);
    let anchor = kept[0].0;
    let avg_gap = gaps.iter().sum::<f64>() / gaps.len() as f64;
    let refine_radius = (avg_gap * 0.10).clamp(0.14, 0.22);
    let find_radius = (avg_gap * 0.13).clamp(0.18, 0.26);
    let mood = |b: &BeatEvent| -> f64 {
        b.low * 0.10 + b.body * 0.08 + b.strength * 0.18 + b.impact * 0.34
    };
    let mut out: Vec<BeatEvent> = Vec::new();
    let mut t = anchor;
    let mut gi = 0usize;
    while t < duration - 0.55 && gi <= 800 {
        let (frame, point_score, _) = best_soft_frame_near(scores, t, refine_radius);
        let refined = if (frame as f64 * FRAME_SEC - t).abs() <= refine_radius {
            frame as f64 * FRAME_SEC
        } else {
            t
        };
        let mut best_match: Option<(f64, &BeatEvent)> = None;
        for b in camera {
            let dist = (b.time - refined).abs();
            if dist <= find_radius {
                let sc = mood(b) * (1.0 - dist / find_radius * 0.18);
                if best_match.map(|m| sc > m.0).unwrap_or(true) {
                    best_match = Some((sc, b));
                }
            } else {
                let dist2 = (b.time - t).abs();
                if dist2 <= find_radius {
                    let sc = mood(b) * (1.0 - dist2 / find_radius * 0.18);
                    if best_match.map(|m| sc > m.0).unwrap_or(true) {
                        best_match = Some((sc, b));
                    }
                }
            }
        }
        let score = best_match
            .map(|(s, _)| s)
            .unwrap_or_else(|| (point_score / (ref_score * 2.2).max(1.0)).max(0.26));
        let accent = gi % gaps.len() == 0;
        let mut beat = if let Some((_, b)) = best_match {
            let mut out = *b;
            out.combo_idx = if accent { 1 } else { 4 };
            out.flags = 0;
            out.impact = ((b.impact.max(b.strength * 0.30))
                * if accent { 0.76 } else { 0.66 }
                + score * 0.07)
                .clamp(0.18, if accent { 0.58 } else { 0.50 });
            out.strength = ((b.strength.max(0.34)) * if accent { 0.76 } else { 0.68 }
                + score * 0.055)
                .clamp(0.30, if accent { 0.64 } else { 0.56 });
            out.mass = (b.mass.max(0.48) * 0.78).clamp(0.28, 0.60);
            out.sharpness = (b.sharpness.max(0.10) * 0.66).clamp(0.05, 0.32);
            out.with_flags(true, true, true)
        } else {
            // `buildBeatFromFrame`: band tones at the refined frame.
            let frame = (refined / FRAME_SEC).round().max(0.0) as usize;
            let low_t = (band_at(&bands.energy, frame) / bands.low_ref).min(2.0);
            let body_t = (band_at(&bands.body_energy, frame) / bands.body_ref).min(2.0);
            let snap_t = (band_at(&bands.snap_energy, frame) / bands.snap_ref).min(2.0);
            let total = (low_t + body_t * 0.72 + snap_t * 0.58).max(0.001);
            let low_mix = (low_t / total).clamp(0.22, 0.74);
            let body_mix = body_t * 0.72 / total;
            let snap_mix = snap_t * 0.58 / total;
            BeatEvent {
                time: refined,
                strength: (0.30 + score * 0.055).clamp(0.30, 0.52),
                confidence: (0.46 + score * 0.08).clamp(0.46, 0.66),
                impact: (0.18 + score * 0.060).clamp(0.18, 0.48),
                low: low_mix,
                body: body_mix,
                snap: snap_mix,
                combo_idx: 1,
                flags: 0,
                mass: (low_mix * 0.58 + body_mix * 0.20).clamp(0.30, 0.58),
                sharpness: (snap_mix * 0.72).clamp(0.05, 0.28),
                step: 0.0,
                groove: 0.0,
            }
            .with_flags(true, true, true)
        };
        beat.time = refined;
        beat.combo_idx = if accent { 1 } else { 4 };
        out.push(beat);
        t += gaps[gi % gaps.len()];
        gi += 1;
    }
    if out.len() >= 8 {
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuple_layout_roundtrips() {
        let beat = BeatEvent {
            time: 1.23456,
            strength: 0.42,
            confidence: 0.72,
            impact: 0.42,
            low: 0.62,
            body: 0.22,
            snap: 0.16,
            combo_idx: 0,
            flags: 0,
            mass: 0.62,
            sharpness: 0.12,
            step: 0.0,
            groove: 0.0,
        }
        .with_flags(true, true, true);
        let t = beat.to_tuple();
        assert_eq!(t[0], 1.235);
        assert_eq!(t[8], 7.0);
        let back = BeatEvent::from_tuple(&t);
        assert!(back.primary() && back.camera() && back.pulse());
        assert_eq!(back.combo(), "");
        let mut flags0 = t;
        flags0[8] = 0.0;
        let none = BeatEvent::from_tuple(&flags0);
        assert!(!none.primary() && !none.camera() && !none.pulse());
        assert_eq!(COMBO_NAMES[3], "drop");
    }

    fn synth_kicks(bpm: f64, secs: f64, sr: u32) -> Vec<f32> {
        let n = (secs * sr as f64) as usize;
        let mut mono = vec![0.0f32; n];
        let period = 60.0 / bpm;
        let mut t = 0.0;
        while t < secs {
            let start = (t * sr as f64) as usize;
            let len = (0.16 * sr as f64) as usize;
            for i in 0..len {
                if start + i >= n {
                    break;
                }
                let x = i as f64 / sr as f64;
                let env = (-x * 28.0).exp();
                let v = (std::f64::consts::TAU * 58.0 * x).sin() * env * 0.9;
                mono[start + i] += v as f32;
            }
            // Offbeat hat.
            let hat = ((t + period * 0.5) * sr as f64) as usize;
            let hlen = (0.05 * sr as f64) as usize;
            for i in 0..hlen {
                if hat + i >= n {
                    break;
                }
                let x = i as f64 / sr as f64;
                let env = (-x * 60.0).exp() * 0.18;
                let v = (std::f64::consts::TAU * 4200.0 * x).sin() * env;
                mono[hat + i] += v as f32;
            }
            t += period;
        }
        mono
    }

    #[test]
    fn synthetic_120_bpm_grid_is_found() {
        let sr = 44_100u32;
        let mono = synth_kicks(120.0, 10.0, sr);
        let map = analyze(&mono, sr, AnalysisProfile::DEFAULT);
        assert!(
            (0.40..=0.62).contains(&map.grid_step),
            "grid step {}",
            map.grid_step
        );
        assert!(map.camera_beats.len() >= 8, "beats {}", map.camera_beats.len());
        assert!(!map.pulse_beats.is_empty());
        let on_beat = map
            .camera_beats
            .iter()
            .filter(|b| {
                let phase = (b.time / 0.5).fract();
                phase < 0.14 || phase > 0.86
            })
            .count();
        let ratio = on_beat as f64 / map.camera_beats.len().max(1) as f64;
        assert!(ratio > 0.6, "on-beat ratio {ratio}");
    }

    #[test]
    fn dj_map_emits_kick_only_grid() {
        let sr = 44_100u32;
        let mono = synth_kicks(120.0, 10.0, sr);
        let map = crate::dj_map::analyze_dj(&mono, sr);
        assert!(
            (0.40..=0.62).contains(&map.grid_step),
            "dj grid {}",
            map.grid_step
        );
        assert!(map.camera_beats.len() >= 8);
        assert!(map.camera_beats.iter().all(|b| b.kick_only() && b.dj()));
        assert_eq!(
            map.section_steps.len(),
            ((map.duration / 72.0).ceil() as usize).max(1)
        );
    }
}
