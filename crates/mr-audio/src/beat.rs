//! Offline beat analysis for cuefield camera beats.
//!
//! Port of the analysis core of
//! `public/js/modules/03-beat/01-audio-beat-analysis.js` (10 ms frame band
//! energies, spectral-flux onsets, tempo grid) and of the grid-beat
//! construction in `02-podcast-dj-analysis.js`
//! (`buildPodcastDjLowOnlyBeatMap`: per-beat strength / impact / sharpness /
//! mass approximations and a downbeat every 4 beats).
//!
//! Pipeline: downmix to mono -> 2048-point Hann-windowed FFT every 10 ms ->
//! spectral-flux onset envelope -> tempo via autocorrelation of the envelope
//! over 60..200 BPM -> grid phase alignment -> beat grid across the whole file
//! with per-beat band metrics measured by a fresh FFT window at each beat.
//!
//! Tempo estimation is a simplified Ellis-style tracker: autocorrelation with
//! a log-Gaussian tempo prior and a harmonic (double-lag) term instead of the
//! original's external `music-tempo` worker (a full dynamic-programming beat
//! tracker), followed by a fine grid search that maximises onset alignment.
//!
//! Deviations from the browser analysis, documented:
//! * Tempo is assumed constant for the whole file (no per-section step
//!   tracking like the podcast DJ map's `sectionSteps`).
//! * Downbeats assume 4/4: every 4th beat is a downbeat.
//! * The onset envelope is only built for the first 15 minutes
//!   ([`MAX_ENVELOPE_SECONDS`]) to bound memory for multi-hour podcasts. The
//!   constant-tempo grid and the per-beat band metrics still cover the whole
//!   file, so memory stays proportional to the number of beats, not to the
//!   audio length.
//!
//! The result carries exactly the fields a cuefield `CameraBeat` needs
//! (`mr-app` maps it); this crate does not depend on `mr-cuefield`.

use std::cmp::Ordering;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use serde::{Deserialize, Serialize};

use crate::band_rms;

/// FFT window used for the flux envelope and the per-beat band metrics.
pub const FFT_WINDOW: usize = 2048;
/// Frame hop of the onset envelope (10 ms, like the JS frame analysis).
pub const HOP_SECONDS: f64 = 0.010;
/// Low end of the tempo search range.
pub const MIN_BPM: f64 = 60.0;
/// High end of the tempo search range.
pub const MAX_BPM: f64 = 200.0;
/// Envelope memory cap: the onset analysis reads at most the first 15 minutes.
pub const MAX_ENVELOPE_SECONDS: f64 = 900.0;
/// Downbeat period (the original assumes 4/4).
pub const BEATS_PER_BAR: usize = 4;
/// Safety cap for pathological durations.
const MAX_BEATS: usize = 500_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeatAnalysis {
    /// Estimated tempo (BPM) of the constant grid.
    pub bpm: f64,
    /// Grid step in seconds (`60 / bpm`).
    pub grid_step: f64,
    /// Full duration of the analysed audio, in seconds.
    pub duration_sec: f64,
    /// Beats on the grid, in time order, covering the whole file.
    pub beats: Vec<AnalyzedBeat>,
}

/// One analysed beat, carrying exactly the fields that later fill a cuefield
/// camera beat (the mr-cuefield `CameraBeat` layout).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalyzedBeat {
    pub time: f64,
    pub strength: f64,
    pub confidence: f64,
    pub impact: f64,
    pub low: f64,
    pub body: f64,
    pub snap: f64,
    pub combo: String,
    pub downbeat: bool,
    pub phrase: bool,
    pub primary: bool,
    pub camera: bool,
    pub pulse: bool,
    pub dj: bool,
    pub grid: bool,
    pub kick_only: bool,
    pub mass: f64,
    pub sharpness: f64,
    pub step: f64,
}

/// Analyse interleaved stereo samples (`L, R, L, R, ...`, as produced by
/// [`crate::decode_bytes`]) and return the camera-beat grid.
pub fn analyze_beats(samples: &[f32], sample_rate: u32) -> BeatAnalysis {
    if sample_rate == 0 || samples.len() < 2 {
        return BeatAnalysis {
            bpm: 0.0,
            grid_step: 0.0,
            duration_sec: 0.0,
            beats: Vec::new(),
        };
    }
    let frames = samples.len() / 2;
    let mut mono = Vec::with_capacity(frames);
    for i in 0..frames {
        mono.push((samples[2 * i] + samples[2 * i + 1]) * 0.5);
    }
    analyze_mono(&mono, sample_rate)
}

/// Analyse a mono buffer. Same grid as [`analyze_beats`]; useful for tests and
/// for callers that already downmixed.
pub fn analyze_beats_mono(mono: &[f32], sample_rate: u32) -> BeatAnalysis {
    if sample_rate == 0 {
        return BeatAnalysis {
            bpm: 0.0,
            grid_step: 0.0,
            duration_sec: 0.0,
            beats: Vec::new(),
        };
    }
    analyze_mono(mono, sample_rate)
}

fn analyze_mono(mono: &[f32], sample_rate: u32) -> BeatAnalysis {
    let duration_sec = mono.len() as f64 / sample_rate as f64;
    if mono.len() < 256 || duration_sec < 0.25 {
        return BeatAnalysis {
            bpm: 0.0,
            grid_step: 0.0,
            duration_sec,
            beats: Vec::new(),
        };
    }
    let hop = ((sample_rate as f64 * HOP_SECONDS).round() as usize).max(1);
    let hop_sec = hop as f64 / sample_rate as f64;
    let window = hann_window();
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_WINDOW);
    let envelope = onset_envelope(mono, hop, &window, fft.as_ref());
    if envelope.is_empty() {
        return BeatAnalysis {
            bpm: 0.0,
            grid_step: 0.0,
            duration_sec,
            beats: Vec::new(),
        };
    }
    let peak_flux = envelope.iter().copied().fold(0.0f32, f32::max);
    if peak_flux <= 1e-6 {
        // Silent or DC-only input: keep the neutral grid, no beats.
        return BeatAnalysis {
            bpm: 120.0,
            grid_step: 0.5,
            duration_sec,
            beats: Vec::new(),
        };
    }
    let analysis_sec = envelope.len() as f64 * hop_sec;
    let (grid_step, phase) = estimate_grid(&envelope, hop_sec, analysis_sec);
    let phase = refine_phase(&envelope, hop_sec, grid_step, phase);
    // The spectral flux of a window is attributed to its centre, so the
    // lattice found from the envelope sits half a window early; shift it so
    // beat times land on the onsets. Canonicalize into (-step/2, step/2] so a
    // beat on the file origin (t=0) is part of the grid.
    let lag = FFT_WINDOW as f64 * 0.5 / sample_rate as f64;
    let phase = if grid_step > 0.0 {
        let shifted = (phase + lag).rem_euclid(grid_step);
        if shifted > grid_step * 0.5 {
            shifted - grid_step
        } else {
            shifted
        }
    } else {
        phase
    };
    build_beats(
        mono,
        sample_rate,
        duration_sec,
        grid_step,
        phase,
        &envelope,
        hop_sec,
        &window,
        fft.as_ref(),
    )
}

fn hann_window() -> Vec<f32> {
    (0..FFT_WINDOW)
        .map(|i| {
            0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FFT_WINDOW - 1) as f32).cos()
        })
        .collect()
}

/// Spectral-flux onset envelope over (at most) the first 15 minutes.
fn onset_envelope(mono: &[f32], hop: usize, window: &[f32], fft: &dyn Fft<f32>) -> Vec<f32> {
    let total = if mono.len() >= FFT_WINDOW {
        (mono.len() - FFT_WINDOW) / hop + 1
    } else {
        1
    };
    let cap = (MAX_ENVELOPE_SECONDS / HOP_SECONDS) as usize + 4;
    let frames = total.min(cap);
    let mut envelope = Vec::with_capacity(frames);
    let mut buf = vec![Complex::new(0.0f32, 0.0); FFT_WINDOW];
    let mut prev = vec![0.0f32; FFT_WINDOW / 2];
    for frame in 0..frames {
        let start = frame * hop;
        for (i, w) in window.iter().enumerate() {
            let s = mono.get(start + i).copied().unwrap_or(0.0);
            buf[i] = Complex::new(s * w, 0.0);
        }
        fft.process(&mut buf);
        let mut flux = 0.0f32;
        for k in 1..FFT_WINDOW / 2 {
            let mag = buf[k].norm() / FFT_WINDOW as f32;
            let diff = mag - prev[k];
            if diff > 0.0 {
                flux += diff;
            }
            prev[k] = mag;
        }
        envelope.push(flux);
    }
    envelope
}

/// Coarse step from the envelope autocorrelation, then a fine grid search
/// around it that maximises onset alignment.
fn estimate_grid(envelope: &[f32], hop_sec: f64, analysis_sec: f64) -> (f64, f64) {
    let coarse = estimate_tempo_step(envelope, hop_sec);
    refine_grid(envelope, hop_sec, coarse, analysis_sec)
}

/// Autocorrelation tempo estimate with a log-Gaussian prior centred on
/// 120 BPM and a half-weight harmonic (double-lag) term so octave errors
/// prefer the base tempo.
fn estimate_tempo_step(envelope: &[f32], hop_sec: f64) -> f64 {
    let n = envelope.len();
    let min_lag = ((60.0 / MAX_BPM) / hop_sec).round().max(1.0) as usize;
    let max_lag = ((60.0 / MIN_BPM) / hop_sec).round().max(1.0) as usize;
    if n < max_lag + 8 || max_lag <= min_lag {
        return 0.5;
    }
    let mean = envelope.iter().sum::<f32>() / n as f32;
    let centered: Vec<f32> = envelope.iter().map(|v| v - mean).collect();
    let max_lag2 = (max_lag * 2).min(n - 1);
    let mut corr = vec![0.0f64; max_lag2 + 1];
    for (lag, slot) in corr.iter_mut().enumerate().take(max_lag2 + 1).skip(1) {
        let count = n - lag;
        let mut acc = 0.0f64;
        for i in 0..count {
            acc += centered[i] as f64 * centered[i + lag] as f64;
        }
        *slot = acc / count as f64;
    }
    let mut best_lag = min_lag;
    let mut best_score = f64::NEG_INFINITY;
    for lag in min_lag..=max_lag.min(n - 1) {
        let bpm = 60.0 / (lag as f64 * hop_sec);
        let prior = (-0.5 * ((bpm / 120.0).log2() / 0.9).powi(2)).exp();
        let mut score = corr[lag] * prior;
        let double = lag * 2;
        if double <= max_lag2 {
            score += 0.5 * corr[double] * prior;
        }
        if score > best_score {
            best_score = score;
            best_lag = lag;
        }
    }
    // Sub-frame refinement of the correlation peak.
    let mut refined = best_lag as f64;
    if best_lag > 1 && best_lag < max_lag2 {
        let y0 = corr[best_lag - 1];
        let y1 = corr[best_lag];
        let y2 = corr[best_lag + 1];
        let denom = y0 - 2.0 * y1 + y2;
        if denom.abs() > 1e-12 {
            let delta = 0.5 * (y0 - y2) / denom;
            refined += delta.clamp(-0.5, 0.5);
        }
    }
    (refined * hop_sec).clamp(60.0 / MAX_BPM, 60.0 / MIN_BPM)
}

fn refine_grid(envelope: &[f32], hop_sec: f64, coarse_step: f64, analysis_sec: f64) -> (f64, f64) {
    let candidates = 49usize;
    let mut best_step = coarse_step;
    let mut best_phase = 0.0;
    let mut best_score = f32::NEG_INFINITY;
    for i in 0..candidates {
        let factor = 0.97 + 0.06 * (i as f64) / (candidates - 1) as f64;
        let step = (coarse_step * factor).clamp(60.0 / MAX_BPM, 60.0 / MIN_BPM);
        let phase = best_phase_for(envelope, hop_sec, step, analysis_sec);
        let score = grid_score(envelope, hop_sec, step, phase, analysis_sec);
        if score > best_score {
            best_score = score;
            best_step = step;
            best_phase = phase;
        }
    }
    (best_step, best_phase)
}

/// Phase offset in seconds within `[0, step)` maximising the onset alignment.
/// One candidate per 10 ms hop slot; ties keep the earliest phase so a click
/// track anchored on the origin reports phase 0 rather than the equivalent
/// phase one step later.
fn best_phase_for(envelope: &[f32], hop_sec: f64, step: f64, analysis_sec: f64) -> f64 {
    let slots = ((step / hop_sec).round() as usize).clamp(1, 512);
    let mut best_phase = 0.0;
    let mut best_score = f32::NEG_INFINITY;
    for slot in 0..slots {
        let phase = slot as f64 * hop_sec;
        let score = grid_score(envelope, hop_sec, step, phase, analysis_sec);
        if score > best_score {
            best_score = score;
            best_phase = phase;
        }
    }
    best_phase
}

/// Mean onset-envelope peak (within +/-2 frames) along the grid.
/// Re-anchors the lattice on the strongest onset peak (mod one beat). Two
/// equivalent lattices can tie within noise in [`grid_score`]; snapping the
/// phase to the global flux maximum keeps the first beat on a real onset so a
/// click track anchored at the origin reports beats at 0, 0.5, 1.0, …
fn refine_phase(envelope: &[f32], hop_sec: f64, step: f64, fallback: f64) -> f64 {
    if !(step > 0.0) || envelope.is_empty() {
        return fallback;
    }
    let mut best_idx = 0usize;
    let mut best_val = f32::MIN;
    for (i, value) in envelope.iter().enumerate() {
        if *value > best_val {
            best_val = *value;
            best_idx = i;
        }
    }
    if best_val <= 1e-6 {
        return fallback;
    }
    let peak_t = best_idx as f64 * hop_sec;
    peak_t.rem_euclid(step)
}

fn grid_score(envelope: &[f32], hop_sec: f64, step: f64, phase: f64, analysis_sec: f64) -> f32 {
    if !(step > 0.0) || !step.is_finite() {
        return f32::NEG_INFINITY;
    }
    let mut t = phase;
    let mut sum = 0.0f32;
    let mut count = 0usize;
    while t < analysis_sec - 0.01 {
        let frame = (t / hop_sec).round() as isize;
        let mut peak = 0.0f32;
        for d in -2isize..=2 {
            let idx = frame + d;
            if idx >= 0 && (idx as usize) < envelope.len() {
                peak = peak.max(envelope[idx as usize]);
            }
        }
        sum += peak;
        count += 1;
        t += step;
        if count >= MAX_BEATS {
            break;
        }
    }
    if count == 0 {
        f32::NEG_INFINITY
    } else {
        sum / count as f32
    }
}

fn clamp01(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

fn percentile(values: &[f32], p: f64) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut copy = values.to_vec();
    copy.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let idx = (((copy.len() - 1) as f64) * p.clamp(0.0, 1.0)).round() as usize;
    copy[idx]
}

fn round_to(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    (value * factor).round() / factor
}

/// Build the beat grid and its per-beat metrics.
#[allow(clippy::too_many_arguments)]
fn build_beats(
    mono: &[f32],
    sample_rate: u32,
    duration_sec: f64,
    grid_step: f64,
    phase: f64,
    envelope: &[f32],
    hop_sec: f64,
    window: &[f32],
    fft: &dyn Fft<f32>,
) -> BeatAnalysis {
    let mut times = Vec::new();
    let mut t = phase.max(0.0);
    while t < duration_sec - 0.02 {
        times.push(t);
        t += grid_step;
        if times.len() >= MAX_BEATS {
            break;
        }
    }

    // Per-beat raw band energies from a fresh window at the beat onset.
    let bin_hz = sample_rate as f32 / FFT_WINDOW as f32;
    let mut buf = vec![Complex::new(0.0f32, 0.0); FFT_WINDOW];
    let mut lows = Vec::with_capacity(times.len());
    let mut bodies = Vec::with_capacity(times.len());
    let mut snaps = Vec::with_capacity(times.len());
    let mut vocals = Vec::with_capacity(times.len());
    for &time in &times {
        let start = ((time * sample_rate as f64).round() as usize).min(mono.len().saturating_sub(1));
        for (i, w) in window.iter().enumerate() {
            let s = mono.get(start + i).copied().unwrap_or(0.0);
            buf[i] = Complex::new(s * w, 0.0);
        }
        fft.process(&mut buf);
        lows.push(band_rms(&buf, bin_hz, 38.0, 165.0, FFT_WINDOW));
        bodies.push(band_rms(&buf, bin_hz, 165.0, 420.0, FFT_WINDOW));
        snaps.push(band_rms(&buf, bin_hz, 1800.0, 9200.0, FFT_WINDOW));
        vocals.push(band_rms(&buf, bin_hz, 420.0, 2600.0, FFT_WINDOW));
    }

    let low_ref = percentile(&lows, 0.86).max(0.0008);
    let body_ref = percentile(&bodies, 0.86).max(0.0008);
    let snap_ref = percentile(&snaps, 0.86).max(0.0008);
    let vocal_ref = percentile(&vocals, 0.86).max(0.0008);
    let low_floor = percentile(&lows, 0.22).max(0.0004);
    let low_ceil = percentile(&lows, 0.96).max(low_floor + 0.0004);

    let mut powers = Vec::with_capacity(times.len());
    for i in 0..times.len() {
        let low_tone = (lows[i] / low_ref).min(2.0);
        let body_tone = (bodies[i] / body_ref).min(2.0);
        let snap_tone = (snaps[i] / snap_ref).min(2.0);
        let vocal_tone = (vocals[i] / vocal_ref).min(2.0);
        let dominance =
            low_tone / (vocal_tone * 0.84 + body_tone * 0.36 + snap_tone * 0.10).max(0.001);
        powers.push(low_tone * 0.44 + body_tone * 0.16 + snap_tone * 0.08 + dominance.min(1.8) * 0.16);
    }
    let power_floor = percentile(&powers, 0.30);
    let power_ceil = percentile(&powers, 0.965).max(power_floor + 0.001);
    let onset_ref = percentile(envelope, 0.88).max(0.00025);

    let mut beats = Vec::with_capacity(times.len());
    for (index, &time) in times.iter().enumerate() {
        let slot = index % BEATS_PER_BAR;
        let low_tone = (lows[index] / low_ref).min(2.0);
        let snap_tone = (snaps[index] / snap_ref).min(2.0);
        let power_rel = clamp01((powers[index] - power_floor * 0.78) / (power_ceil - power_floor * 0.78));
        let low_rel = clamp01((lows[index] - low_floor) / (low_ceil - low_floor));
        let kick_rel =
            clamp01(power_rel * 0.74 + low_rel * 0.22 + clamp01((snap_tone - 0.26) / 1.70) * 0.04);
        let mut combo = match slot {
            0 => "downbeat",
            1 => "push",
            2 => "drop",
            _ => "rebound",
        }
        .to_string();
        if kick_rel > 0.84 && slot != 0 {
            combo = "accent".to_string();
        }
        let visual_rel = if kick_rel > 0.76 {
            0.76 + (kick_rel - 0.76) * 0.52
        } else {
            kick_rel
        };
        let down_lift = if slot == 0 {
            if visual_rel > 0.18 {
                0.016 + visual_rel * 0.036
            } else {
                visual_rel * 0.028
            }
        } else {
            0.0
        };
        let mut impact = (0.022 + visual_rel.powf(1.62) * 0.86 + down_lift).clamp(0.020, 0.88);
        let mut strength =
            (0.13 + visual_rel.powf(1.12) * 0.68 + down_lift * 0.70).clamp(0.12, 0.93);
        let soft_grid = kick_rel < 0.16;
        if soft_grid {
            let soft_mul = if slot == 0 { 0.48 } else { 0.30 };
            impact *= soft_mul;
            let section_gate = clamp01((kick_rel - 0.10) / 0.58);
            strength *= 0.58 + section_gate * 0.22;
        }
        let has_onset = if ((time / hop_sec) as usize) + 2 < envelope.len() {
            onset_near(envelope, time, hop_sec, onset_ref)
        } else {
            // Beyond the 15-minute envelope: fall back to low-band energy.
            kick_rel > 0.5
        };
        let confidence =
            (0.46 + kick_rel * 0.43 + if has_onset { 0.08 } else { -0.03 }).clamp(0.44, 0.99);
        let camera = impact >= 0.13 || (slot == 0 && kick_rel >= 0.14);
        let pulse = impact > 0.16 || (slot == 0 && kick_rel >= 0.18);
        let accent = combo == "accent";
        let low_mix = (0.52 + visual_rel * 0.32 + low_tone * 0.035
            - if accent { 0.10 } else { 0.0 })
        .clamp(0.42, 0.90);
        let body_mix = (0.060
            + visual_rel * 0.12
            + if combo == "push" { 0.18 } else { 0.0 }
            + if combo == "drop" { 0.24 } else { 0.0 })
        .clamp(0.035, 0.54);
        let snap_mix = (0.026
            + if accent { 0.40 } else { 0.0 }
            + if combo == "rebound" { 0.08 } else { 0.0 }
            + visual_rel * 0.038)
            .clamp(0.015, 0.62);
        let mass = (low_mix * 0.72 + visual_rel.powf(1.22) * 0.24).clamp(0.36, 0.94);
        let sharpness = (snap_mix * 1.18).clamp(0.03, 0.28);
        beats.push(AnalyzedBeat {
            time: round_to(time, 3),
            strength: round_to(strength as f64, 4),
            confidence: round_to(confidence as f64, 4),
            impact: round_to(impact as f64, 4),
            low: round_to(low_mix as f64, 4),
            body: round_to(body_mix as f64, 4),
            snap: round_to(snap_mix as f64, 4),
            combo,
            downbeat: slot == 0,
            phrase: false,
            primary: camera,
            camera,
            pulse,
            dj: false,
            grid: true,
            kick_only: false,
            mass: round_to(mass as f64, 4),
            sharpness: round_to(sharpness as f64, 4),
            step: round_to(grid_step, 6),
        });
    }

    BeatAnalysis {
        bpm: round_to(60.0 / grid_step, 2),
        grid_step: round_to(grid_step, 6),
        duration_sec,
        beats,
    }
}

fn onset_near(envelope: &[f32], time: f64, hop_sec: f64, threshold: f32) -> bool {
    let frame = (time / hop_sec).round() as isize;
    let mut peak = 0.0f32;
    for d in -2isize..=2 {
        let idx = frame + d;
        if idx >= 0 && (idx as usize) < envelope.len() {
            peak = peak.max(envelope[idx as usize]);
        }
    }
    peak > threshold
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic click track: a decaying 82 Hz thump plus a short tick at
    /// every beat, accented on the downbeat. Interleaved stereo.
    fn click_track(sample_rate: u32, seconds: f64, bpm: f64) -> Vec<f32> {
        let frames = (seconds * sample_rate as f64) as usize;
        let mut out = vec![0.0f32; frames.max(1) * 2];
        let step = 60.0 / bpm;
        let click_len = (0.06 * sample_rate as f64) as usize;
        let mut t = 0.0f64;
        let mut index = 0usize;
        while t < seconds - 0.05 {
            let start = (t * sample_rate as f64).round() as usize;
            let accent = if index % 4 == 0 { 1.0f32 } else { 0.62 };
            for i in 0..click_len {
                let time = i as f32 / sample_rate as f32;
                let env = (-time * 55.0).exp();
                let thump = (2.0 * std::f32::consts::PI * 82.0 * time).sin() * 0.7;
                let tick = if i < 96 { 1.0 - i as f32 / 96.0 } else { 0.0 };
                let value = ((thump + tick) * env * accent * 0.8).clamp(-1.0, 1.0);
                if start + i < frames {
                    out[(start + i) * 2] += value;
                    out[(start + i) * 2 + 1] += value;
                }
            }
            t += step;
            index += 1;
        }
        out
    }

    #[test]
    fn analyze_beats_locks_120_bpm_click_track() {
        let sample_rate = 44_100u32;
        let samples = click_track(sample_rate, 12.0, 120.0);
        let analysis = analyze_beats(&samples, sample_rate);
        assert!(
            (analysis.bpm - 120.0).abs() <= 2.0,
            "bpm {} not within 2 of 120",
            analysis.bpm
        );
        assert!(
            analysis.beats.len() >= 20 && analysis.beats.len() <= 26,
            "unexpected beat count {}",
            analysis.beats.len()
        );
        let first = analysis.beats.first().expect("beats");
        assert!(
            first.time <= 0.06,
            "first beat {} is not near the grid origin",
            first.time
        );
        for beat in analysis.beats.iter().take(8) {
            let phase = (beat.time / 0.5).fract();
            let distance = phase.min(1.0 - phase) * 0.5;
            assert!(distance < 0.04, "beat {} off the 0.5 s lattice", beat.time);
            assert!(beat.grid);
            assert!(!beat.dj);
            assert!(!beat.kick_only);
            assert!(beat.step > 0.0);
        }
        let downbeats = analysis.beats.iter().filter(|b| b.downbeat).count();
        assert_eq!(downbeats, analysis.beats.len().div_ceil(BEATS_PER_BAR));
        assert!((analysis.duration_sec - 12.0).abs() < 1e-6);
        assert!((analysis.grid_step - 0.5).abs() < 0.05);
    }

    #[test]
    fn silent_input_yields_neutral_analysis() {
        let samples = vec![0.0f32; 48_000 * 2];
        let analysis = analyze_beats(&samples, 48_000);
        assert!(analysis.beats.is_empty());
        assert!((analysis.grid_step - 0.5).abs() < 1e-9);
        assert!((analysis.bpm - 120.0).abs() < 1e-9);
    }

    #[test]
    fn beat_analysis_round_trips_through_json() {
        let samples = click_track(22_050, 4.0, 120.0);
        let analysis = analyze_beats(&samples, 22_050);
        assert!(!analysis.beats.is_empty());
        let json = serde_json::to_string(&analysis).expect("serialize");
        let back: BeatAnalysis = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(analysis, back);
    }
}