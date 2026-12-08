//! Real-time audio playback for RustRadio.
//!
//! Symphonia decodes audio into stereo f32, the engine resamples it to the
//! device rate and a cpal callback renders it. A rustfft analyser derives the
//! bass/mid/treble envelope used by the camera and particle stage.
//!
//! On top of the legacy single-track engine this crate provides the dual-deck
//! cuefield primitives ([`deck`]: deck A + deck B with the prepared-graph
//! filter/echo chain found in `public/js/modules/05-playback/`) and the
//! offline beat analysis used to fill cuefield camera beats ([`beat`], port of
//! `public/js/modules/03-beat/`).

pub mod beat;
pub mod beat_tracker;
pub mod beatmap;
pub mod biquad;
pub mod dj_map;
pub mod deck;

pub use beat::{AnalyzedBeat, BeatAnalysis, analyze_beats};
pub use deck::{DeckControl, DeckId, FilterKind, GainCurve};

use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use parking_lot::Mutex;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// `AUDIO_FADE_IN_MS` / `AUDIO_FADE_OUT_MS` (02-preferences-ui-modes.js:15):
/// the playback fade envelope, cubic ease-out / ease-in.
pub const AUDIO_FADE_IN_MS: f32 = 460.0;
pub const AUDIO_FADE_OUT_MS: f32 = 420.0;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::deck::Mixer;

/// Frames kept in the analyser history (~170 ms at 48 kHz).
pub(crate) const HISTORY: usize = 8192;
const FFT_SIZE: usize = 2048;

/// Decode audio bytes to interleaved stereo f32 without touching an output
/// device. Used by smoke tests and gapless preloading.
pub fn decode_bytes(bytes: Vec<u8>) -> Result<(Vec<f32>, u32)> {
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let decoded = decode_media_source(mss, Hint::new()).context("decode bytes")?;
    Ok((decoded.samples, decoded.sample_rate))
}

/// Decode audio bytes and resample them to `device_rate`, returning the
/// interleaved stereo samples and the duration in seconds.
pub(crate) fn decode_resampled(bytes: Vec<u8>, device_rate: u32) -> Result<(Vec<f32>, f64)> {
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let decoded = decode_media_source(mss, Hint::new()).context("decode audio bytes")?;
    let samples = resample_stereo(&decoded.samples, decoded.sample_rate, device_rate);
    let frames = samples.len() / 2;
    let duration = frames as f64 / device_rate as f64;
    Ok((samples, duration))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Bands {
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub energy: f32,
    pub beat: f32,
}

/// Port of `beatBandRms(data, sampleRate, fftSize, hz0, hz1)`: RMS over the
/// FFT bins covering `[hz0, hz1]`, normalised to 0..1.
pub(crate) fn band_rms(
    buf: &[Complex<f32>],
    bin_hz: f32,
    hz0: f32,
    hz1: f32,
    fft_size: usize,
) -> f32 {
    if buf.len() < 4 || !(bin_hz > 0.0) {
        return 0.0;
    }
    let a = ((hz0 / bin_hz) as usize).max(1);
    let b = ((hz1 / bin_hz).ceil() as usize).min(buf.len() / 2 - 1);
    if a > b {
        return 0.0;
    }
    let sum: f32 = buf[a..=b]
        .iter()
        .map(|c| c.norm() / fft_size as f32)
        .map(|v| v * v)
        .sum();
    sum.sqrt()
}

pub struct AudioEngine {
    mixer: Arc<Mutex<Mixer>>,
    _stream: cpal::Stream,
    device_rate: u32,
    plan: Arc<dyn Fft<f32>>,
    /// Normalised-band envelopes (original `smoothBass`/`smoothMid`/
    /// `smoothTreb`/`smoothEnergy`, asymmetric attack/release).
    smooth_bass: f32,
    smooth_mid: f32,
    smooth_treb: f32,
    smooth_energy: f32,
    /// Decaying per-band peaks (original `bassPeak`/`midPeak`/`treblePeak`/
    /// `energyPeak`).
    bass_peak: f32,
    mid_peak: f32,
    treb_peak: f32,
    energy_peak: f32,
    /// Previous energy value for the energy onset term.
    prev_energy: f32,
    /// Beat pulse (original `beatPulse`, decayed in `levels`).
    beat_pulse: f32,
}

impl AudioEngine {
    pub fn new() -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| anyhow!("no default audio output device"))?;
        let supported = device
            .default_output_config()
            .context("default output config")?;
        let config: cpal::StreamConfig = supported.config();
        let device_rate = config.sample_rate;
        let mixer = Arc::new(Mutex::new(Mixer::new(device_rate)));
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => build_stream::<f32>(&device, config, mixer.clone())?,
            cpal::SampleFormat::I16 => build_stream::<i16>(&device, config, mixer.clone())?,
            cpal::SampleFormat::U16 => build_stream::<u16>(&device, config, mixer.clone())?,
            other => bail!("unsupported output sample format: {other:?}"),
        };
        stream.play().context("start output stream")?;

        let plan = FftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        Ok(Self {
            mixer,
            _stream: stream,
            device_rate,
            plan,
            smooth_bass: 0.0,
            smooth_mid: 0.0,
            smooth_treb: 0.0,
            smooth_energy: 0.0,
            bass_peak: 0.030,
            mid_peak: 0.026,
            treb_peak: 0.018,
            energy_peak: 0.030,
            prev_energy: 0.0,
            beat_pulse: 0.0,
        })
    }

    pub fn load_file(&mut self, path: &Path) -> Result<f64> {
        let decoded = decode_file(path).context("decode audio file")?;
        Ok(self.adopt(decoded))
    }

    /// Decodes already-downloaded audio bytes (e.g. a NetEase stream).
    pub fn load_bytes(&mut self, bytes: Vec<u8>) -> Result<f64> {
        let (samples, duration) = decode_resampled(bytes, self.device_rate)?;
        self.install_main(samples);
        Ok(duration)
    }

    fn adopt(&self, decoded: Decoded) -> f64 {
        let samples = resample_stereo(&decoded.samples, decoded.sample_rate, self.device_rate);
        let frames = samples.len() / 2;
        let duration = frames as f64 / self.device_rate as f64;
        self.install_main(samples);
        duration
    }

    /// Adopt decoded samples as the main track: deck A plays from zero with
    /// the legacy soft fade-in, and any prepared cuefield deck is discarded
    /// (`stopCuefieldPreparedAudio` on a track switch).
    fn install_main(&self, samples: Vec<f32>) {
        let mut m = self.mixer.lock();
        m.deck_a.load(samples, String::new());
        m.deck_a.legacy_play();
        let master = m.master_volume;
        // Original `startPlaybackFadeIn`: cubic ease-out over AUDIO_FADE_IN_MS
        // (460 ms) from silence to the master volume.
        m.deck_a.set_gain(master, AUDIO_FADE_IN_MS, GainCurve::CubicOut);
        m.deck_b.reset_idle();
        m.history.clear();
    }

    pub fn toggle(&self) {
        let mut m = self.mixer.lock();
        if !m.deck_a.has_samples() {
            return;
        }
        let playing = m.deck_a.is_playing();
        let master = m.master_volume;
        if playing {
            // Original `fadeOutAndPauseAudio`: cubic fade over 420 ms, pause
            // after the ramp (the deck pauses immediately, the gain ramp still
            // runs so there is no click).
            m.deck_a.pause();
            m.deck_a.set_gain(0.0, AUDIO_FADE_OUT_MS, GainCurve::CubicIn);
        } else {
            m.deck_a.legacy_play();
            m.deck_a.set_gain(master, AUDIO_FADE_IN_MS, GainCurve::CubicOut);
        }
    }

    pub fn play(&self) {
        let mut m = self.mixer.lock();
        if m.deck_a.has_samples() {
            m.deck_a.legacy_play();
            let master = m.master_volume;
            m.deck_a.set_gain(master, AUDIO_FADE_IN_MS, GainCurve::CubicOut);
        }
    }

    pub fn pause(&self) {
        let mut m = self.mixer.lock();
        m.deck_a.pause();
        m.deck_a.set_gain(0.0, AUDIO_FADE_OUT_MS, GainCurve::CubicIn);
    }

    /// Instant silence for scrubbing (`setAudioOutputGainImmediate(0)`).
    pub fn silence(&self) {
        let mut m = self.mixer.lock();
        m.deck_a.set_gain(0.0, 0.0, GainCurve::Linear);
    }

    /// Restores the master gain instantly (`restorePlaybackGain`), used after
    /// a seek lands so playback resumes at full volume without a re-fade.
    pub fn restore_gain(&self) {
        let mut m = self.mixer.lock();
        let master = m.master_volume;
        m.deck_a.set_gain(master, 0.0, GainCurve::Linear);
    }

    pub fn is_playing(&self) -> bool {
        self.mixer.lock().deck_a.is_playing()
    }

    /// Whether the main deck reached the end of its buffer (the original's
    /// `audio.onended`); polled instead of comparing positions.
    pub fn ended(&self) -> bool {
        self.mixer.lock().deck_a.ended()
    }

    pub fn has_track(&self) -> bool {
        self.mixer.lock().deck_a.has_samples()
    }

    pub fn position(&self) -> f64 {
        self.mixer.lock().deck_a.position_sec()
    }

    pub fn duration(&self) -> f64 {
        self.mixer.lock().deck_a.duration_sec()
    }

    pub fn seek(&self, secs: f64) {
        let mut m = self.mixer.lock();
        m.deck_a.seek_sec(secs);
        m.history.clear();
    }

    pub fn set_volume(&self, volume: f32) {
        // Original `writeAudioOutputGain` applies `sqrt(value)` to *both* the
        // element volume and the graph gain node, so the audible product is
        // the plain value again — the deck's linear gain target matches.
        let volume = volume.clamp(0.0, 1.0);
        let mut m = self.mixer.lock();
        if (volume - m.last_volume_written).abs() < 1e-6 {
            // The UI thread pushes the same volume every frame; avoid
            // retriggering the gain ramp (and stomping a cuefield crossfade
            // that owns deck A) when nothing changed.
            m.master_volume = volume;
            return;
        }
        m.master_volume = volume;
        m.last_volume_written = volume;
        let target = if m.deck_a.is_playing() { volume } else { 0.0 };
        m.deck_a.set_gain_slew(target);
    }

    pub fn volume(&self) -> f32 {
        self.mixer.lock().master_volume
    }

    pub fn set_position_fraction(&self, frac: f32) {
        let duration = self.duration();
        self.seek(duration * frac.clamp(0.0, 1.0) as f64);
    }

    /// Handle for the cuefield dual-deck controls (see [`DeckControl`]).
    pub fn decks(&self) -> DeckControl {
        DeckControl {
            mixer: self.mixer.clone(),
            device_rate: self.device_rate,
        }
    }

    /// Start a deck at `at_sec` (negative keeps the position); the gain is
    /// left untouched so cuefield can ramp it separately.
    pub fn play_deck(&self, deck: DeckId, at_sec: f64) {
        self.mixer.lock().deck_mut(deck).play_at(at_sec);
    }

    /// Stop a deck (pause + short gain fade).
    pub fn stop_deck(&self, deck: DeckId) {
        self.mixer.lock().deck_mut(deck).stop();
    }

    /// Ramp a deck gain to `gain` over `ramp_ms`.
    pub fn set_gain(&self, deck: DeckId, gain: f32, ramp_ms: f32, curve: GainCurve) {
        self.mixer
            .lock()
            .deck_mut(deck)
            .set_gain(gain, ramp_ms, curve);
    }

    /// Set a deck's playback rate (clamped to 0.94..1.06 like the original).
    pub fn set_rate(&self, deck: DeckId, rate: f32) {
        self.mixer.lock().deck_mut(deck).set_rate(rate);
    }

    /// Set one filter stage of a deck's chain.
    pub fn set_filter(&self, deck: DeckId, kind: FilterKind, freq: f32, gain_db: f32, q: f32) {
        self.mixer
            .lock()
            .deck_mut(deck)
            .set_filter(kind, freq, gain_db, q);
    }

    /// Set a deck's echo feedback (0..0.72) and wet (0..0.5).
    pub fn set_echo(&self, deck: DeckId, feedback: f32, wet: f32) {
        self.mixer.lock().deck_mut(deck).set_echo(feedback, wet);
    }

    /// Set a deck's echo delay time in seconds (0.04..2.0).
    pub fn set_echo_delay(&self, deck: DeckId, delay_sec: f32) {
        self.mixer
            .lock()
            .deck_mut(deck)
            .set_echo_delay_sec(delay_sec);
    }

    /// Promote deck B to the main deck. Returns false when B has no audio.
    pub fn handoff(&self) -> bool {
        self.decks().handoff()
    }

    pub fn deck_position(&self, deck: DeckId) -> f64 {
        self.mixer.lock().deck(deck).position_sec()
    }

    pub fn deck_duration(&self, deck: DeckId) -> f64 {
        self.mixer.lock().deck(deck).duration_sec()
    }

    pub fn deck_is_playing(&self, deck: DeckId) -> bool {
        self.mixer.lock().deck(deck).is_playing()
    }

    /// Current gain-envelope target of a deck (0..1).
    pub fn deck_gain(&self, deck: DeckId) -> f32 {
        self.mixer.lock().deck(deck).gain_target()
    }

    pub fn deck_rate(&self, deck: DeckId) -> f32 {
        self.mixer.lock().deck(deck).rate()
    }

    /// Label passed to [`Self::load_into`] for a deck (empty when unlabelled).
    pub fn deck_label(&self, deck: DeckId) -> String {
        self.mixer.lock().deck(deck).label().to_string()
    }

    /// Decode `bytes` and load them into `deck` paused at zero gain. Returns
    /// the duration in seconds. Unlike [`Self::load_bytes`] this does not
    /// auto-play; the caller starts the deck with [`Self::play_deck`] and
    /// ramps its gain, like the cuefield prepared-media flow.
    pub fn load_into(&self, deck: DeckId, bytes: Vec<u8>, label: &str) -> Result<f64> {
        self.decks().load_into(deck, bytes, label)
    }

    /// AnalyserNode-style byte spectrum: `bins` magnitudes over 0..Nyquist
    /// mapped through `(20*log10(mag) + 100) / 70 → 0..1` (the WebAudio
    /// `minDecibels -100 / maxDecibels -30` default), computed from the most
    /// recent `2 * bins` history samples with a Blackman window.
    pub fn spectrum_bytes(&mut self, bins: usize) -> Option<(Vec<f32>, f64)> {
        let bins = bins.clamp(64, 1024);
        let fft_size = bins * 2;
        let (samples, rate) = {
            let m = self.mixer.lock();
            if m.history.len() < fft_size {
                return None;
            }
            let mut v: Vec<f32> = m.history.iter().copied().collect();
            v.resize(HISTORY.max(fft_size), 0.0);
            (v, m.sample_rate)
        };
        let tail = &samples[samples.len() - fft_size..];
        let mut buf: Vec<Complex<f32>> = tail
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let x = std::f32::consts::TAU * i as f32 / (fft_size - 1) as f32;
                let w = 0.42 - 0.5 * x.cos() + 0.08 * (2.0 * x).cos();
                Complex::new(*s * w, 0.0)
            })
            .collect();
        self.plan.process(&mut buf);
        let norm = 1.0 / fft_size as f32;
        let mut out = Vec::with_capacity(bins);
        for c in buf.iter().take(bins) {
            let mag = c.norm() * norm;
            let db = 20.0 * mag.max(1e-6).log10();
            out.push(((db + 100.0) / 70.0).clamp(0.0, 1.0));
        }
        Some((out, rate as f64))
    }

    pub fn levels(&mut self) -> Bands {
        let (samples, rate) = {
            let m = self.mixer.lock();
            if m.history.is_empty() {
                (Vec::new(), m.sample_rate)
            } else {
                let mut v: Vec<f32> = m.history.iter().copied().collect();
                v.resize(HISTORY, 0.0);
                (v, m.sample_rate)
            }
        };
        if samples.is_empty() {
            // Original idle branch: envelopes decay, the pulse dies fast.
            self.smooth_bass *= 0.91;
            self.smooth_mid *= 0.91;
            self.smooth_treb *= 0.91;
            self.smooth_energy *= 0.91;
            self.beat_pulse *= 0.82;
            self.prev_energy *= 0.88;
            return Bands::default();
        }
        let mut buf: Vec<Complex<f32>> = samples[samples.len() - FFT_SIZE..]
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let w = 0.5
                    - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32).cos();
                Complex::new(*s * w, 0.0)
            })
            .collect();
        self.plan.process(&mut buf);

        let bin_hz = rate as f32 / FFT_SIZE as f32;
        // Original analysis (11-main-loop.js:363-402): five `beatBandRms`
        // bands, then a peak-following normalisation per visual band.
        let sub = band_rms(&buf, bin_hz, 38.0, 74.0, FFT_SIZE);
        let kick_core = band_rms(&buf, bin_hz, 52.0, 165.0, FFT_SIZE);
        let kick_body = band_rms(&buf, bin_hz, 165.0, 420.0, FFT_SIZE);
        let vocal = band_rms(&buf, bin_hz, 420.0, 2600.0, FFT_SIZE);
        let inst = band_rms(&buf, bin_hz, 2600.0, 6200.0, FFT_SIZE);
        let high = band_rms(&buf, bin_hz, 6200.0, (rate as f32 * 0.5).min(16000.0), FFT_SIZE);
        let b_kick = (kick_core * 0.86 + sub * 0.42 + kick_body * 0.10).min(1.0);
        let rms = (samples[samples.len() - FFT_SIZE..]
            .iter()
            .map(|s| s * s)
            .sum::<f32>()
            / FFT_SIZE as f32)
            .sqrt();

        // Dynamic peak tracking (decay 0.994/0.993/0.992/0.995 with the
        // original floors).
        self.bass_peak = (self.bass_peak * 0.994).max(b_kick).max(0.030);
        self.mid_peak = (self.mid_peak * 0.993).max(inst).max(0.026);
        self.treb_peak = (self.treb_peak * 0.992).max(high).max(0.018);
        self.energy_peak = (self.energy_peak * 0.995).max(rms).max(0.030);

        let rb = (b_kick / (self.bass_peak * 0.66).max(0.038))
            .min(1.0)
            .powf(0.78);
        let rm = (inst / (self.mid_peak * 0.70).max(0.025))
            .min(1.0)
            .powf(0.86);
        let rt = (high / (self.treb_peak * 0.74).max(0.020))
            .min(1.0)
            .powf(0.92);
        let re = (rms / (self.energy_peak * 0.68).max(0.034))
            .min(1.0)
            .powf(0.82);

        // Onsets (used by the beat-camera gates in the original).
        let bass_onset = (rb - self.smooth_bass).max(0.0);
        let energy_onset = (re - self.prev_energy).max(0.0);
        self.prev_energy = self.prev_energy * 0.88 + re * 0.12;

        // Asymmetric attack/release (fast attack, slow release) — this is what
        // makes the dot matrix punch on kicks instead of smearing.
        fn env(prev: f32, next: f32, attack: f32, release: f32) -> f32 {
            prev + (next - prev) * if next > prev { attack } else { release }
        }
        self.smooth_bass = env(
            self.smooth_bass,
            (rb * 0.78 + re * 0.025).min(0.82),
            0.28,
            0.075,
        );
        self.smooth_mid = env(
            self.smooth_mid,
            (rm * 0.64 + re * 0.025).min(0.68),
            0.18,
            0.060,
        );
        self.smooth_treb = env(self.smooth_treb, (rt * 0.54).min(0.56), 0.18, 0.055);
        self.smooth_energy = env(self.smooth_energy, re.min(0.72), 0.16, 0.055);

        // Beat pulse: a strong low-band + energy onset fires it, then it
        // decays at 0.36^(dt*60) (~0.017 per frame at 60 Hz).
        if bass_onset > 0.075 && rb > 0.32 && energy_onset > 0.020 {
            self.beat_pulse = self
                .beat_pulse
                .max((bass_onset * 0.18).min(0.12));
        }
        self.beat_pulse *= 0.36f32.powf(1.0 / 60.0);

        // Uniform mapping (11-main-loop.js:548-556).
        let bass = (self.smooth_bass * 1.05 + self.beat_pulse * 0.18).min(0.90);
        let mid = (self.smooth_mid * 1.12).min(0.72);
        let treble = (self.smooth_treb * 1.20).min(0.62);
        let energy = self.smooth_energy.max(self.beat_pulse * 0.30).clamp(0.0, 1.0);

        Bands {
            bass,
            mid,
            treble,
            energy,
            beat: self.beat_pulse.clamp(0.0, 1.0),
        }
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mixer: Arc<Mutex<Mixer>>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let out_channels = config.channels as usize;
    device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _| render_into(&mixer, data, out_channels),
            |err| tracing::error!(?err, "cpal stream error"),
            None,
        )
        .context("build output stream")
}

fn render_into<T>(mixer: &Arc<Mutex<Mixer>>, data: &mut [T], out_channels: usize)
where
    T: FromSample<f32>,
{
    let mut guard = mixer.lock();
    let m = &mut *guard;
    let frame_count = data.len() / out_channels.max(1);
    if !m.deck_a.has_samples() && !m.deck_b.has_samples() {
        for s in data.iter_mut() {
            *s = T::from_sample_(0.0);
        }
        return;
    }
    m.pair_scratch.clear();
    m.pair_scratch.resize(frame_count, (0.0, 0.0));
    m.mix_scratch.clear();
    m.mix_scratch.resize(frame_count, 0.0);
    m.deck_a
        .render(frame_count, &mut m.pair_scratch, &mut m.mix_scratch);
    m.deck_b
        .render(frame_count, &mut m.pair_scratch, &mut m.mix_scratch);
    for f in 0..frame_count {
        let (l, r) = m.pair_scratch[f];
        let mono = m.mix_scratch[f];
        m.push_history(mono);
        let base = f * out_channels;
        if out_channels == 1 {
            data[base] = T::from_sample_((l + r) * 0.5);
        } else {
            data[base] = T::from_sample_(l);
            data[base + 1] = T::from_sample_(r);
            for ch in 2..out_channels {
                data[base + ch] = T::from_sample_(0.0);
            }
        }
    }
}

struct Decoded {
    samples: Vec<f32>,
    sample_rate: u32,
}

fn decode_file(path: &Path) -> Result<Decoded> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    decode_media_source(mss, hint)
}

fn decode_media_source(
    mss: MediaSourceStream,
    hint: Hint,
) -> Result<Decoded> {
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .context("probe format")?;
    let mut format = probed.format;
    let (track_id, codec_params) = {
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| anyhow!("no decodable audio track"))?;
        (track.id, track.codec_params.clone())
    };
    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .context("create decoder")?;

    let mut sample_rate = codec_params.sample_rate.unwrap_or(44_100);
    let mut samples: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break
            }
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(e).context("read packet"),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                if spec.rate != sample_rate {
                    sample_rate = spec.rate;
                }
                let ch = spec.channels.count();
                let mut sbuf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                sbuf.copy_interleaved_ref(decoded);
                let data = sbuf.samples();
                for frame in data.chunks(ch) {
                    let l = frame[0];
                    let r = if ch > 1 { frame[1] } else { frame[0] };
                    samples.push(l);
                    samples.push(r);
                }
            }
            Err(SymError::DecodeError(_)) => continue,
            Err(e) => return Err(e).context("decode packet"),
        }
    }
    if samples.is_empty() {
        bail!("decoded audio is empty");
    }
    Ok(Decoded {
        samples,
        sample_rate,
    })
}

fn resample_stereo(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if src_rate == dst_rate || input.len() < 2 {
        return input.to_vec();
    }
    let src_frames = input.len() / 2;
    let dst_frames =
        ((src_frames as f64) * dst_rate as f64 / src_rate as f64).round() as usize;
    let mut out = Vec::with_capacity(dst_frames * 2);
    for i in 0..dst_frames {
        let t = i as f64 * src_rate as f64 / dst_rate as f64;
        let idx = t.floor() as usize;
        let frac = (t - idx as f64) as f32;
        let i0 = idx.min(src_frames - 1) * 2;
        let i1 = (idx + 1).min(src_frames - 1) * 2;
        let l = input[i0] * (1.0 - frac) + input[i1] * frac;
        let r = input[i0 + 1] * (1.0 - frac) + input[i1 + 1] * frac;
        out.push(l);
        out.push(r);
    }
    out
}