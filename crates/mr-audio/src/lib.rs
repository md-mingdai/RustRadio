//! Real-time audio playback for RustRadio.
//!
//! M2 uses symphonia for decoding and cpal for output. The engine decodes a
//! local file into stereo f32, resamples to the device rate, and feeds a cpal
//! callback. A rustfft analyser derives the bass/mid/treble envelope used by
//! the camera and particle stage.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use parking_lot::Mutex;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const HISTORY: usize = 8192;
const FFT_SIZE: usize = 2048;

/// Decode audio bytes to interleaved stereo f32 without touching an output
/// device. Used by smoke tests and future gapless preloading.
pub fn decode_bytes(bytes: Vec<u8>) -> Result<(Vec<f32>, u32)> {
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let decoded = decode_media_source(mss, Hint::new()).context("decode bytes")?;
    Ok((decoded.samples, decoded.sample_rate))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Bands {
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub energy: f32,
    pub beat: f32,
}

struct Player {
    samples: Vec<f32>,
    pos: usize,
    playing: bool,
    volume: f32,
    gain: f32,
    duration: f64,
    sample_rate: u32,
    history: VecDeque<f32>,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            samples: Vec::new(),
            pos: 0,
            playing: false,
            volume: 0.72,
            gain: 0.0,
            duration: 0.0,
            sample_rate: 48_000,
            history: VecDeque::with_capacity(HISTORY),
        }
    }
}

impl Player {
    fn push_history(&mut self, v: f32) {
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(v);
    }
}

pub struct AudioEngine {
    player: Arc<Mutex<Player>>,
    _stream: cpal::Stream,
    device_rate: u32,
    plan: Arc<dyn Fft<f32>>,
    bass_avg: f32,
    bass_peak: f32,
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
        let player = Arc::new(Mutex::new(Player {
            sample_rate: device_rate,
            ..Default::default()
        }));
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => build_stream::<f32>(&device, config, player.clone())?,
            cpal::SampleFormat::I16 => build_stream::<i16>(&device, config, player.clone())?,
            cpal::SampleFormat::U16 => build_stream::<u16>(&device, config, player.clone())?,
            other => bail!("unsupported output sample format: {other:?}"),
        };
        stream.play().context("start output stream")?;

        let plan = FftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        Ok(Self {
            player,
            _stream: stream,
            device_rate,
            plan,
            bass_avg: 0.0,
            bass_peak: 0.1,
        })
    }

    pub fn load_file(&mut self, path: &Path) -> Result<f64> {
        let decoded = decode_file(path).context("decode audio file")?;
        Ok(self.adopt(decoded))
    }

    /// Decodes already-downloaded audio bytes (e.g. a NetEase stream).
    pub fn load_bytes(&mut self, bytes: Vec<u8>) -> Result<f64> {
        let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
        let decoded = decode_media_source(mss, Hint::new()).context("decode audio bytes")?;
        Ok(self.adopt(decoded))
    }

    fn adopt(&mut self, decoded: Decoded) -> f64 {
        let samples = resample_stereo(&decoded.samples, decoded.sample_rate, self.device_rate);
        let frames = samples.len() / 2;
        let duration = frames as f64 / self.device_rate as f64;
        let mut p = self.player.lock();
        p.samples = samples;
        p.pos = 0;
        p.duration = duration;
        p.sample_rate = self.device_rate;
        p.history.clear();
        p.gain = 0.0;
        p.playing = true;
        duration
    }

    pub fn toggle(&self) {
        let mut p = self.player.lock();
        if !p.samples.is_empty() {
            p.playing = !p.playing;
        }
    }

    pub fn play(&self) {
        let mut p = self.player.lock();
        if !p.samples.is_empty() {
            if p.pos >= p.samples.len() {
                p.pos = 0;
            }
            p.playing = true;
        }
    }

    pub fn pause(&self) {
        self.player.lock().playing = false;
    }

    pub fn is_playing(&self) -> bool {
        self.player.lock().playing
    }

    pub fn has_track(&self) -> bool {
        !self.player.lock().samples.is_empty()
    }

    pub fn position(&self) -> f64 {
        let p = self.player.lock();
        if p.sample_rate == 0 {
            return 0.0;
        }
        (p.pos / 2) as f64 / p.sample_rate as f64
    }

    pub fn duration(&self) -> f64 {
        self.player.lock().duration
    }

    pub fn seek(&self, secs: f64) {
        let mut p = self.player.lock();
        let frame = (secs.max(0.0) * p.sample_rate as f64) as usize;
        p.pos = (frame * 2).min(p.samples.len().saturating_sub(2));
        p.history.clear();
    }

    pub fn set_volume(&self, volume: f32) {
        self.player.lock().volume = volume.clamp(0.0, 1.0);
    }

    pub fn volume(&self) -> f32 {
        self.player.lock().volume
    }

    pub fn set_position_fraction(&self, frac: f32) {
        let duration = self.duration();
        self.seek(duration * frac.clamp(0.0, 1.0) as f64);
    }

    /// Port of `beatBandRms(data, sampleRate, fftSize, hz0, hz1)`: RMS over
    /// the FFT bins covering `[hz0, hz1]`, normalised to 0..1.
    fn band_rms(&self, buf: &[Complex<f32>], bin_hz: f32, hz0: f32, hz1: f32) -> f32 {
        let a = ((hz0 / bin_hz) as usize).max(1);
        let b = ((hz1 / bin_hz).ceil() as usize).min(buf.len() / 2 - 1);
        let span = b.saturating_sub(a) + 1;
        if span < 1 {
            return 0.0;
        }
        let sum: f32 = buf[a..=b].iter().map(|c| c.norm() / FFT_SIZE as f32).map(|v| v * v).sum();
        sum.sqrt()
    }

    pub fn levels(&mut self) -> Bands {
        let (samples, rate) = {
            let p = self.player.lock();
            if p.history.is_empty() {
                (Vec::new(), p.sample_rate)
            } else {
                let mut v: Vec<f32> = p.history.iter().copied().collect();
                v.resize(HISTORY, 0.0);
                (v, p.sample_rate)
            }
        };
        if samples.is_empty() {
            self.bass_avg *= 0.92;
            self.bass_peak = (self.bass_peak * 0.995).max(0.1);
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
        // Original five-band split (beat-camera runtime): sub/kick/body/vocal/snap.
        let sub = self.band_rms(&buf, bin_hz, 38.0, 74.0);
        let kick = self.band_rms(&buf, bin_hz, 52.0, 165.0);
        let body = self.band_rms(&buf, bin_hz, 165.0, 420.0);
        let vocal = self.band_rms(&buf, bin_hz, 420.0, 2600.0);
        let snap = self.band_rms(&buf, bin_hz, 1800.0, 9200.0);
        let low = (kick * 0.86 + sub * 0.42).min(1.0);

        let mut bass = 0.0f32;
        let mut bass_n = 0usize;
        let mut mid = 0.0f32;
        let mut mid_n = 0usize;
        let mut treble = 0.0f32;
        let mut treble_n = 0usize;
        for i in 1..FFT_SIZE / 2 {
            let f = i as f32 * bin_hz;
            let mag = buf[i].norm() / FFT_SIZE as f32;
            if f < 165.0 {
                bass += mag;
                bass_n += 1;
            } else if f < 2000.0 {
                mid += mag;
                mid_n += 1;
            } else if f < 9000.0 {
                treble += mag;
                treble_n += 1;
            }
        }
        let bass = ((bass / bass_n.max(1) as f32) * 7.0).clamp(0.0, 1.0).powf(0.75);
        let mid = ((mid / mid_n.max(1) as f32) * 10.0).clamp(0.0, 1.0).powf(0.8);
        let treble = ((treble / treble_n.max(1) as f32) * 14.0)
            .clamp(0.0, 1.0)
            .powf(0.85);
        let energy = (samples[samples.len() - FFT_SIZE..]
            .iter()
            .map(|s| s * s)
            .sum::<f32>()
            / FFT_SIZE as f32)
            .sqrt()
            .clamp(0.0, 1.0)
            .min(0.9);

        // Onset from the combined low band with adaptive peak tracking.
        self.bass_avg += (low - self.bass_avg) * 0.12;
        self.bass_peak = (self.bass_peak * 0.997).max(low).max(0.08);
        let onset = (low - self.bass_avg).max(0.0) / self.bass_peak.max(0.1);
        let beat = (onset * 1.8).clamp(0.0, 1.0) * (0.55 + 0.45 * vocal.clamp(0.0, 1.0));
        let _ = (body, snap);

        Bands {
            bass,
            mid,
            treble,
            energy,
            beat,
        }
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    player: Arc<Mutex<Player>>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let out_channels = config.channels as usize;
    device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _| render_into(&player, data, out_channels),
            |err| tracing::error!(?err, "cpal stream error"),
            None,
        )
        .context("build output stream")
}

fn render_into<T>(player: &Arc<Mutex<Player>>, data: &mut [T], out_channels: usize)
where
    T: FromSample<f32>,
{
    let mut p = player.lock();
    if p.samples.len() < 2 {
        for s in data.iter_mut() {
            *s = T::from_sample_(0.0);
        }
        return;
    }
    let frame_count = data.len() / out_channels.max(1);
    // Soft fade in/out (~0.35 s time constant) matching the original player's
    // eased gain instead of hard start/stop clicks.
    let coeff = 0.00006f32;
    for f in 0..frame_count {
        let target = if p.playing { p.volume } else { 0.0 };
        p.gain += (target - p.gain) * coeff;
        let (l, r) = if (p.playing || p.gain > 0.0004) && p.pos + 1 < p.samples.len() {
            let l = p.samples[p.pos];
            let r = p.samples[p.pos + 1];
            p.pos += 2;
            (l, r)
        } else {
            (0.0, 0.0)
        };
        let g = p.gain;
        p.push_history((l + r) * 0.5 * g);
        let base = f * out_channels;
        if out_channels == 1 {
            data[base] = T::from_sample_((l + r) * 0.5 * g);
        } else {
            data[base] = T::from_sample_(l * g);
            data[base + 1] = T::from_sample_(r * g);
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
