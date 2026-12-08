//! Live sonic monitor (`public/js/modules/03-beat/06-sonic-audio-monitor.js`).
//!
//! The browser feeds `AnalyserNode` byte spectra (512 bins) into an 8-band +
//! 6 kick-window detector: weighted band RMS, flux history with sensitivity-
//! dependent thresholds, a drum gate, a noise-floor kick envelope and an
//! auto band tracker. Rust computes the same spectrum from its own FFT and
//! passes byte-normalised values (0..1, the AnalyserNode `db → byte`
//! mapping) into [`SonicMonitor::update`], so the detector thresholds keep
//! the same meaning.

use std::collections::VecDeque;

/// Band definitions (Hz).
const BANDS: [(&str, f64, f64); 8] = [
    ("subBass", 32.0, 58.0),
    ("bass", 58.0, 118.0),
    ("lowMid", 118.0, 260.0),
    ("mid", 260.0, 720.0),
    ("highMid", 720.0, 1800.0),
    ("presence", 1800.0, 4200.0),
    ("brilliance", 4200.0, 9000.0),
    ("air", 9000.0, 16000.0),
];

const KICK_WINDOWS: [(&str, f64, f64, f64); 6] = [
    ("Deep", 36.0, 82.0, 1.04),
    ("Club", 46.0, 118.0, 1.22),
    ("Kick", 54.0, 142.0, 1.16),
    ("Punch", 68.0, 156.0, 1.02),
    ("Body", 86.0, 190.0, 0.86),
    ("Wide", 38.0, 155.0, 0.78),
];

const KICK_SUB: (f64, f64) = (38.0, 78.0);
const KICK_WIDE: (f64, f64) = (38.0, 155.0);
const KICK_CORE: (f64, f64) = (52.0, 165.0);
const BODY_BAND: (f64, f64) = (165.0, 420.0);
const VOCAL_BAND: (f64, f64) = (420.0, 2600.0);
const SNAP_BAND: (f64, f64) = (1800.0, 9200.0);

/// Sensitivity parameters (`sonicAudioBeatParams`): (stdDevGain, floor,
/// minTriggerFlux) at 0 / 50 / 100.
const SENS_PARAMS: [(f64, f64, f64); 3] = [(2.6, 0.050, 0.070), (1.8, 0.028, 0.045), (1.1, 0.016, 0.025)];

fn blend(rate: f64, dt: f64) -> f64 {
    (1.0 - (-rate * dt).exp()).clamp(0.0, 1.0)
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, Default)]
struct Kick {
    noise_floor: f64,
    kick_level: f64,
    kick_onset: f64,
    kick_envelope: f64,
}

/// One monitor frame (the `sonicDetailed` frame the camera bridge reads).
#[derive(Clone, Copy, Debug, Default)]
pub struct SonicFrame {
    pub sub_bass: f32,
    pub bass: f32,
    pub low_mid: f32,
    pub mid: f32,
    pub high_mid: f32,
    pub presence: f32,
    pub brilliance: f32,
    pub air: f32,
    pub kick_sub: f32,
    pub kick_core: f32,
    pub kick_punch: f32,
    pub kick_wide: f32,
    pub body: f32,
    pub vocal: f32,
    pub snap: f32,
    pub low_drive: f32,
    pub low_dominance: f32,
    pub energy: f32,
    pub kick_envelope: f32,
    pub kick_onset: f32,
    pub kick_confidence: f32,
    pub kick_low_dominance: f32,
    pub trigger_pulse: f32,
    /// `displayedFlux` used by the camera onset formula.
    pub kick_flux: f32,
    pub triggered: bool,
    pub strength: f32,
    pub sharpness: f32,
    pub smoothness: f32,
    pub density: f32,
    pub onset: f32,
}

/// The camera-facing sample (`readSonicRealtimeCameraSample`).
#[derive(Clone, Copy, Debug, Default)]
pub struct SonicCameraSample {
    pub low: f32,
    pub kick: f32,
    pub onset: f32,
    pub low_presence: f32,
    pub low_attack: f32,
    pub score: f32,
    pub strength: f32,
    pub low_dominance: f32,
    pub low_flux_dominance: f32,
    /// `onset || instantaneous rise` for the frame.
    pub hit: bool,
}

pub struct SonicMonitor {
    sample_rate: f64,
    bins: usize,
    /// 1 when auto tracking is on (default true).
    pub enabled: bool,
    pub auto_track: bool,
    /// 0..100 (`settings.sensitivity`).
    pub sensitivity: u32,
    pub pulse_strength: u32,
    tracker_sensitivity: f64,
    flux_history: VecDeque<f64>,
    window_levels: [f64; 6],
    prev_levels: [f64; 6],
    window_scores: [f64; 6],
    active_window: usize,
    smoothed_flux: f64,
    prev_smoothed_flux: f64,
    cooldown: f64,
    beat_hold: i32,
    pulse: f64,
    kick: Kick,
    // Smoothed band values for the frame.
    smooth: [f64; 8],
    smooth_kick: [f64; 4],
    smooth_body: f64,
    smooth_vocal: f64,
    smooth_snap: f64,
    smooth_energy: f64,
    last_hit_at: f64,
    clock: f64,
    tempo_gap: f64,
}

impl SonicMonitor {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(8000) as f64,
            bins: 512,
            enabled: true,
            auto_track: true,
            sensitivity: 100,
            pulse_strength: 62,
            tracker_sensitivity: 0.9,
            flux_history: VecDeque::with_capacity(90),
            window_levels: [0.0; 6],
            prev_levels: [0.0; 6],
            window_scores: [0.0; 6],
            active_window: 2,
            smoothed_flux: 0.0,
            prev_smoothed_flux: 0.0,
            cooldown: 0.0,
            beat_hold: 0,
            pulse: 0.0,
            kick: Kick::default(),
            smooth: [0.0; 8],
            smooth_kick: [0.0; 4],
            smooth_body: 0.0,
            smooth_vocal: 0.0,
            smooth_snap: 0.0,
            smooth_energy: 0.0,
            last_hit_at: -10.0,
            clock: 0.0,
            tempo_gap: 0.0,
        }
    }

    pub fn tempo_gap(&self) -> f64 {
        self.tempo_gap
    }

    pub fn last_hit_at(&self) -> f64 {
        self.last_hit_at
    }

    fn hz_range(&self, hz0: f64, hz1: f64) -> (usize, usize) {
        let bin_hz = self.sample_rate * 0.5 / self.bins as f64;
        let a = (hz0 / bin_hz).floor().max(0.0) as usize;
        let b = (hz1 / bin_hz).ceil().min(self.bins as f64 - 1.0) as usize;
        (a.min(b), b)
    }

    fn weighted_rms(&self, spectrum: &[f32], hz0: f64, hz1: f64) -> f64 {
        let (a, b) = self.hz_range(hz0, hz1);
        let half = ((b - a + 1) as f64 * 0.5).max(1.0);
        let center = (a + b) as f64 * 0.5;
        let mut sum = 0.0;
        let mut weight_sum = 0.0;
        for (i, bin) in spectrum.iter().enumerate().take(b + 1).skip(a) {
            let w = 0.38 + 0.62 * (1.0 - (i as f64 - center).abs() / half).max(0.0);
            let v = *bin as f64;
            sum += v * v * w;
            weight_sum += w;
        }
        if weight_sum <= 0.0 {
            return 0.0;
        }
        (sum / weight_sum).sqrt()
    }

    fn flat_rms(&self, spectrum: &[f32], hz0: f64, hz1: f64) -> f64 {
        let (a, b) = self.hz_range(hz0, hz1);
        let mut sum = 0.0;
        let mut count = 0usize;
        for bin in spectrum.iter().take(b + 1).skip(a) {
            let v = *bin as f64;
            sum += v * v;
            count += 1;
        }
        if count == 0 {
            0.0
        } else {
            (sum / count as f64).sqrt()
        }
    }

    fn beat_params(&self) -> (f64, f64, f64) {
        let s = self.sensitivity.min(100) as f64;
        let (low, normal, high) = (SENS_PARAMS[0], SENS_PARAMS[1], SENS_PARAMS[2]);
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        if s <= 50.0 {
            let t = s / 50.0;
            (
                lerp(low.0, normal.0, t),
                lerp(low.1, normal.1, t),
                lerp(low.2, normal.2, t),
            )
        } else {
            let t = (s - 50.0) / 50.0;
            (
                lerp(normal.0, high.0, t),
                lerp(normal.1, high.1, t),
                lerp(normal.2, high.2, t),
            )
        }
    }

    /// Processes one spectrum frame. `spectrum` holds `bins` values in 0..1
    /// (the AnalyserNode byte mapping); `dt` is the frame delta in seconds.
    pub fn update(&mut self, spectrum: &[f32], dt: f64) -> SonicFrame {
        let dt = dt.clamp(1.0 / 240.0, 0.1);
        self.clock += dt;
        if !self.enabled || spectrum.len() < 8 {
            self.decay_idle(dt);
            return SonicFrame::default();
        }
        if spectrum.len() != self.bins {
            self.bins = spectrum.len().max(8);
        }
        // Band levels.
        let mut bands = [0.0f64; 8];
        for (i, (_, hz0, hz1)) in BANDS.iter().enumerate() {
            bands[i] = self.weighted_rms(spectrum, *hz0, *hz1);
        }
        let kick_sub = self.weighted_rms(spectrum, KICK_SUB.0, KICK_SUB.1);
        let kick_core = self.weighted_rms(spectrum, KICK_CORE.0, KICK_CORE.1);
        let kick_punch = self.weighted_rms(spectrum, 72.0, 190.0);
        let kick_wide = self.weighted_rms(spectrum, KICK_WIDE.0, KICK_WIDE.1);
        let body = self.weighted_rms(spectrum, BODY_BAND.0, BODY_BAND.1);
        let vocal = self.flat_rms(spectrum, VOCAL_BAND.0, VOCAL_BAND.1);
        let snap = self.flat_rms(spectrum, SNAP_BAND.0, SNAP_BAND.1);
        let low_drive = clamp01(kick_core * 0.86 + kick_sub * 0.42 + body * 0.10);
        let low_dominance = low_drive / (vocal * 0.72 + body * 0.34 + snap * 0.12).max(0.001);
        let energy = clamp01(bands.iter().sum::<f64>() / 8.0 * 0.82 + low_drive * 0.18);

        // Window levels + flux.
        let mut window_levels = [0.0f64; 6];
        for (i, (_, hz0, hz1, _)) in KICK_WINDOWS.iter().enumerate() {
            window_levels[i] = self.weighted_rms(spectrum, *hz0, *hz1);
        }
        let mut raw_flux = 0.0;
        for i in 0..6 {
            let flux = (window_levels[i] - self.prev_levels[i]).max(0.0);
            let dominance_boost = (low_dominance.clamp(0.65, 2.25)) / 2.25;
            self.window_scores[i] = self.window_scores[i] * 0.945
                + flux * KICK_WINDOWS[i].3 * (0.70 + dominance_boost * 0.70);
            if i == self.active_window {
                raw_flux = flux;
            }
        }
        if self.auto_track {
            let active = self.active_window;
            for i in 0..6 {
                if self.window_scores[i] > self.window_scores[active] * 1.10 {
                    self.active_window = i;
                }
            }
        }
        self.prev_levels = window_levels;
        self.window_levels = window_levels;
        self.smoothed_flux += (raw_flux - self.smoothed_flux) * 0.46;
        let (std_gain, floor, min_flux) = self.beat_params();
        let n = self.flux_history.len().max(1) as f64;
        let mean = self.flux_history.iter().sum::<f64>() / n;
        let var = (self.flux_history.iter().map(|v| v * v).sum::<f64>() / n
            - mean * mean)
            .max(0.0);
        let std = var.sqrt();
        let threshold = (mean + std * std_gain).max(floor);
        self.cooldown = (self.cooldown - dt).max(0.0);
        let low_gate = if low_drive > 0.0 { low_drive } else { window_levels[self.active_window] };
        let vocal_mask = vocal * 0.62 + snap * 0.16;
        let drum_gate = low_gate > 0.045
            && (low_dominance > 0.78 || low_gate > vocal_mask * 1.04 || kick_sub > 0.085);
        let instant_rise = raw_flux > threshold && raw_flux >= min_flux;
        let peak_confirm = self.prev_smoothed_flux > threshold
            && self.prev_smoothed_flux >= self.smoothed_flux
            && self.prev_smoothed_flux >= min_flux * 0.86;
        let onset = self.cooldown <= 0.0 && drum_gate && (instant_rise || peak_confirm);
        let displayed_flux = if instant_rise {
            raw_flux
        } else if onset {
            self.prev_smoothed_flux.max(self.smoothed_flux)
        } else {
            self.smoothed_flux
        };
        if self.flux_history.len() >= 90 {
            self.flux_history.pop_front();
        }
        self.flux_history.push_back(self.smoothed_flux);
        if onset {
            self.cooldown = 0.12;
            self.last_hit_at = self.clock;
        }
        self.prev_smoothed_flux = self.smoothed_flux;
        let kick_level = window_levels[self.active_window].max(low_drive);
        let kick_confidence = (displayed_flux / (threshold * 1.85).max(0.001)).clamp(0.0, 1.0);
        let kick_low_dominance = (low_dominance / 1.8).clamp(0.0, 1.0);

        // Kick envelope.
        let k = &mut self.kick;
        let safe_raw = clamp01(kick_level);
        let floor_rate = if safe_raw > k.noise_floor { 1.15 } else { 0.35 };
        k.noise_floor += (safe_raw - k.noise_floor) * blend(floor_rate, dt);
        let level = clamp01(safe_raw - k.noise_floor - 0.025);
        let breath_target = (level * 0.18).min(0.11);
        let onset_target = if onset { (level * 0.95).max(0.48) } else { 0.0 };
        let target = breath_target.max(onset_target);
        let rate = if target > k.kick_envelope { 42.0 } else { 11.5 };
        k.kick_envelope =
            breath_target.max(k.kick_envelope + (target - k.kick_envelope) * blend(rate, dt));
        k.kick_level = level;
        k.kick_onset = if onset { 1.0 } else { 0.0 };
        let kick_envelope = clamp01(k.kick_envelope);

        // Trigger path (auto) + pulse decay.
        let mut triggered = false;
        let mut strength = 0.0f64;
        if self.auto_track {
            let flux = raw_flux
                .max(kick_confidence * 0.30)
                .max(displayed_flux * 0.72);
            self.smoothed_flux += (flux - self.smoothed_flux) * 0.48;
            let multiplier = (5.0 - self.tracker_sensitivity * 4.0).max(0.1);
            let n2 = self.flux_history.len().max(1) as f64;
            let mean2 = self.flux_history.iter().sum::<f64>() / n2;
            let var2 = (self.flux_history.iter().map(|v| v * v).sum::<f64>() / n2
                - mean2 * mean2)
                .max(0.0);
            let adaptive = (mean2 + var2.sqrt() * multiplier).max(0.01);
            let is_peak = k.kick_onset > 0.0
                || (flux > adaptive && flux > self.prev_smoothed_flux * 1.04);
            if self.beat_hold > 0 {
                self.beat_hold -= 1;
            } else if is_peak {
                triggered = true;
                self.beat_hold = (8.0 + (1.0 - self.pulse_strength as f64 / 100.0) * 10.0)
                    .round()
                    .max(3.0) as i32;
                strength = clamp01(
                    (flux * 24.0).max(kick_confidence * 0.68 + energy * 0.32)
                        * (self.pulse_strength as f64 / 100.0),
                );
            }
        }
        self.pulse = (self.pulse * 0.10f64.powf(dt)).max(if triggered { strength } else { 0.0 });

        // Frame aggregation (attack/release smoothing).
        let smooth = |cur: &mut f64, next: f64, rate_up: f64, rate_dn: f64| {
            let rate = if next > *cur { rate_up } else { rate_dn };
            *cur += (next - *cur) * blend(rate, dt);
        };
        for i in 0..8 {
            smooth(&mut self.smooth[i], bands[i], 34.0, 10.0);
        }
        for (i, v) in [kick_sub, kick_core, kick_punch, kick_wide].iter().enumerate() {
            smooth(&mut self.smooth_kick[i], *v, 34.0, 10.0);
        }
        smooth(&mut self.smooth_body, body, 34.0, 10.0);
        smooth(&mut self.smooth_vocal, vocal, 34.0, 10.0);
        smooth(&mut self.smooth_snap, snap, 30.0, 9.0);
        smooth(&mut self.smooth_energy, energy, 28.0, 8.0);
        let kick_env = clamp01(kick_envelope.max(self.pulse).max(0.0));
        let treble = self.smooth[6].max(self.smooth[7]);
        let brightness = treble.max(self.smooth[5]);
        let sharpness = brightness * 0.42 + self.smooth_snap * 0.14 + k.kick_onset * 0.28;
        let smoothness = (1.0 - treble * 0.32 + self.smooth[3] * 0.12).clamp(0.0, 1.0);
        let density = (0.40
            + treble * 0.24
            + self.smooth_vocal * 0.12
            + kick_env * 0.16)
            .clamp(0.0, 1.0);
        SonicFrame {
            sub_bass: self.smooth[0] as f32,
            bass: self.smooth[1] as f32,
            low_mid: self.smooth[2] as f32,
            mid: self.smooth[3] as f32,
            high_mid: self.smooth[4] as f32,
            presence: self.smooth[5] as f32,
            brilliance: self.smooth[6] as f32,
            air: self.smooth[7] as f32,
            kick_sub: self.smooth_kick[0] as f32,
            kick_core: self.smooth_kick[1] as f32,
            kick_punch: self.smooth_kick[2] as f32,
            kick_wide: self.smooth_kick[3] as f32,
            body: self.smooth_body as f32,
            vocal: self.smooth_vocal as f32,
            snap: self.smooth_snap as f32,
            low_drive: low_drive as f32,
            low_dominance: low_dominance as f32,
            energy: self.smooth_energy as f32,
            kick_envelope: kick_env as f32,
            kick_onset: k.kick_onset as f32,
            kick_confidence: kick_confidence as f32,
            kick_low_dominance: kick_low_dominance as f32,
            trigger_pulse: self.pulse as f32,
            kick_flux: displayed_flux as f32,
            triggered,
            strength: strength as f32,
            sharpness: sharpness as f32,
            smoothness: smoothness as f32,
            density: density as f32,
            onset: onset as u8 as f32,
        }
    }

    /// Camera-facing sample (`readSonicRealtimeCameraSample`).
    pub fn camera_sample(&self, frame: &SonicFrame) -> SonicCameraSample {
        let low = clamp01(frame.sub_bass as f64 * 0.58 + frame.bass as f64 * 0.78
            + frame.low_mid as f64 * 0.28);
        let kick = clamp01(
            (frame.kick_envelope as f64)
                .max(frame.trigger_pulse as f64)
                .max(0.0),
        );
        let onset = clamp01(
            frame.kick_flux as f64 * 1.55
                + frame.kick_onset as f64 * 0.24
                + frame.onset as f64 * 0.16
                + frame.trigger_pulse as f64 * 0.18,
        );
        let low_presence = clamp01(low + kick * 0.26);
        let low_attack =
            (onset * 0.055 + kick * 0.018 + frame.kick_low_dominance as f64 * 0.018).clamp(0.0, 0.14);
        let score = clamp01(
            frame.kick_confidence as f64 * 0.52
                + onset * 0.30
                + kick * 0.16
                + frame.kick_low_dominance as f64 * 0.12,
        );
        let strength = clamp01(0.34 + kick * 0.26 + low * 0.22 + onset * 0.24);
        let low_dominance = (low
            / (frame.mid as f64 * 0.58 + frame.high_mid as f64 * 0.32 + frame.presence as f64 * 0.18)
                .max(0.001))
        .max(0.70)
        .max(0.78 + frame.kick_low_dominance as f64 * 0.70);
        let low_flux_dominance =
            (0.82 + onset * 1.28 + frame.kick_low_dominance as f64 * 0.24).max(0.96);
        SonicCameraSample {
            low: low as f32,
            kick: kick as f32,
            onset: onset as f32,
            low_presence: low_presence as f32,
            low_attack: low_attack as f32,
            score: score as f32,
            strength: strength as f32,
            low_dominance: low_dominance as f32,
            low_flux_dominance: low_flux_dominance as f32,
            hit: frame.onset > 0.5 || frame.triggered,
        }
    }

    fn decay_idle(&mut self, dt: f64) {
        let k = 0.08f64.powf(dt.max(0.001));
        for v in self.smooth.iter_mut() {
            *v *= k;
        }
        for v in self.smooth_kick.iter_mut() {
            *v *= k;
        }
        self.smooth_body *= k;
        self.smooth_vocal *= k;
        self.smooth_snap *= k;
        self.smooth_energy *= k;
        self.pulse *= k;
        self.kick.kick_envelope *= k;
        self.kick.kick_level *= k;
        self.smoothed_flux *= k;
    }
}
