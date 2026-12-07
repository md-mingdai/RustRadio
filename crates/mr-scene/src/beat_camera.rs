//! Beat-driven camera choreography.
//!
//! Port of the non-DJ path of
//! `public/js/modules/01-scene/02-beat-camera-runtime.js` plus the orbit
//! composition from `01-orbit-free-camera.js`: realtime beats spawn envelope
//! events (attack/hold/release) with combo-dependent amplitudes
//! (downbeat/push/drop/rebound/accent); the strongest event drives radius /
//! phi / roll kicks, and the aggregate punch shrinks the FOV with the
//! original's asymmetric easing. Cinema dynamics (energy/low envelope
//! followers) scale the whole rig so quiet passages stay calm.

use crate::camera::OrbitCamera;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combo {
    Downbeat,
    Push,
    Drop,
    Rebound,
    Accent,
}

#[derive(Clone, Copy, Debug)]
struct BeatEvent {
    start: f64,
    attack: f32,
    hold: f32,
    release: f32,
    amp: f32,
    zoom_amp: f32,
    phi_amp: f32,
    roll_amp: f32,
    combo: Combo,
    phase: f32,
}

pub struct BeatCamera {
    events: Vec<BeatEvent>,
    /// Aggregate envelope punch (0..~0.9).
    pub punch: f32,
    /// Orbit kicks composed into the cinema offset by the app (original
    /// `orbit.cineTheta = drift + beatCam.thetaKick * beatDamp`).
    pub theta_kick: f32,
    pub phi_kick: f32,
    pub radius_kick: f32,
    /// Roll kick is applied to the camera directly (`camera.rotation.z`).
    pub roll_kick: f32,
    /// 0..1 downbeat accent (decays over 0.15 s); feeds the lyric sway.
    pub downbeat: f32,
    /// `fx.cinemaShake` (0..1.8, default 0.5); scales kicks, roll and FOV.
    pub shake: f32,
    beat_count: u32,
    last_trigger: f64,
    /// Base envelope constants (`beatCam.attack/hold/release`).
    attack: f32,
    hold: f32,
    release: f32,
    // Cinema dynamics.
    avg: f32,
    low_avg: f32,
    peak: f32,
    /// Smoothed dynamics scale (0.34..1.08).
    pub scale: f32,
    // Camera punch accumulator and smoothed FOV.
    cam_punch: f32,
    fov: f32,
}

impl Default for BeatCamera {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            punch: 0.0,
            theta_kick: 0.0,
            phi_kick: 0.0,
            radius_kick: 0.0,
            roll_kick: 0.0,
            downbeat: 0.0,
            beat_count: 0,
            last_trigger: -10.0,
            shake: 0.5,
            attack: 0.028,
            hold: 0.030,
            release: 0.185,
            avg: 0.0,
            low_avg: 0.0,
            peak: 0.30,
            scale: 0.82,
            cam_punch: 0.0,
            fov: 45.0,
        }
    }
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl BeatCamera {
    /// Spawns one beat event from the realtime analyser. `low/body/snap` are
    /// the raw band envelopes (0..1); `confidence` the detector confidence.
    /// Gated by the original's 0.46 s realtime minimum interval.
    pub fn trigger(
        &mut self,
        now: f64,
        strength: f32,
        low: f32,
        body: f32,
        snap: f32,
        confidence: f32,
    ) {
        if now - self.last_trigger < 0.46 {
            return;
        }
        self.last_trigger = now;
        self.beat_count += 1;
        let slot = (self.beat_count - 1) % 4;
        let mut combo = match slot {
            0 => Combo::Downbeat,
            1 => Combo::Push,
            2 => Combo::Drop,
            _ => Combo::Rebound,
        };
        if strength > 0.84 && slot != 0 {
            combo = Combo::Accent;
        }
        let tone_sum = (low + body + snap).max(0.001);
        let low_t = low / tone_sum;
        let body_t = body / tone_sum;
        let snap_t = snap / tone_sum;
        let mass = (low * 0.76 + body * 0.20).clamp(0.0, 1.0);
        let sharpness = (snap * 0.70 + body * 0.12).clamp(0.0, 1.0);
        let mode = if snap_t > 0.42 && snap_t > low_t * 1.18 && snap_t > body_t * 1.08 {
            2 // snap
        } else if body_t > 0.46 && body_t > low_t * 1.12 {
            1 // body
        } else {
            0 // deep
        };
        let mut amp = (0.15 + strength * 0.34 + confidence * 0.06 + mass * 0.13 + snap_t * 0.04)
            .clamp(0.18, 0.72);
        if mode == 0 {
            amp = (amp * 1.12).min(0.62);
        }
        // Live source damping.
        amp *= 0.92;
        let dyn_scale = self.camera_dynamics_scale(0.92 + strength * 0.12 + mass * 0.08);
        amp *= dyn_scale;
        let attack = (self.attack * (1.18 - sharpness * 0.55)).clamp(0.014, 0.038);
        let hold = (self.hold * (0.62 + low * 0.55 + body * 0.25)).clamp(0.014, 0.052);
        let mut release =
            (self.release * (0.76 + mass * 0.56 + body * 0.18 - sharpness * 0.18))
                .clamp(0.110, 0.255);
        let mut zoom_amp = 0.070 + mass * 0.190 + 0.018 + strength * 0.045;
        let mut phi_amp = 0.002
            + match mode {
                1 => 0.012,
                2 => 0.005,
                _ => 0.002,
            };
        let mut roll_amp = if mode == 2 {
            0.003 + snap_t * 0.004
        } else {
            0.0008
        };
        zoom_amp *= 0.76 + dyn_scale * 0.28;
        phi_amp *= 0.82 + dyn_scale * 0.20;
        roll_amp *= 0.78 + dyn_scale * 0.24;
        match combo {
            Combo::Downbeat => {
                amp *= 1.10;
                zoom_amp *= 1.18;
                phi_amp *= 0.72;
                self.downbeat = 1.0;
            }
            Combo::Push => {
                amp *= 0.84;
                zoom_amp *= 0.88;
                phi_amp *= 0.62;
            }
            Combo::Drop => {
                amp *= 0.96;
                zoom_amp *= 0.72;
                phi_amp *= 1.22;
            }
            Combo::Rebound => {
                amp *= 0.74;
                zoom_amp *= 0.62;
                phi_amp *= 0.78;
            }
            Combo::Accent => {
                amp *= 1.14;
                zoom_amp *= 1.08;
                roll_amp *= 1.35;
            }
        }
        // Live-preview tone damping from the original.
        let preview_tone =
            (strength * 0.54 + low * 0.22 + confidence * 0.18 + strength * 0.06).clamp(0.0, 1.0);
        amp *= 0.72 + preview_tone * 0.16;
        zoom_amp *= 0.62 + preview_tone * 0.18;
        phi_amp *= 0.70 + preview_tone * 0.12;
        roll_amp *= 0.54 + preview_tone * 0.16;
        release *= 1.08 + preview_tone * 0.08;
        let phase = now as f32 * 2.7 + slot as f32;
        self.events.push(BeatEvent {
            start: now,
            attack,
            hold,
            release,
            amp,
            zoom_amp,
            phi_amp,
            roll_amp,
            combo,
            phase,
        });
        if self.events.len() > 8 {
            let excess = self.events.len() - 8;
            self.events.drain(0..excess);
        }
    }

    /// Advances the envelopes and cinema dynamics; call once per frame.
    pub fn update(&mut self, dt: f32, now: f64, energy: f32, low: f32) {
        let dt = dt.clamp(0.0, 0.1);
        let frames = (dt * 60.0).clamp(0.0, 4.0);

        // --- cinema dynamics (updateCinemaDynamics, non-DJ) ---
        let e = energy.clamp(0.0, 1.0);
        let l = low.clamp(0.0, 1.0);
        let composite = (e * 0.62 + l * 0.38).clamp(0.0, 1.0);
        let follow = |cur: f32, next: f32, up: f32, down: f32| {
            cur + (next - cur) * if next > cur { up } else { down }
        };
        self.avg = follow(self.avg, composite, 0.010, 0.004);
        self.low_avg = follow(self.low_avg, l, 0.012, 0.005);
        self.peak = 0.30f32.max(self.peak * 0.9988).max(composite);
        let floor = (self.avg * 0.82).max(0.10);
        let span = (self.peak - floor).max(0.18);
        let mut lift = ((composite - floor) / span).clamp(0.0, 1.0);
        lift = ease(lift);
        let mut target = 0.42 + lift * 0.56 + ((l - self.low_avg) / 0.36).clamp(0.0, 1.0) * 0.12;
        if self.avg < 0.18 && l < 0.32 {
            target *= 0.78;
        }
        if e > 0.48 && l > 0.46 {
            target = target.max(0.92);
        }
        target = target.clamp(0.34, 1.08);
        self.scale = follow(self.scale, target, 0.045, 0.022);

        // --- envelope events -> punch + lead kicks ---
        let mut punch = 0.0f32;
        let (mut theta, mut phi, mut radius, mut roll) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut lead: Option<(BeatEvent, f32, f32)> = None;
        let mut i = 0;
        while i < self.events.len() {
            let ev = self.events[i];
            let local = (now - ev.start) as f32;
            let val = if local < 0.0 {
                0.0
            } else if local < ev.attack {
                ease(local / ev.attack)
            } else if local < ev.attack + ev.hold {
                1.0
            } else if local < ev.attack + ev.hold + ev.release {
                1.0 - ease((local - ev.attack - ev.hold) / ev.release)
            } else {
                self.events.remove(i);
                continue;
            };
            let ev_punch = val * ev.amp;
            punch = punch.max(ev_punch);
            if lead.map(|(_, p, _)| ev_punch > p).unwrap_or(true) {
                lead = Some((ev, ev_punch, val));
            }
            i += 1;
        }
        if let Some((ev, lead_punch, lead_val)) = lead {
            let sign = if ev.phase.sin() >= 0.0 { 1.0 } else { -1.0 };
            let snap_flick = 1.0 - ((lead_val - 0.25) / 0.75).clamp(0.0, 1.0);
            match ev.combo {
                Combo::Downbeat => {
                    radius = lead_punch * ev.zoom_amp;
                    phi = -lead_punch * 0.0032;
                }
                Combo::Push => {
                    radius = lead_punch * ev.zoom_amp * 0.72;
                    phi = -lead_punch * 0.0014;
                }
                Combo::Drop => {
                    radius = lead_punch * ev.zoom_amp * 0.46;
                    phi = lead_punch * ev.phi_amp * 0.92;
                }
                Combo::Rebound => {
                    radius = lead_punch * ev.zoom_amp * 0.30;
                    phi = -lead_punch * ev.phi_amp * 0.22;
                }
                Combo::Accent => {
                    radius = lead_punch * ev.zoom_amp * 0.90;
                    phi = -lead_punch * 0.0022;
                    roll = sign * lead_punch * ev.roll_amp * (0.45 + snap_flick * 0.30);
                }
            }
        }

        // Per-frame lerps converted to dt-stable form.
        let approach = |cur: f32, target: f32, up: f32, down: f32| {
            let k = if target.abs() > cur.abs() { up } else { down };
            cur + (target - cur) * (1.0 - (1.0 - k).powf(frames))
        };
        self.punch = approach(self.punch, punch, 0.72, 0.38);
        self.theta_kick = approach(self.theta_kick, theta, 0.70, 0.36);
        self.phi_kick = approach(self.phi_kick, phi, 0.70, 0.36);
        self.radius_kick = approach(self.radius_kick, radius, 0.72, 0.34);
        self.roll_kick = approach(self.roll_kick, roll, 0.72, 0.38);
        // Downbeat accent for the lyric sway: 0.15 s exponential release.
        self.downbeat *= (-dt / 0.15).exp();

        // Camera punch + FOV (applyFreeCameraToCamera / orbit path):
        // targetFOV = 45 - punch * 2.35 * cinemaShake, ease 0.24/0.12.
        let shake = self.shake.clamp(0.0, 1.8);
        let camera_punch = (self.cam_punch * 0.55)
            .max(self.punch * 0.54 + self.radius_kick * 0.16)
            * shake;
        let target_fov = (45.0 - camera_punch * 2.35).clamp(26.0, 72.0);
        let fov_k: f32 = if target_fov < self.fov { 0.24 } else { 0.12 };
        self.fov += (target_fov - self.fov) * (1.0 - (1.0 - fov_k).powf(frames));
        self.cam_punch = camera_punch * 0.86f32.powf(frames);
    }

    /// Applies the roll kick and FOV punch to the camera (the original does
    /// `camera.rotation.z += rollKick * shake` and eases `camera.fov`). The
    /// theta/phi/radius kicks are *not* applied here: they are composed into
    /// the cinema offset that the orbit camera lerps toward.
    pub fn apply_roll_fov(&self, cam: &mut OrbitCamera) {
        cam.roll += self.roll_kick * self.shake.clamp(0.0, 1.8);
        cam.fov_deg = self.fov;
    }

    /// Scales every live kick/punch down (original
    /// `dampCameraImpulseForRecenter`, used by the double-click recenter so
    /// the camera does not lurch against the return animation).
    pub fn damp_impulse(&mut self, strength: f32) {
        let k = strength.clamp(0.0, 1.0);
        self.theta_kick *= k;
        self.phi_kick *= k;
        self.radius_kick *= k;
        self.roll_kick *= k;
        self.punch *= k;
        self.cam_punch *= k;
    }

    pub fn camera_dynamics_scale(&self, extra: f32) -> f32 {
        (self.scale * extra).clamp(0.18, 1.18)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_gates_by_interval() {
        let mut cam = BeatCamera::default();
        cam.trigger(10.0, 0.6, 0.5, 0.3, 0.2, 0.8);
        assert_eq!(cam.events.len(), 1);
        cam.trigger(10.2, 0.6, 0.5, 0.3, 0.2, 0.8);
        assert_eq!(cam.events.len(), 1);
        cam.trigger(10.6, 0.6, 0.5, 0.3, 0.2, 0.8);
        assert_eq!(cam.events.len(), 2);
    }

    #[test]
    fn combo_cycles_and_accent() {
        let mut cam = BeatCamera::default();
        cam.trigger(0.0, 0.6, 0.5, 0.3, 0.2, 0.8);
        assert_eq!(cam.events[0].combo, Combo::Downbeat);
        cam.trigger(1.0, 0.6, 0.5, 0.3, 0.2, 0.8);
        assert_eq!(cam.events[1].combo, Combo::Push);
        cam.trigger(2.0, 0.95, 0.5, 0.3, 0.2, 0.8);
        assert_eq!(cam.events[2].combo, Combo::Accent);
    }

    #[test]
    fn envelope_rises_and_releases() {
        let mut cam = BeatCamera::default();
        cam.trigger(0.0, 0.9, 0.8, 0.2, 0.1, 0.9);
        // During attack the punch is climbing.
        cam.update(1.0 / 60.0, 0.005, 0.5, 0.5);
        let early = cam.punch;
        cam.update(1.0 / 60.0, 0.02, 0.5, 0.5);
        let mid = cam.punch;
        assert!(mid > early);
        // Far past release the event is gone and the punch decays.
        for _ in 0..240 {
            cam.update(1.0 / 60.0, 1.0, 0.0, 0.0);
        }
        assert!(cam.punch < 0.05);
    }

    #[test]
    fn fov_follows_punch() {
        let mut cam = BeatCamera::default();
        assert!((cam.fov - 45.0).abs() < 1e-6);
        cam.trigger(0.0, 1.0, 0.9, 0.2, 0.1, 0.9);
        for i in 0..12 {
            cam.update(1.0 / 60.0, i as f64 / 60.0, 0.6, 0.6);
        }
        assert!(cam.fov < 45.0, "fov={}", cam.fov);
    }
}
