//! RBJ biquad filters used by the cinematic beat analysis.
//!
//! The reference builds its four analysis bands and the DJ path's high/low
//! pair with the textbook RBJ cookbook coefficients
//! (`03-beat/01-audio-beat-analysis.js`). The filters run sample-by-sample in
//! double precision with a transposed direct form II state, matching the
//! original's per-sample loop.

/// One RBJ biquad, normalized so `a0 = 1`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn from_coeffs(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// RBJ band-pass (constant 0 dB peak gain).
    pub fn band_pass(sample_rate: f64, freq: f64, q: f64) -> Self {
        let w0 = std::f64::consts::TAU * (freq / sample_rate).clamp(1e-6, 0.499);
        let (sin, cos) = (w0.sin(), w0.cos());
        let alpha = sin / (2.0 * q.max(0.01));
        Self::from_coeffs(alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
    }

    /// RBJ high-pass.
    pub fn high_pass(sample_rate: f64, freq: f64, q: f64) -> Self {
        let w0 = std::f64::consts::TAU * (freq / sample_rate).clamp(1e-6, 0.499);
        let (sin, cos) = (w0.sin(), w0.cos());
        let alpha = sin / (2.0 * q.max(0.01));
        let b1 = -(1.0 + cos);
        Self::from_coeffs(
            (1.0 + cos) * 0.5,
            b1,
            (1.0 + cos) * 0.5,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    /// RBJ low-pass.
    pub fn low_pass(sample_rate: f64, freq: f64, q: f64) -> Self {
        let w0 = std::f64::consts::TAU * (freq / sample_rate).clamp(1e-6, 0.499);
        let (sin, cos) = (w0.sin(), w0.cos());
        let alpha = sin / (2.0 * q.max(0.01));
        Self::from_coeffs(
            (1.0 - cos) * 0.5,
            1.0 - cos,
            (1.0 - cos) * 0.5,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    /// Processes one sample (transposed direct form II).
    pub fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    /// Filters a whole buffer in place.
    pub fn run(&mut self, samples: &mut [f64]) {
        for s in samples.iter_mut() {
            *s = self.tick(*s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_pass_keeps_the_band_centre_and_drops_dc() {
        let sr = 44_100.0f64;
        let mut f = Biquad::band_pass(sr, 1000.0, 0.9);
        // Feed a 1 kHz sine for a second; RMS of the tail stays in the same
        // order of magnitude as the input.
        let mut buf: Vec<f64> = (0..44_100)
            .map(|i| (std::f64::consts::TAU * 1000.0 * i as f64 / sr).sin())
            .collect();
        f.run(&mut buf);
        let rms: f64 = (buf[22_050..].iter().map(|v| v * v).sum::<f64>()
            / 22_050.0)
            .sqrt();
        assert!(rms > 0.2, "band centre should pass, rms={rms}");
        // DC blocks.
        let mut dc = vec![1.0f64; 44_100];
        let mut f2 = Biquad::band_pass(sr, 1000.0, 0.9);
        f2.run(&mut dc);
        let tail = dc[43_000..].iter().fold(0.0f64, |acc, v| acc.max(v.abs()));
        assert!(tail < 0.01, "DC must be blocked, tail={tail}");
    }

    #[test]
    fn low_pass_rejects_high_frequencies() {
        let sr = 48_000.0f64;
        let mut buf: Vec<f64> = (0..48_000)
            .map(|i| (std::f64::consts::TAU * 8000.0 * i as f64 / sr).sin())
            .collect();
        let mut f = Biquad::low_pass(sr, 178.0, 0.82);
        f.run(&mut buf);
        let rms: f64 = (buf[24_000..].iter().map(|v| v * v).sum::<f64>() / 24_000.0).sqrt();
        assert!(rms < 0.1, "8 kHz must be attenuated, rms={rms}");
    }
}
