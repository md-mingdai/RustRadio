//! Dual-deck playback primitives for the cuefield automixer.
//!
//! Port of the WebAudio half of
//! `public/js/modules/05-playback/18-cuefield-automix-integration.js`
//! (`cuefieldCreatePreparedAudioGraph`, `cuefieldRunEqualPowerCrossfade`,
//! `cuefieldVolumeCurveValue`, `cuefieldAnimateDeckVolume`) plus the incoming
//! entry curve of `13-playback-start-audio.js`
//! (`ALBUM_GAPLESS_NEXT_ATTACK_MS = 56`, `ALBUM_GAPLESS_NEXT_ENTRY_FLOOR =
//! 0.90`).
//!
//! A deck owns a decoded stereo buffer resampled to the device rate. The
//! cpal callback renders both decks through the mixer in `lib.rs`; live
//! parameters (gain target/ramp, playback rate, echo) are published through
//! `AtomicU32` snapshots holding `f32::to_bits` so control threads never wait
//! on the render lock for more than a store. The gain envelope itself is
//! callback-owned state, re-anchored whenever the control side bumps a
//! generation counter (release/acquire paired), which makes repeated
//! `set_gain` calls (the crossfade driver writes every ~40 ms) converge
//! smoothly instead of restarting from zero.
//!
//! Rate changes resample with linear interpolation between frames — a
//! documented simplification of the browser's `playbackRate` (which runs a
//! full sample-rate converter inside WebAudio). Within the cuefield clamp of
//! 0.94..1.06 the difference is inaudible.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};

/// Deck B filter chain from `cuefieldCreatePreparedAudioGraph`.
pub const FILTER_HP_FREQ: f32 = 20.0;
/// Lowshelf shelf frequency (`graph.bassNode.frequency.value`).
pub const FILTER_LOWSHELF_FREQ: f32 = 180.0;
/// Peaking bell centre frequency (`graph.midNode.frequency.value`).
pub const FILTER_PEAK_FREQ: f32 = 1200.0;
/// Peaking bell Q (`graph.midNode.Q.value`).
pub const FILTER_PEAK_Q: f32 = 0.72;
/// Highshelf shelf frequency (`graph.highNode.frequency.value`).
pub const FILTER_HIGHSHELF_FREQ: f32 = 5200.0;
/// Maximum echo buffer (`audioCtx.createDelay(2)`), in seconds.
pub const ECHO_MAX_DELAY_SEC: f32 = 2.0;
/// Default echo delay: half a beat at 120 BPM (`delayBeats = 0.5` fallback).
pub const ECHO_DEFAULT_DELAY_SEC: f32 = 0.25;
/// Echo feedback clamp from `cuefieldApplyGraphEcho`.
pub const ECHO_MAX_FEEDBACK: f32 = 0.72;
/// Echo wet clamp from `cuefieldApplyGraphEcho`.
pub const ECHO_MAX_WET: f32 = 0.5;
/// Crossfade attack segment (`ALBUM_GAPLESS_NEXT_ATTACK_MS`).
pub const CROSSFADE_ATTACK_MS: f32 = 56.0;
/// Gain floor reached at the end of the attack
/// (`ALBUM_GAPLESS_NEXT_ENTRY_FLOOR`).
pub const CROSSFADE_ENTRY_FLOOR: f32 = 0.90;
/// Minimum playback rate (`media.playbackRate` clamp in
/// `cuefieldApplyTimelineAction`).
pub const RATE_MIN: f32 = 0.94;
/// Maximum playback rate (`media.playbackRate` clamp in
/// `cuefieldApplyTimelineAction`).
pub const RATE_MAX: f32 = 1.06;
/// Default master volume, matching the legacy `Player` default.
pub const DEFAULT_VOLUME: f32 = 0.72;
/// Legacy gain slew coefficient (per rendered frame). The pre-deck engine
/// approached its target with `gain += (target - gain) * 0.00006`; the legacy
/// engine paths keep that exact first-order slew (time constant ~347 ms at
/// 48 kHz) so single-deck playback stays sample-identical.
pub(crate) const LEGACY_SLEW_COEFF: f32 = 0.00006;
/// Stop threshold below which the deck gain counts as silent (legacy 0.0004).
const GAIN_EPSILON: f32 = 0.0004;

/// Shared f32 parameter snapshot: control threads store `f32::to_bits`, the
/// audio thread loads them with `Relaxed` (each parameter is independent).
#[derive(Default)]
pub(crate) struct AtomicParams([AtomicU32; 8]);

impl AtomicParams {
    pub(crate) fn set(&self, idx: usize, value: f32) {
        self[idx].store(value.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn get(&self, idx: usize) -> f32 {
        f32::from_bits(self[idx].load(Ordering::Relaxed))
    }

    /// Ramp generation counter (release/acquire paired with [`Self::bump`]).
    pub(crate) fn generation(&self) -> f32 {
        f32::from_bits(self[param::GAIN_GEN].load(Ordering::Acquire))
    }

    /// Bump the ramp generation, publishing all relaxed parameter stores that
    /// happened before this call.
    pub(crate) fn bump(&self) {
        let next = f32::from_bits(self[param::GAIN_GEN].load(Ordering::Relaxed)) + 1.0;
        self[param::GAIN_GEN].store(next.to_bits(), Ordering::Release);
    }
}

impl std::ops::Index<usize> for AtomicParams {
    type Output = AtomicU32;

    fn index(&self, index: usize) -> &Self::Output {
        &self.0[index]
    }
}

/// One of the two crossfade decks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeckId {
    /// Main deck; the legacy single-track `AudioEngine` methods drive it.
    A,
    /// Incoming cuefield deck with the filter/echo chain of the original.
    B,
}

impl DeckId {
}

/// Biquad kinds the deck chain supports, mirroring the WebAudio nodes of the
/// prepared cuefield graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FilterKind {
    /// 20 Hz highpass (`graph.filterNode`); gain is ignored, as in WebAudio.
    #[default]
    Highpass,
    /// 180 Hz lowshelf (`graph.bassNode`); the cuefield gain knob is in dB.
    Lowshelf,
    /// 1200 Hz peaking bell (`graph.midNode`); Q 0.72 by default.
    Peaking,
    /// 5200 Hz highshelf (`graph.highNode`); the cuefield gain knob is in dB.
    Highshelf,
}

impl FilterKind {
    const ALL: [FilterKind; 4] = [
        FilterKind::Highpass,
        FilterKind::Lowshelf,
        FilterKind::Peaking,
        FilterKind::Highshelf,
    ];

    fn stage_index(self) -> usize {
        match self {
            Self::Highpass => 0,
            Self::Lowshelf => 1,
            Self::Peaking => 2,
            Self::Highshelf => 3,
        }
    }

    /// Cookbook default Q matching the original graph nodes.
    fn default_q(self) -> f32 {
        match self {
            Self::Peaking => FILTER_PEAK_Q,
            Self::Highpass => std::f32::consts::FRAC_1_SQRT_2,
            _ => 1.0,
        }
    }

    fn default_freq(self) -> f32 {
        match self {
            Self::Highpass => FILTER_HP_FREQ,
            Self::Lowshelf => FILTER_LOWSHELF_FREQ,
            Self::Peaking => FILTER_PEAK_FREQ,
            Self::Highshelf => FILTER_HIGHSHELF_FREQ,
        }
    }
}

/// RBJ biquad, direct form I, stepped per sample at render time.
///
/// Coefficients are recomputed from the parameter snapshots at the head of
/// every render callback (never inside the sample loop), so parameter sweeps
/// slew at buffer granularity only.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BiquadCoeffs {
    pub(crate) b0: f32,
    pub(crate) b1: f32,
    pub(crate) b2: f32,
    pub(crate) a1: f32,
    pub(crate) a2: f32,
}

impl BiquadCoeffs {
    pub(crate) fn identity() -> Self {
        Self {
            b0: 1.0,
            ..Self::default()
        }
    }

    /// Unity check used to skip the multiply chain when a stage is flat.
    pub(crate) fn is_unity(&self) -> bool {
        self.b0 == 1.0 && self.b1 == 0.0 && self.b2 == 0.0 && self.a1 == 0.0 && self.a2 == 0.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct BiquadState {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl BiquadState {
    #[inline]
    fn step(&mut self, c: &BiquadCoeffs, x: f32) -> f32 {
        let y = c.b0 * x + c.b1 * self.x1 + c.b2 * self.x2 - c.a1 * self.y1 - c.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// RBJ audio-eq-cookbook coefficients.
///
/// Shelving filters use the "S = 1" form with `alpha = sin(w0) / 2 * sqrt(2)`
/// (the form WebAudio's BiquadFilterNode implements).
pub(crate) fn rbj_coeffs(
    kind: FilterKind,
    sample_rate: f32,
    freq_hz: f32,
    gain_db: f32,
    q: f32,
) -> BiquadCoeffs {
    let freq = freq_hz.clamp(10.0, sample_rate * 0.49);
    let q = q.clamp(0.05, 12.0);
    let a = 10f32.powf(gain_db / 40.0);
    let w0 = 2.0 * PI * freq / sample_rate;
    let (sin_w0, cos_w0) = w0.sin_cos();
    let alpha = sin_w0 / (2.0 * q);
    let sqrt_a = a.sqrt();
    let (b0, b1, b2, a0, a1, a2) = match kind {
        FilterKind::Highpass => {
            let b0 = (1.0 + cos_w0) * 0.5;
            let b1 = -(1.0 + cos_w0);
            let b2 = b0;
            let a0 = 1.0 + alpha;
            let a1 = -2.0 * cos_w0;
            let a2 = 1.0 - alpha;
            (b0, b1, b2, a0, a1, a2)
        }
        FilterKind::Lowshelf => {
            let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + 2.0 * sqrt_a * alpha);
            let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
            let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - 2.0 * sqrt_a * alpha);
            let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + 2.0 * sqrt_a * alpha;
            let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
            let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - 2.0 * sqrt_a * alpha;
            (b0, b1, b2, a0, a1, a2)
        }
        FilterKind::Peaking => {
            let b0 = 1.0 + alpha * a;
            let b1 = -2.0 * cos_w0;
            let b2 = 1.0 - alpha * a;
            let a0 = 1.0 + alpha / a;
            let a1 = -2.0 * cos_w0;
            let a2 = 1.0 - alpha / a;
            (b0, b1, b2, a0, a1, a2)
        }
        FilterKind::Highshelf => {
            let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + 2.0 * sqrt_a * alpha);
            let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
            let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - 2.0 * sqrt_a * alpha);
            let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + 2.0 * sqrt_a * alpha;
            let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
            let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - 2.0 * sqrt_a * alpha;
            (b0, b1, b2, a0, a1, a2)
        }
    };
    let inv = 1.0 / a0;
    BiquadCoeffs {
        b0: b0 * inv,
        b1: b1 * inv,
        b2: b2 * inv,
        a1: a1 * inv,
        a2: a2 * inv,
    }
}

/// Gain-ramp curve. `EqualPower` covers both directions of the original
/// `cuefieldVolumeCurveValue` (`equal-power-in` uses `sin`, `equal-power-out`
/// uses `cos`); the sign of the ramp picks the direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GainCurve {
    /// sin/cos equal-power crossfade curve.
    #[default]
    EqualPower,
    /// Linear ramp.
    Linear,
    /// `1 - (1 - t)^3`: the original `rampAudioOutputGain` fade-in curve.
    CubicOut,
    /// `t^3`: the complementary fade-out curve.
    CubicIn,
    /// Equal-power with the smoothstep-eased progress the original cuefield
    /// crossfade applies before `sin`/`cos` (`cuefieldRunEqualPowerCrossfade`).
    EqualPowerEased,
}

/// Shape of `cuefieldVolumeCurveValue(curve, progress)` applied to a ramp that
/// travels from `start` (progress 0) to `target` (progress 1).
pub(crate) fn ramp_shape(curve: GainCurve, start: f32, target: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match curve {
        GainCurve::Linear => start + (target - start) * t,
        GainCurve::EqualPower => {
            if target >= start {
                start + (target - start) * (t * PI * 0.5).sin()
            } else {
                target + (start - target) * (t * PI * 0.5).cos()
            }
        }
        // The original `rampAudioOutputGain` always eases as `1-(1-t)^3`; the
        // fade-out direction is the mirror of the same curve, which is what
        // `CubicIn` provides for ramps heading to zero.
        GainCurve::CubicOut => start + (target - start) * (1.0 - (1.0 - t).powi(3)),
        GainCurve::CubicIn => start + (target - start) * t.powi(3),
        GainCurve::EqualPowerEased => {
            // smoothstep then sin/cos, as the original cuefield fade does.
            let e = t * t * (3.0 - 2.0 * t);
            if target >= start {
                start + (target - start) * (e * PI * 0.5).sin()
            } else {
                target + (start - target) * (e * PI * 0.5).cos()
            }
        }
    }
}

/// Gain-curve codes stored in [`param::GAIN_CURVE`].
mod curve_code {
    /// Equal-power sin/cos ramp.
    pub(super) const EQUAL_POWER: f32 = 0.0;
    /// Linear ramp.
    pub(super) const LINEAR: f32 = 1.0;
    /// Legacy first-order slew (engine play/pause/volume only).
    pub(super) const SLEW: f32 = 2.0;
    /// Cubic ease-out (`1-(1-t)^3`).
    pub(super) const CUBIC_OUT: f32 = 3.0;
    /// Cubic ease-in (`t^3`).
    pub(super) const CUBIC_IN: f32 = 4.0;
    /// Smoothstep-eased equal power (cuefield crossfade).
    pub(super) const EQUAL_POWER_EASED: f32 = 5.0;
}

/// Incoming-deck entry progress from `albumGaplessEqualPowerEntryProgress`:
/// during the first 56 ms the equal-power angle eases (smoothstep) up to the
/// 0.90 floor, then continues to full gain over the rest of the ramp. Feed the
/// result to the equal-power ramp (take `sin(progress * PI/2)` directly) to
/// obtain the incoming deck gain.
pub fn entry_progress(elapsed_ms: f32, duration_ms: f32) -> f32 {
    let duration_ms = duration_ms.max(1.0);
    let elapsed_ms = elapsed_ms.clamp(0.0, duration_ms);
    let whole = elapsed_ms / duration_ms;
    if whole >= 1.0 {
        return 1.0;
    }
    let attack_ms = CROSSFADE_ATTACK_MS.min((duration_ms - 1.0).max(1.0));
    let floor_angle = CROSSFADE_ENTRY_FLOOR.asin() / (PI * 0.5);
    if elapsed_ms <= attack_ms {
        let attack_t = (elapsed_ms / attack_ms).clamp(0.0, 1.0);
        let attack_eased = attack_t * attack_t * (3.0 - 2.0 * attack_t);
        return floor_angle * attack_eased;
    }
    let release_t =
        ((elapsed_ms - attack_ms) / (duration_ms - attack_ms).max(1.0)).clamp(0.0, 1.0);
    let release_eased = release_t * release_t * (3.0 - 2.0 * release_t);
    floor_angle + (1.0 - floor_angle) * release_eased
}

/// Atomic parameter indices within [`AtomicParams`].
pub(crate) mod param {
    /// Deck gain envelope target.
    pub(crate) const GAIN_TARGET: usize = 0;
    /// Ramp length in frames.
    pub(crate) const GAIN_RAMP_FRAMES: usize = 1;
    /// Ramp curve: 0.0 = equal-power, 1.0 = linear.
    pub(crate) const GAIN_CURVE: usize = 2;
    /// Playback rate (resample factor).
    pub(crate) const RATE: usize = 3;
    /// Echo feedback, clamped to [`ECHO_MAX_FEEDBACK`].
    pub(crate) const ECHO_FEEDBACK: usize = 4;
    /// Echo wet mix, clamped to [`ECHO_MAX_WET`].
    pub(crate) const ECHO_WET: usize = 5;
    /// Gain-ramp generation counter (release/acquire).
    pub(crate) const GAIN_GEN: usize = 6;
    /// Filter-chain bypass flag: < 0.5 bypasses every biquad stage. Deck A
    /// starts bypassed so the legacy single-deck path stays sample-exact;
    /// deck B starts with the original prepared chain enabled.
    pub(crate) const FILTERS_ENABLED: usize = 7;
}

/// One stage's atomic parameters (freq / gain_db / q).
#[derive(Default)]
pub(crate) struct StageParams {
    pub(crate) freq: AtomicU32,
    pub(crate) gain_db: AtomicU32,
    pub(crate) q: AtomicU32,
}

/// One renderable deck: sample buffer plus every live parameter the callback
/// reads. The struct lives inside the shared `Arc<Mutex<Mixer>>`; the hot
/// parameters go through atomics so control threads never contend with the
/// callback beyond a store.
pub(crate) struct Deck {
    samples: Vec<f32>,
    sample_rate: u32,
    /// Fractional frame position for linear-interp rate playback.
    pos: f64,
    playing: bool,
    /// The playhead reached the end of the buffer. Set by the render
    /// callback, cleared on load/seek; the app's `audio.onended` equivalent
    /// polls this instead of comparing positions (which misses the end on a
    /// low frame rate).
    ended: bool,
    params: AtomicParams,
    /// Echo delay in seconds (control-side only; the callback snapshots it
    /// once per buffer).
    echo_delay_sec: f32,
    echo_delay_samples: usize,
    echo_ring: Vec<f32>,
    echo_ring_pos: usize,
    stage_params: [StageParams; 4],
    stage_coeffs: [BiquadCoeffs; 4],
    stage_state_l: [BiquadState; 4],
    stage_state_r: [BiquadState; 4],
    // Gain envelope state (callback thread only).
    env_start: f32,
    env_value: f32,
    env_frames_left: f32,
    env_gen: f32,
    /// Whether [`Self::reset_defaults`] arms the filter chain. Deck B does
    /// (the prepared graph always runs its biquads); the main deck keeps them
    /// bypassed until cuefield touches a filter.
    filters_default: bool,
    label: String,
}

impl Deck {
    pub(crate) fn new(sample_rate: u32, filters_default: bool) -> Self {
        let mut deck = Self {
            samples: Vec::new(),
            sample_rate,
            pos: 0.0,
            playing: false,
            ended: false,
            params: AtomicParams::default(),
            echo_delay_sec: ECHO_DEFAULT_DELAY_SEC,
            echo_delay_samples: 0,
            echo_ring: make_echo_ring(sample_rate),
            echo_ring_pos: 0,
            stage_params: [
                StageParams::default(),
                StageParams::default(),
                StageParams::default(),
                StageParams::default(),
            ],
            stage_coeffs: [BiquadCoeffs::identity(); 4],
            stage_state_l: [BiquadState::default(); 4],
            stage_state_r: [BiquadState::default(); 4],
            env_start: 0.0,
            env_value: 0.0,
            env_frames_left: 0.0,
            env_gen: 0.0,
            filters_default,
            label: String::new(),
        };
        deck.reset_defaults();
        deck
    }

    /// Publish the neutral parameter set: zero gain, unity rate, flat filters,
    /// silent echo. Matches the prepared-graph defaults in the original
    /// (`gainNode.gain.value = 0`, shelf gains 0, echo send/feedback/wet 0).
    pub(crate) fn reset_defaults(&mut self) {
        self.params.set(param::GAIN_TARGET, 0.0);
        self.params.set(param::GAIN_RAMP_FRAMES, 1.0);
        self.params.set(param::GAIN_CURVE, curve_code::EQUAL_POWER);
        self.params.set(param::RATE, 1.0);
        self.params.set(param::ECHO_FEEDBACK, 0.0);
        self.params.set(param::ECHO_WET, 0.0);
        self.params.set(
            param::FILTERS_ENABLED,
            if self.filters_default { 1.0 } else { 0.0 },
        );
        self.echo_delay_sec = ECHO_DEFAULT_DELAY_SEC;
        for (i, stage) in self.stage_params.iter().enumerate() {
            let kind = FilterKind::ALL[i];
            stage
                .freq
                .store(kind.default_freq().to_bits(), Ordering::Relaxed);
            stage.gain_db.store(0.0f32.to_bits(), Ordering::Relaxed);
            stage.q.store(kind.default_q().to_bits(), Ordering::Relaxed);
        }
        self.stage_coeffs = [BiquadCoeffs::identity(); 4];
        self.stage_state_l = [BiquadState::default(); 4];
        self.stage_state_r = [BiquadState::default(); 4];
        self.env_start = 0.0;
        self.env_value = 0.0;
        self.env_frames_left = 0.0;
    }

    /// Load decoded stereo samples (already resampled to the deck rate) and
    /// park the deck paused at zero gain, like a freshly prepared cuefield
    /// media element.
    pub(crate) fn load(&mut self, samples: Vec<f32>, label: String) {
        self.samples = samples;
        self.pos = 0.0;
        self.playing = false;
        self.ended = false;
        self.label = label;
        self.reset_defaults();
        self.echo_ring.fill(0.0);
        self.echo_ring_pos = 0;
    }

    /// Discard the buffer and return the deck to its prepared defaults.
    pub(crate) fn reset_idle(&mut self) {
        self.samples.clear();
        self.pos = 0.0;
        self.playing = false;
        self.ended = false;
        self.label.clear();
        self.reset_defaults();
        self.echo_ring.fill(0.0);
        self.echo_ring_pos = 0;
    }

    pub(crate) fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    pub(crate) fn duration_sec(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.frames() as f64 / self.sample_rate as f64
    }

    /// Playback position in buffer seconds (advances at `rate` speed, like
    /// `media.currentTime` on the media timeline).
    pub(crate) fn position_sec(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.pos / self.sample_rate as f64
    }

    pub(crate) fn seek_sec(&mut self, secs: f64) {
        let frame = (secs.max(0.0) * self.sample_rate as f64) as usize;
        let max_frame = self.frames().saturating_sub(1);
        self.pos = frame.min(max_frame) as f64;
        self.ended = false;
    }

    /// Whether the playhead has reached the end of the buffer (cleared by
    /// [`Self::seek_sec`] / [`Self::load`]).
    pub(crate) fn ended(&self) -> bool {
        self.ended
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.playing
    }

    pub(crate) fn has_samples(&self) -> bool {
        !self.samples.is_empty()
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn rate(&self) -> f32 {
        self.params.get(param::RATE)
    }

    pub(crate) fn set_rate(&mut self, rate: f32) {
        let rate = if rate.is_finite() {
            rate.clamp(RATE_MIN, RATE_MAX)
        } else {
            1.0
        };
        self.params.set(param::RATE, rate);
    }

    pub(crate) fn gain_target(&self) -> f32 {
        self.params.get(param::GAIN_TARGET)
    }

    pub(crate) fn set_gain(&mut self, gain: f32, ramp_ms: f32, curve: GainCurve) {
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ramp_ms = if ramp_ms.is_finite() { ramp_ms.max(0.0) } else { 0.0 };
        self.params.set(param::GAIN_TARGET, gain);
        self.params
            .set(param::GAIN_RAMP_FRAMES, (ramp_ms * self.sample_rate as f32 / 1000.0).max(1.0));
        self.params.set(
            param::GAIN_CURVE,
            match curve {
                GainCurve::EqualPower => curve_code::EQUAL_POWER,
                GainCurve::Linear => curve_code::LINEAR,
                GainCurve::CubicOut => curve_code::CUBIC_OUT,
                GainCurve::CubicIn => curve_code::CUBIC_IN,
                GainCurve::EqualPowerEased => curve_code::EQUAL_POWER_EASED,
            },
        );
        self.params.bump();
    }

    /// Legacy engine slew: approach `target` with the per-frame coefficient
    /// of the original `Player` (`0.00006`), exactly like the pre-deck engine.
    pub(crate) fn set_gain_slew(&mut self, target: f32) {
        let target = if target.is_finite() {
            target.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.params.set(param::GAIN_TARGET, target);
        self.params.set(param::GAIN_CURVE, curve_code::SLEW);
        self.params.set(param::GAIN_RAMP_FRAMES, 1.0);
        self.params.bump();
    }

    pub(crate) fn set_filter(&mut self, kind: FilterKind, freq: f32, gain_db: f32, q: f32) {
        let stage = &self.stage_params[kind.stage_index()];
        let q = if q.is_finite() && q > 0.0 { q } else { kind.default_q() };
        let freq = if freq.is_finite() { freq } else { kind.default_freq() };
        let gain_db = if gain_db.is_finite() { gain_db } else { 0.0 };
        stage.freq.store(freq.to_bits(), Ordering::Relaxed);
        stage
            .gain_db
            .store(gain_db.clamp(-24.0, 24.0).to_bits(), Ordering::Relaxed);
        stage.q.store(q.to_bits(), Ordering::Relaxed);
        self.params.set(param::FILTERS_ENABLED, 1.0);
    }

    pub(crate) fn set_echo(&mut self, feedback: f32, wet: f32) {
        let feedback = if feedback.is_finite() { feedback } else { 0.0 };
        let wet = if wet.is_finite() { wet } else { 0.0 };
        self.params
            .set(param::ECHO_FEEDBACK, feedback.clamp(0.0, ECHO_MAX_FEEDBACK));
        self.params.set(param::ECHO_WET, wet.clamp(0.0, ECHO_MAX_WET));
    }

    pub(crate) fn set_echo_delay_sec(&mut self, delay_sec: f32) {
        let delay = if delay_sec.is_finite() { delay_sec } else { ECHO_DEFAULT_DELAY_SEC };
        self.echo_delay_sec = delay.clamp(0.04, ECHO_MAX_DELAY_SEC);
    }

    /// Pause without touching the gain (legacy `pause` semantics; the engine
    /// pairs this with an explicit gain ramp).
    pub(crate) fn pause(&mut self) {
        self.playing = false;
    }

    /// Stop the deck: pause and ramp the gain to zero, mirroring
    /// `stopCuefieldPreparedAudio` (pause + dispose) with a short fade.
    pub(crate) fn stop(&mut self) {
        self.playing = false;
        self.set_gain(0.0, 120.0, GainCurve::EqualPower);
    }

    /// Start playback at `at_sec` (negative = keep the current position). The
    /// gain is untouched: cuefield ramps it separately, exactly like the
    /// original play action (`media.play()` with `gainNode.gain.value = 0`).
    pub(crate) fn play_at(&mut self, at_sec: f64) {
        if self.samples.is_empty() {
            return;
        }
        if at_sec >= 0.0 && at_sec.is_finite() {
            self.seek_sec(at_sec);
        }
        self.playing = true;
    }

    /// Legacy `play()`: restart from zero when parked at the end, then play.
    pub(crate) fn legacy_play(&mut self) {
        if self.samples.is_empty() {
            return;
        }
        if self.pos as usize >= self.frames() {
            self.pos = 0.0;
            self.ended = false;
        }
        self.playing = true;
    }

    /// Recompute the biquad coefficients from the atomic parameter snapshot.
    /// Called once per render callback, never per sample.
    fn refresh_filters(&mut self) {
        if self.params.get(param::FILTERS_ENABLED) < 0.5 {
            if !self.stage_coeffs.iter().all(BiquadCoeffs::is_unity) {
                self.stage_coeffs = [BiquadCoeffs::identity(); 4];
            }
            return;
        }
        let sr = self.sample_rate as f32;
        for i in 0..4 {
            let kind = FilterKind::ALL[i];
            let stage = &self.stage_params[i];
            let freq = f32::from_bits(stage.freq.load(Ordering::Relaxed));
            let gain_db = f32::from_bits(stage.gain_db.load(Ordering::Relaxed));
            let q = f32::from_bits(stage.q.load(Ordering::Relaxed));
            self.stage_coeffs[i] = if gain_db.abs() < 0.01
                && matches!(
                    kind,
                    FilterKind::Lowshelf | FilterKind::Peaking | FilterKind::Highshelf
                )
            {
                // Flat shelf/bell: skip the stage entirely (also the default
                // state of the original graph, whose gain nodes start at 0).
                BiquadCoeffs::identity()
            } else {
                rbj_coeffs(kind, sr, freq, gain_db, q)
            };
        }
    }

    fn update_echo_delay(&mut self) {
        let ring_frames = self.echo_ring.len() / 2;
        if ring_frames < 2 {
            self.echo_delay_samples = 0;
            return;
        }
        let delay_frames = ((self.echo_delay_sec * self.sample_rate as f32) as usize)
            .clamp(1, ring_frames - 1);
        self.echo_delay_samples = delay_frames * 2;
    }

    /// Render one interleaved stereo frame at the current position.
    ///
    /// Rate != 1 uses linear interpolation between frames: a deliberate
    /// simplification of the browser's resampling `playbackRate` (which runs a
    /// full SRC inside WebAudio). Audible difference is negligible within the
    /// allowed 0.94..1.06 cuefield range.
    fn sample_frame(&mut self, active: bool) -> (f32, f32) {
        let frames = self.frames();
        if frames == 0 || !active {
            return (0.0, 0.0);
        }
        let i0 = self.pos as usize;
        if i0 >= frames {
            // Parked at the end: silence, position frozen. Flag the end so the
            // app's `onended` equivalent fires even if the UI polls late.
            self.ended = true;
            return (0.0, 0.0);
        }
        let i1 = (i0 + 1).min(frames - 1);
        let frac = (self.pos - i0 as f64) as f32;
        let l0 = self.samples[i0 * 2];
        let r0 = self.samples[i0 * 2 + 1];
        let l = l0 + (self.samples[i1 * 2] - l0) * frac;
        let r = r0 + (self.samples[i1 * 2 + 1] - r0) * frac;
        self.pos += self.params.get(param::RATE) as f64;
        if self.pos >= frames as f64 {
            self.pos = frames as f64;
            self.ended = true;
        }
        (l, r)
    }

    /// Run the deck chain: 20 Hz highpass -> 180 Hz lowshelf -> 1200 Hz
    /// peaking -> 5200 Hz highshelf. Deck A runs the same code with the
    /// neutral default parameters, which short-circuits every stage to unity.
    #[inline]
    fn process_chain(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mut fl = l;
        let mut fr = r;
        for i in 0..4 {
            if self.stage_coeffs[i].is_unity() {
                continue;
            }
            fl = self.stage_state_l[i].step(&self.stage_coeffs[i], fl);
            fr = self.stage_state_r[i].step(&self.stage_coeffs[i], fr);
        }
        (fl, fr)
    }

    /// Feedback echo tapped off the filtered signal, matching the original
    /// topology (`echoSendNode` gain 1 -> delay -> feedback loop, `echoWetNode`
    /// to destination): full dry signal into the delay line, wet*echo out.
    #[inline]
    fn echo_tap(&mut self, l: f32, r: f32) -> (f32, f32) {
        let len = self.echo_ring.len();
        if len < 4 || self.echo_delay_samples == 0 || self.echo_delay_samples >= len {
            return (0.0, 0.0);
        }
        let feedback = self.params.get(param::ECHO_FEEDBACK);
        let wet = self.params.get(param::ECHO_WET);
        let enabled = if feedback > 0.0 || wet > 0.0 { 1.0 } else { 0.0 };
        let read_pos = (self.echo_ring_pos + len - self.echo_delay_samples) % len;
        let el = self.echo_ring[read_pos];
        let er = self.echo_ring[read_pos + 1];
        self.echo_ring[self.echo_ring_pos] = l * enabled + el * feedback;
        self.echo_ring[self.echo_ring_pos + 1] = r * enabled + er * feedback;
        self.echo_ring_pos = (self.echo_ring_pos + 2) % len;
        (el * wet, er * wet)
    }

    /// Advance the gain envelope by one frame and return the current gain.
    ///
    /// Modes:
    /// * legacy slew (`curve_code::SLEW`): exact pre-deck first-order approach,
    ///   used by the engine's play/pause/volume paths;
    /// * ramp (`EqualPower`/`Linear`): a control-side `set_gain` bumps the
    ///   generation counter; the next frame re-anchors the ramp at the current
    ///   value (so repeated writes converge instead of restarting) and runs it
    ///   for the requested number of frames.
    #[inline]
    fn envelope_step(&mut self) -> f32 {
        let mode = self.params.get(param::GAIN_CURVE);
        let target = self.params.get(param::GAIN_TARGET);
        if mode >= curve_code::SLEW - 0.5 {
            self.env_value += (target - self.env_value) * LEGACY_SLEW_COEFF;
            if (target - self.env_value).abs() < 1.0e-7 {
                self.env_value = target;
            }
            self.env_start = self.env_value;
            self.env_frames_left = 0.0;
            return self.env_value;
        }
        let generation = self.params.generation();
        if generation != self.env_gen {
            self.env_gen = generation;
            self.env_start = self.env_value;
            let frames = self.params.get(param::GAIN_RAMP_FRAMES);
            if frames <= 1.0 {
                self.env_frames_left = 0.0;
                self.env_value = target;
                self.env_start = target;
                return target;
            }
            self.env_frames_left = frames;
        }
        if self.env_frames_left <= 0.0 {
            return self.env_value;
        }
        let total = self.params.get(param::GAIN_RAMP_FRAMES).max(1.0);
        let curve = if mode >= curve_code::EQUAL_POWER_EASED - 0.5 {
            GainCurve::EqualPowerEased
        } else if mode >= curve_code::CUBIC_IN - 0.5 {
            GainCurve::CubicIn
        } else if mode >= curve_code::CUBIC_OUT - 0.5 {
            GainCurve::CubicOut
        } else if mode >= curve_code::LINEAR - 0.5 {
            GainCurve::Linear
        } else {
            GainCurve::EqualPower
        };
        let progress = ((total - self.env_frames_left + 1.0) / total).clamp(0.0, 1.0);
        let value = ramp_shape(curve, self.env_start, target, progress);
        self.env_frames_left -= 1.0;
        if self.env_frames_left <= 0.0 {
            self.env_value = target;
            self.env_start = target;
            target
        } else {
            self.env_value = value;
            value
        }
    }

    /// Render `frames` stereo frames, adding into `out` (interleaved) and the
    /// mono `mix` history used by the level analyser.
    pub(crate) fn render(&mut self, frames: usize, out: &mut [(f32, f32)], mix: &mut [f32]) {
        self.refresh_filters();
        self.update_echo_delay();
        for f in 0..frames {
            let gain = self.envelope_step();
            let active = self.playing || gain > GAIN_EPSILON;
            let (l, r) = if active {
                let (l, r) = self.sample_frame(true);
                self.process_chain(l, r)
            } else {
                (0.0, 0.0)
            };
            let (el, er) = self.echo_tap(l, r);
            let ol = l * gain + el;
            let or = r * gain + er;
            out[f].0 += ol;
            out[f].1 += or;
            mix[f] += (ol + or) * 0.5;
        }
    }
}

/// Allocate the echo ring for a deck (`createDelay(2)`).
pub(crate) fn make_echo_ring(sample_rate: u32) -> Vec<f32> {
    let frames = (sample_rate as f32 * ECHO_MAX_DELAY_SEC) as usize;
    vec![0.0; frames.max(2) * 2]
}

/// The two decks plus the shared level history, locked by the render callback.
pub(crate) struct Mixer {
    pub(crate) deck_a: Deck,
    pub(crate) deck_b: Deck,
    pub(crate) history: std::collections::VecDeque<f32>,
    pub(crate) sample_rate: u32,
    pub(crate) master_volume: f32,
    pub(crate) last_volume_written: f32,
    pub(crate) pair_scratch: Vec<(f32, f32)>,
    pub(crate) mix_scratch: Vec<f32>,
}

impl Mixer {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            deck_a: Deck::new(sample_rate, false),
            deck_b: Deck::new(sample_rate, true),
            history: std::collections::VecDeque::with_capacity(crate::HISTORY),
            sample_rate,
            master_volume: DEFAULT_VOLUME,
            last_volume_written: DEFAULT_VOLUME,
            pair_scratch: Vec::new(),
            mix_scratch: Vec::new(),
        }
    }

    pub(crate) fn deck(&self, id: DeckId) -> &Deck {
        match id {
            DeckId::A => &self.deck_a,
            DeckId::B => &self.deck_b,
        }
    }

    pub(crate) fn deck_mut(&mut self, id: DeckId) -> &mut Deck {
        match id {
            DeckId::A => &mut self.deck_a,
            DeckId::B => &mut self.deck_b,
        }
    }

    pub(crate) fn push_history(&mut self, v: f32) {
        if self.history.len() == crate::HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(v);
    }
}

/// Handle for the cuefield deck controls, with the method names of the
/// original timeline actions. Cheap to clone; shares the render state.
#[derive(Clone)]
pub struct DeckControl {
    pub(crate) mixer: std::sync::Arc<parking_lot::Mutex<Mixer>>,
    pub(crate) device_rate: u32,
}

impl DeckControl {
    /// Start the deck at `at_sec` (negative keeps the position). Gain is not
    /// touched — cuefield ramps it with [`Self::set_gain`], exactly like the
    /// original play action against a zero-gain prepared graph.
    pub fn play(&self, deck: DeckId, at_sec: f64) {
        self.mixer.lock().deck_mut(deck).play_at(at_sec);
    }

    /// Stop the deck (pause + short gain fade), mirroring
    /// `stopCuefieldPreparedAudio`.
    pub fn stop(&self, deck: DeckId) {
        self.mixer.lock().deck_mut(deck).stop();
    }

    /// Ramp the deck gain to `gain` over `ramp_ms` with `curve`.
    pub fn set_gain(&self, deck: DeckId, gain: f32, ramp_ms: f32, curve: GainCurve) {
        self.mixer
            .lock()
            .deck_mut(deck)
            .set_gain(gain, ramp_ms, curve);
    }

    /// Set the playback rate (clamped to 0.94..1.06 like the original).
    pub fn set_rate(&self, deck: DeckId, rate: f32) {
        self.mixer.lock().deck_mut(deck).set_rate(rate);
    }

    /// Set one filter stage. `gain_db` is ignored for the highpass (as in
    /// WebAudio); `q <= 0` restores the stage default.
    pub fn set_filter(&self, deck: DeckId, kind: FilterKind, freq: f32, gain_db: f32, q: f32) {
        self.mixer
            .lock()
            .deck_mut(deck)
            .set_filter(kind, freq, gain_db, q);
    }

    /// Set the echo feedback (0..0.72) and wet (0..0.5), clamped like
    /// `cuefieldApplyGraphEcho`. Zero feedback and wet disables the send.
    pub fn set_echo(&self, deck: DeckId, feedback: f32, wet: f32) {
        self.mixer.lock().deck_mut(deck).set_echo(feedback, wet);
    }

    /// Echo delay time in seconds (0.04..2.0). The original derives it from
    /// `60 / bpm * delayBeats` inside the executor.
    pub fn set_echo_delay(&self, deck: DeckId, delay_sec: f32) {
        self.mixer
            .lock()
            .deck_mut(deck)
            .set_echo_delay_sec(delay_sec);
    }

    /// Promote deck B to the main deck (the original's `playQueueAt` adoption
    /// of the prepared media element). Returns false when B has no audio.
    pub fn handoff(&self) -> bool {
        let mut guard = self.mixer.lock();
        let m = &mut *guard;
        if !m.deck_b.has_samples() {
            return false;
        }
        // Original `cuefieldRun...` cleanup before adoption: the outgoing
        // graph is zeroed, filters re-open, echo stops and the rate returns to
        // 1 so the promoted deck plays plain. The incoming deck's own filters
        // and echo are cleared too (they were only there for the transition).
        m.deck_a.set_gain(0.0, 0.0, GainCurve::Linear);
        m.deck_a.set_echo(0.0, 0.0);
        m.deck_a.set_rate(1.0);
        m.deck_b.reset_defaults();
        m.deck_b.set_rate(1.0);
        std::mem::swap(&mut m.deck_a, &mut m.deck_b);
        // The promoted deck becomes the main deck: normal volume control takes
        // over immediately, matching the post-adoption `applyVolumeToAudio`.
        // Future loads into either slot use that slot's role defaults.
        m.deck_a.filters_default = false;
        m.deck_b.filters_default = true;
        let master = m.master_volume;
        m.deck_a.set_gain(master, 0.0, GainCurve::Linear);
        m.deck_b.reset_idle();
        true
    }

    pub fn position(&self, deck: DeckId) -> f64 {
        self.mixer.lock().deck(deck).position_sec()
    }

    pub fn duration(&self, deck: DeckId) -> f64 {
        self.mixer.lock().deck(deck).duration_sec()
    }

    pub fn is_playing(&self, deck: DeckId) -> bool {
        self.mixer.lock().deck(deck).is_playing()
    }

    /// Whether a deck's playhead reached the buffer end (the original's
    /// `audio.onended`), reliable at any frame rate.
    pub fn ended(&self, deck: DeckId) -> bool {
        self.mixer.lock().deck(deck).ended()
    }

    pub fn gain(&self, deck: DeckId) -> f32 {
        self.mixer.lock().deck(deck).gain_target()
    }

    pub fn rate(&self, deck: DeckId) -> f32 {
        self.mixer.lock().deck(deck).rate()
    }

    pub fn label(&self, deck: DeckId) -> String {
        self.mixer.lock().deck(deck).label().to_string()
    }

    /// Decode `bytes` and load them into `deck` paused at zero gain. Returns
    /// the duration in seconds.
    pub fn load_into(&self, deck: DeckId, bytes: Vec<u8>, label: &str) -> anyhow::Result<f64> {
        let (samples, duration) = crate::decode_resampled(bytes, self.device_rate)?;
        self.mixer
            .lock()
            .deck_mut(deck)
            .load(samples, label.to_string());
        Ok(duration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;
    const SRF: f32 = 48_000.0;

    fn assert_close(actual: f32, expected: f32, tol: f32) {
        assert!(
            (actual - expected).abs() <= tol,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn rbj_highpass_matches_cookbook() {
        let c = rbj_coeffs(FilterKind::Highpass, SRF, 20.0, 0.0, std::f32::consts::FRAC_1_SQRT_2);
        let w0 = 2.0 * PI * 20.0 / SRF;
        let cos = w0.cos();
        let alpha = w0.sin() / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        assert_close(c.b0, (1.0 + cos) * 0.5 / a0, 1e-6);
        assert_close(c.b1, -(1.0 + cos) / a0, 1e-6);
        assert_close(c.b2, c.b0, 1e-9);
        assert_close(c.a1, -2.0 * cos / a0, 1e-6);
        assert_close(c.a2, (1.0 - alpha) / a0, 1e-6);
    }

    #[test]
    fn rbj_shelf_zero_gain_is_unity() {
        for kind in [FilterKind::Lowshelf, FilterKind::Highshelf, FilterKind::Peaking] {
            let c = rbj_coeffs(kind, SRF, 1000.0, 0.0, 0.72);
            // Zero dB means a unity transfer function: identical numerator
            // and denominator after a0 normalisation (not identity-form
            // coefficients, which only the peaking bell produces at 0 dB).
            assert_close(c.b0, 1.0, 1e-6);
            assert_close(c.b1, c.a1, 1e-6);
            assert_close(c.b2, c.a2, 1e-6);
        }
    }

    #[test]
    fn rbj_peaking_boosts_at_centre() {
        let coeffs = rbj_coeffs(FilterKind::Peaking, SRF, 1200.0, 12.0, 0.72);
        let mut state = BiquadState::default();
        // Feed a 1200 Hz sine; after settling, amplitude approaches 10^(12/20).
        let mut peak = 0.0f32;
        let gain = 10f32.powf(12.0 / 20.0);
        for i in 0..48_000 {
            let x = (2.0 * PI * 1200.0 * i as f32 / SRF).sin();
            let y = state.step(&coeffs, x);
            if i > 40_000 {
                peak = peak.max(y.abs());
            }
        }
        assert!(
            (peak - gain).abs() < gain * 0.06,
            "peaking gain {peak} not near {gain}"
        );
    }

    #[test]
    fn equal_power_endpoints_and_midpoint() {
        assert_close(ramp_shape(GainCurve::EqualPower, 0.0, 1.0, 0.0), 0.0, 1e-6);
        assert_close(ramp_shape(GainCurve::EqualPower, 0.0, 1.0, 1.0), 1.0, 1e-6);
        assert_close(ramp_shape(GainCurve::EqualPower, 1.0, 0.0, 0.0), 1.0, 1e-6);
        assert_close(ramp_shape(GainCurve::EqualPower, 1.0, 0.0, 1.0), 0.0, 1e-6);
        // Midpoint of an equal-power crossfade: both decks at sin(pi/4).
        let mid = ramp_shape(GainCurve::EqualPower, 0.0, 1.0, 0.5);
        let out_mid = ramp_shape(GainCurve::EqualPower, 1.0, 0.0, 0.5);
        assert_close(mid, (PI / 4.0).sin(), 1e-6);
        assert_close(out_mid, (PI / 4.0).cos(), 1e-6);
        // Power (sum of squares) stays constant at the midpoint.
        assert_close(mid * mid + out_mid * out_mid, 1.0, 1e-6);
    }

    #[test]
    fn linear_ramp_is_straight() {
        assert_close(ramp_shape(GainCurve::Linear, 0.2, 0.9, 0.0), 0.2, 1e-6);
        assert_close(ramp_shape(GainCurve::Linear, 0.2, 0.9, 0.5), 0.55, 1e-6);
        assert_close(ramp_shape(GainCurve::Linear, 0.2, 0.9, 1.0), 0.9, 1e-6);
    }

    #[test]
    fn entry_progress_hits_floor_at_attack_end() {
        let dur = 720.0;
        assert_close(entry_progress(0.0, dur), 0.0, 1e-6);
        let at_attack_end = entry_progress(56.0, dur);
        let floor_angle = CROSSFADE_ENTRY_FLOOR.asin() / (PI * 0.5);
        assert_close(at_attack_end, floor_angle, 1e-6);
        // sin of that angle is the 0.90 floor gain.
        assert_close((at_attack_end * PI * 0.5).sin(), 0.90, 1e-6);
        assert_close(entry_progress(dur, dur), 1.0, 1e-6);
        // Monotonic across the whole ramp.
        let mut prev = 0.0f32;
        for ms in 1..=720 {
            let p = entry_progress(ms as f32, dur);
            assert!(p >= prev, "entry progress must be monotonic");
            prev = p;
        }
    }

    #[test]
    fn envelope_ramps_over_requested_frames() {
        let mut deck = Deck::new(SR, false);
        deck.playing = true;
        deck.set_gain(1.0, 10.0, GainCurve::Linear);
        let mut out = vec![(0.0f32, 0.0f32); 480];
        let mut history = vec![0.0f32; 480];
        deck.render(480, &mut out, &mut history);
        // 10 ms at 48 kHz is exactly 480 frames; the envelope must have
        // converged to the target by the end of the buffer.
        assert_close(deck.env_value, 1.0, 1e-4);
    }

    #[test]
    fn envelope_equal_power_mid_is_sin_quarter_pi() {
        let mut deck = Deck::new(SR, false);
        deck.playing = true;
        deck.set_gain(1.0, 100.0, GainCurve::EqualPower);
        // Step exactly half the ramp (2400 of 4800 frames).
        let mut value = 0.0;
        for _ in 0..2400 {
            value = deck.envelope_step();
        }
        assert_close(value, (PI / 4.0).sin(), 1e-3);
    }

    #[test]
    fn envelope_retriggers_from_current_value() {
        let mut deck = Deck::new(SR, false);
        deck.playing = true;
        deck.set_gain(1.0, 0.0, GainCurve::Linear);
        assert_close(deck.envelope_step(), 1.0, 1e-6);
        // A new target mid-flight must ramp from the current value, not 0.
        deck.set_gain(0.0, 100.0, GainCurve::Linear);
        let mut value = 0.0;
        for _ in 0..2400 {
            value = deck.envelope_step();
        }
        assert_close(value, 0.5, 1e-3);
    }

    #[test]
    fn stop_ramps_gain_down() {
        let mut deck = Deck::new(SR, false);
        deck.playing = true;
        deck.set_gain(1.0, 0.0, GainCurve::Linear);
        let mut out = vec![(0.0f32, 0.0f32); 16];
        let mut history = vec![0.0f32; 16];
        deck.render(16, &mut out, &mut history);
        deck.stop();
        assert_close(deck.gain_target(), 0.0, 1e-6);
        assert!(!deck.is_playing());
    }

    #[test]
    fn rate_is_clamped_to_cuefield_window() {
        let mut deck = Deck::new(SR, false);
        deck.set_rate(2.0);
        assert_close(deck.rate(), RATE_MAX, 1e-6);
        deck.set_rate(0.5);
        assert_close(deck.rate(), RATE_MIN, 1e-6);
        deck.set_rate(1.0);
        assert_close(deck.rate(), 1.0, 1e-6);
    }

    #[test]
    fn echo_produces_delayed_signal() {
        let mut deck = Deck::new(SR, false);
        deck.playing = true;
        deck.set_gain(1.0, 0.0, GainCurve::Linear);
        deck.set_echo(0.5, 0.4);
        deck.set_echo_delay_sec(0.1);
        // One stereo impulse followed by silence, 100 ms total.
        deck.samples = {
            let mut v = vec![0.0f32; 9600 * 2];
            v[0] = 1.0;
            v[1] = 1.0;
            v
        };
        let mut out = vec![(0.0f32, 0.0f32); 9600];
        let mut history = vec![0.0f32; 9600];
        deck.render(9600, &mut out, &mut history);
        // The impulse passes dry at frame 0 and the echo tap returns it one
        // delay later scaled by the wet mix.
        assert!(out[0].0 > 0.99, "dry impulse expected, got {}", out[0].0);
        let echo = out[4800].0;
        assert!(
            (echo - 0.4).abs() < 0.02,
            "echo frame expected ~0.4, got {echo}"
        );
    }

    #[test]
    fn mix_sums_two_decks() {
        let mut mixer = Mixer::new(SR);
        mixer.deck_a.load(vec![0.5f32; 9600 * 2], "a".into());
        mixer.deck_b.load(vec![0.25f32; 9600 * 2], "b".into());
        mixer.deck_a.play_at(0.0);
        mixer.deck_b.play_at(0.0);
        mixer.deck_a.set_gain(1.0, 0.0, GainCurve::Linear);
        mixer.deck_b.set_gain(1.0, 0.0, GainCurve::Linear);
        let mut out = vec![(0.0f32, 0.0f32); 9600];
        let mut mix = vec![0.0f32; 9600];
        mixer.deck_a.render(9600, &mut out, &mut mix);
        mixer.deck_b.render(9600, &mut out, &mut mix);
        // The legacy slew coefficient smooths the very first frame slightly;
        // the mix must still be the sum of both deck gains.
        assert_close(out[0].0, 0.75, 1e-3);
        assert_close(mix[0], 0.75, 1e-3);
    }
}