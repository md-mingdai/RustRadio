//! Small easing / tween helpers used by the native UI shell.
//!
//! The original Mineradio front-end animates with CSS transitions and GSAP
//! (`cubic-bezier(.16, 1, .3, 1)`, `power2.out`, `expo.out`, …). This module
//! carries the equivalent timing primitives for the egui rewrite plus a tiny
//! [`Animated`] value that interpolates towards a target over a fixed
//! duration.
//!
//! Everything here is allocation-free; the hot paths are a couple of f32
//! operations per widget per frame.

// Not every curve is used by the current shell yet; they document the full
// original motion vocabulary for future panels.
#![allow(dead_code)]

/// Named easing curves. The Bézier variants mirror the CSS declarations used
/// by the original stylesheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    Linear,
    /// GSAP `power2.out` / CSS `ease-out` cubic.
    OutCubic,
    /// GSAP `expo.out` — fast start, very soft landing (login panel).
    OutExpo,
    /// GSAP `power2.in` — slow start, accelerating exit (panel close).
    InCubic,
    /// GSAP `power2.inOut` (modal mask close).
    InOutCubic,
    /// `t²(3 - 2t)`.
    Smoothstep,
    /// `cubic-bezier(.16, 1, .3, 1)` — the workhorse curve of the original UI
    /// (home, playlist panel, player bar, FX panel).
    Bezier16_1_3_1,
    /// `cubic-bezier(.22, 1, .36, 1)` — splash / lyric reveal.
    Bezier22_1_36_1,
    /// `cubic-bezier(.5, 0, .7, 1)` — FX panel close.
    Bezier5_0_7_1,
    /// `cubic-bezier(.18, .86, .24, 1)` — shelf rows / reorder moves.
    Bezier18_86_24_1,
    /// `cubic-bezier(.2, .8, .2, 1)` — small UI pops.
    Bezier2_8_2_1,
    /// `cubic-bezier(.16, .84, .32, 1.02)` — lyric line entrance.
    Bezier16_84_32_1_02,
    /// `cubic-bezier(.55, 0, .85, .45)` — lyric line exit.
    Bezier55_0_85_45,
}

impl Easing {
    /// Evaluate the curve for normalised time `t` in `0..=1`.
    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::OutCubic => ease_out_cubic(t),
            Self::OutExpo => ease_out_expo(t),
            Self::InCubic => ease_in_cubic(t),
            Self::InOutCubic => ease_in_out_cubic(t),
            Self::Smoothstep => smoothstep(t),
            Self::Bezier16_1_3_1 => bezier_y(t, 0.16, 1.0, 0.3, 1.0),
            Self::Bezier22_1_36_1 => bezier_y(t, 0.22, 1.0, 0.36, 1.0),
            Self::Bezier5_0_7_1 => bezier_y(t, 0.5, 0.0, 0.7, 1.0),
            Self::Bezier18_86_24_1 => bezier_y(t, 0.18, 0.86, 0.24, 1.0),
            Self::Bezier2_8_2_1 => bezier_y(t, 0.2, 0.8, 0.2, 1.0),
            Self::Bezier16_84_32_1_02 => bezier_y(t, 0.16, 0.84, 0.32, 1.02),
            Self::Bezier55_0_85_45 => bezier_y(t, 0.55, 0.0, 0.85, 0.45),
        }
    }
}

/// CSS-style `cubic-bezier(x1, y1, x2, y2)` as a reusable function.
///
/// Returns a closure so a curve can be evaluated many times without re-solving
/// the control points each call.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> impl Fn(f32) -> f32 {
    move |t: f32| bezier_y(t, x1, y1, x2, y2)
}

/// `1 - (1 - t)³`
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
}

/// `1 - 2^(-10t)` (saturates at exactly 1).
pub fn ease_out_expo(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2f32.powf(-10.0 * t)
    }
}

/// `t³`
pub fn ease_in_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

/// `power2.inOut`
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let f = -2.0 * t + 2.0;
        1.0 - f * f * f * 0.5
    }
}

/// GSAP `back.out(s)` — overshoots past the target then settles.
pub fn ease_out_back(t: f32, s: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + t * t * ((s + 1.0) * t + s)
}

/// GSAP `elastic.out(a, p)` — damped spring oscillation.
pub fn ease_out_elastic(t: f32, amplitude: f32, period: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let p = period.max(0.001);
    let a = amplitude.max(1.0);
    let s = p / std::f32::consts::TAU * (1.0 / a).clamp(-1.0, 1.0).acos();
    a * 2f32.powf(-10.0 * t) * ((t - s) * std::f32::consts::TAU / p).sin() + 1.0
}

/// `t²(3 - 2t)`
pub fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

pub fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// Compound cubic Bézier with fixed endpoints `P0 = 0`, `P3 = 1`.
fn bezier_axis(t: f32, a1: f32, a2: f32) -> f32 {
    let u = 1.0 - t;
    3.0 * u * u * t * a1 + 3.0 * u * t * t * a2 + t * t * t
}

fn bezier_derivative(t: f32, a1: f32, a2: f32) -> f32 {
    let u = 1.0 - t;
    3.0 * u * u * a1 + 6.0 * u * t * (a2 - a1) + 3.0 * t * t * (1.0 - a2)
}

/// Solve x(t) = x for t, then evaluate y(t). Newton-Raphson with a bisection
/// fallback, like the usual WebKit implementation.
fn bezier_y(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let mut t = x;
    for _ in 0..8 {
        let err = bezier_axis(t, x1, x2) - x;
        if err.abs() < 1e-5 {
            return bezier_axis(t, y1, y2);
        }
        let d = bezier_derivative(t, x1, x2);
        if d.abs() < 1e-5 {
            break;
        }
        t = (t - err / d).clamp(0.0, 1.0);
    }
    // Bisection fallback for near-vertical curve segments.
    let mut lo = 0.0;
    let mut hi = 1.0;
    let mut t = 0.5;
    for _ in 0..20 {
        if bezier_axis(t, x1, x2) < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) * 0.5;
    }
    bezier_axis(t, y1, y2)
}

/// A single f32 value that eases towards a target over a fixed duration.
///
/// Usage: call [`Animated::set`] every frame with the desired target and the
/// duration for that transition, then [`Animated::update`] once per frame with
/// the frame delta time. Re-targeting mid-flight starts from the current
/// (possibly partially faded) value, exactly like an interrupted CSS
/// transition.
#[derive(Clone, Copy, Debug)]
pub struct Animated {
    pub value: f32,
    pub target: f32,
    pub duration: f32,
    from: f32,
    elapsed: f32,
}

impl Animated {
    pub const fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            duration: 0.0,
            from: value,
            elapsed: 0.0,
        }
    }

    /// Set the target, keeping the current value as the new starting point
    /// when the target actually changes.
    pub fn set(&mut self, target: f32, duration: f32) {
        if (target - self.target).abs() <= 1e-6 && self.duration > 0.0 {
            // Same target as the running tween: don't restart it every frame.
            return;
        }
        if duration <= 1e-6 {
            self.snap(target);
            return;
        }
        self.from = self.value;
        self.target = target;
        self.duration = duration;
        self.elapsed = 0.0;
    }

    /// Jump immediately to `value`, cancelling any running tween.
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.from = value;
        self.target = value;
        self.duration = 0.0;
        self.elapsed = 0.0;
    }

    /// Advance the tween by `dt` seconds using `easing` for the progress
    /// curve. The duration is authoritative: the value lands exactly on the
    /// target when the elapsed time reaches `duration`.
    pub fn update(&mut self, dt: f32, easing: Easing) {
        if self.duration <= 1e-6 || (self.target - self.value).abs() <= 1e-6 {
            self.value = self.target;
            return;
        }
        self.elapsed += dt.max(0.0);
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);
        self.value = self.from + (self.target - self.from) * easing.eval(t);
        if t >= 1.0 {
            self.value = self.target;
        }
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    /// Seconds since the running tween started (0 when idle).
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    /// Advance with a different curve for the opening vs closing direction
    /// (the original uses `power2.out` in, `power2.in` out, and so on).
    pub fn update_dir(&mut self, dt: f32, opening: Easing, closing: Easing) {
        let curve = if self.target >= self.from {
            opening
        } else {
            closing
        };
        self.update(dt, curve);
    }

    pub fn is_animating(&self) -> bool {
        (self.target - self.value).abs() > 0.001
    }

    /// A tween is still running (duration not yet elapsed).
    pub fn is_running(&self) -> bool {
        self.duration > 1e-6 && self.elapsed < self.duration
    }
}

/// Per-frame delta time for UI animations, clamped against stalls and the
/// headless screenshot tool's large time jumps.
pub fn frame_dt(ui: &egui::Ui) -> f32 {
    ui.input(|i| i.stable_dt).min(0.05)
}
