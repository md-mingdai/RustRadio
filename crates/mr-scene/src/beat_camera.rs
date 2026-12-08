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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeatSource {
    /// Scheduled from the cached beat map (`source === 'map'`).
    Map,
    /// Scheduled from the DJ low-only map.
    DjMap,
    /// Realtime sonic monitor.
    Live,
    /// A live hit merged into a nearby pending map event.
    Hybrid,
}

#[derive(Clone, Copy, Debug)]
struct BeatEvent {
    start: f64,
    /// The event's own beat time (live: `now`; map: the scheduled time).
    hit: f64,
    attack: f32,
    hold: f32,
    release: f32,
    amp: f32,
    zoom_amp: f32,
    theta_amp: f32,
    phi_amp: f32,
    roll_amp: f32,
    combo: Combo,
    phase: f32,
    low: f32,
    body: f32,
    snap: f32,
    mass: f32,
    mode: u8, // 0 deep / 1 body / 2 snap
    dj: bool,
    source: BeatSource,
}

/// One offline beat handed to the camera scheduler (converted from the
/// cached map; mirrors the runtime's beat object).
#[derive(Clone, Copy, Debug, Default)]
pub struct BeatInput {
    pub time: f64,
    pub strength: f32,
    pub confidence: f32,
    pub impact: f32,
    pub low: f32,
    pub body: f32,
    pub snap: f32,
    pub mass: f32,
    pub sharpness: f32,
    /// Combo index / name: 0 '', 1 downbeat, 2 push, 3 drop, 4 rebound, 5 accent.
    pub combo: u8,
    pub primary: bool,
    pub dj: bool,
    pub step: f64,
}

fn combo_of(idx: u8) -> Option<Combo> {
    match idx {
        1 => Some(Combo::Downbeat),
        2 => Some(Combo::Push),
        3 => Some(Combo::Drop),
        4 => Some(Combo::Rebound),
        5 => Some(Combo::Accent),
        _ => None,
    }
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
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
    /// Map scheduling intervals (`beatCam.minInterval` / DJ gap).
    last_map_at: f64,
    /// Realtime scheduling interval guard.
    last_live_at: f64,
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
            last_map_at: -10.0,
            last_live_at: -10.0,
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
            hit: now,
            attack,
            hold,
            release,
            amp,
            zoom_amp,
            theta_amp: 0.0,
            phi_amp,
            roll_amp,
            combo,
            phase,
            low,
            body,
            snap,
            mass,
            mode: mode as u8,
            dj: false,
            source: BeatSource::Live,
        });
        if self.events.len() > 8 {
            let excess = self.events.len() - 8;
            self.events.drain(0..excess);
        }
    }

    /// Schedules one cached-map beat (`scheduleBeatCamera`, source 'map').
    /// Returns whether an event was actually queued.
    pub fn schedule_map_beat(&mut self, beat: &BeatInput, track_scale: f32) -> bool {
        if !beat.primary {
            return false;
        }
        let strength = beat.strength.clamp(0.0, 1.0);
        let impact = beat.impact.clamp(0.0, 1.0);
        if impact < 0.18 && strength < 0.56 {
            return false;
        }
        if beat.confidence < 0.30 && strength < 0.68 {
            return false;
        }
        if track_scale < 0.58 && strength < 0.72 && impact < 0.46 {
            return false;
        }
        let (low_raw, body_raw, snap_raw) = (
            beat.low.max(0.0),
            beat.body.max(0.0),
            beat.snap.max(0.0),
        );
        let tone_sum = (low_raw + body_raw + snap_raw).max(0.001);
        let low_tone = low_raw / tone_sum;
        let body_tone = body_raw / tone_sum;
        let snap_tone = snap_raw / tone_sum;
        let mode: u8 = if snap_tone > 0.42 && snap_tone > low_tone * 1.18 && snap_tone > body_tone * 1.08 {
            2
        } else if body_tone > 0.46 && body_tone > low_tone * 1.12 {
            1
        } else {
            0
        };
        let mass = if beat.mass > 0.0 {
            beat.mass
        } else {
            low_tone * 0.72 + body_tone * 0.36 + strength * 0.20
        };
        let sharpness = if beat.sharpness > 0.0 {
            beat.sharpness
        } else {
            snap_tone
        };
        let mut amp = (0.15
            + strength * 0.34
            + beat.confidence * 0.06
            + mass * 0.13
            + snap_tone * 0.04)
            .clamp(0.18, 0.72);
        amp *= 0.68 + impact * 0.46;
        if mode == 0 {
            amp = (amp * 1.12).min(0.62);
        }
        let dyn_scale = self.camera_dynamics_scale(0.92 + impact * 0.12 + mass * 0.08);
        amp *= dyn_scale;
        let attack = (self.attack * (1.18 - sharpness * 0.55)).clamp(0.014, 0.038);
        let hold = (self.hold * (0.62 + low_tone * 0.55 + body_tone * 0.25)).clamp(0.014, 0.052);
        let release = (self.release
            * (0.76 + mass * 0.56 + body_tone * 0.18 - sharpness * 0.18))
            .clamp(0.110, 0.255);
        let mut zoom_amp = 0.070 + mass * 0.190 + if mode == 0 { 0.095 } else { 0.018 }
            + strength * 0.045;
        let theta_amp = 0.00035;
        let mut phi_amp = 0.002
            + match mode {
                1 => 0.012,
                2 => 0.005,
                _ => 0.002,
            };
        let mut roll_amp = if mode == 2 {
            0.003 + snap_tone * 0.004
        } else {
            0.0008
        };
        zoom_amp *= 0.76 + dyn_scale * 0.28;
        phi_amp *= 0.82 + dyn_scale * 0.20;
        roll_amp *= 0.78 + dyn_scale * 0.24;
        match combo_of(beat.combo) {
            Some(Combo::Downbeat) => {
                amp *= 1.10;
                zoom_amp *= 1.18;
                phi_amp *= 0.72;
                self.downbeat = 1.0;
            }
            Some(Combo::Push) => {
                amp *= 0.84;
                zoom_amp *= 0.88;
                phi_amp *= 0.62;
            }
            Some(Combo::Drop) => {
                amp *= 0.96;
                zoom_amp *= 0.72;
                phi_amp *= 1.22;
            }
            Some(Combo::Rebound) => {
                amp *= 0.74;
                zoom_amp *= 0.62;
                phi_amp *= 0.78;
            }
            Some(Combo::Accent) => {
                amp *= 1.14;
                zoom_amp *= 1.08;
                roll_amp *= 1.35;
            }
            None => {}
        }
        let gap = if beat.primary { 0.410 } else { 0.500 };
        if beat.time - self.last_map_at < gap && strength < 0.88 {
            return false;
        }
        self.last_map_at = beat.time;
        amp = amp.clamp(0.08, 0.68);
        let idx = (beat.time * 2.7).floor() as i64;
        let combo = combo_of(beat.combo).unwrap_or_else(|| match idx.unsigned_abs() % 4 {
            0 => Combo::Downbeat,
            1 => Combo::Push,
            2 => Combo::Drop,
            _ => Combo::Rebound,
        });
        let phase = idx as f32 * 2.399_963 + (snap_tone - low_tone) * 1.4;
        self.events.push(BeatEvent {
            start: beat.time - attack as f64,
            hit: beat.time,
            attack,
            hold,
            release,
            amp,
            zoom_amp,
            theta_amp,
            phi_amp,
            roll_amp,
            combo,
            phase,
            low: low_tone,
            body: body_tone,
            snap: snap_tone,
            mass,
            mode,
            dj: false,
            source: BeatSource::Map,
        });
        let _ = theta_amp;
        if self.events.len() > 8 {
            let excess = self.events.len() - 8;
            self.events.drain(0..excess);
        }
        true
    }

    /// Schedules one DJ low-only map beat (`scheduleBeatCamera`, source
    /// 'djmap') including the offline-map gain stages.
    pub fn schedule_dj_map_beat(
        &mut self,
        beat: &BeatInput,
        track_scale: f32,
        section_low: f32,
        section_energy: f32,
    ) -> bool {
        let strength = beat.strength.clamp(0.0, 1.0);
        let impact = beat.impact.clamp(0.0, 1.0);
        if track_scale < 0.58 && strength < 0.72 && impact < 0.46 {
            return false;
        }
        let raw_low = beat.low.max(0.0);
        let raw_body = beat.body.max(0.0);
        let raw_snap = beat.snap.max(0.0);
        let low_drive = ((raw_low - 0.42) / 0.54).clamp(0.0, 1.0);
        let body_drive = ((raw_body - 0.24) / 0.58).clamp(0.0, 1.0);
        let snap_drive = ((raw_snap - 0.30) / 0.60).clamp(0.0, 1.0);
        let mode: u8 = if raw_snap > 0.58 && raw_snap > raw_low * 0.86 && raw_snap > raw_body * 1.08 {
            2
        } else if raw_body > 0.36 && raw_body > raw_low * 0.56 {
            1
        } else {
            0
        };
        let mut amp = match mode {
            2 => 0.08 + strength * 0.11 + snap_drive * 0.13,
            1 => 0.12 + strength * 0.15 + body_drive * 0.18 + low_drive * 0.06,
            _ => 0.16 + strength * 0.20 + low_drive * 0.25 + beat.confidence * 0.05,
        };
        let mass = beat.mass.clamp(0.0, 1.0);
        let dyn_scale = self
            .camera_dynamics_scale(0.92 + impact * 0.12 + mass * 0.08)
            .clamp(0.72, 1.16);
        amp *= dyn_scale;
        let mut attack = match mode {
            2 => 0.010,
            1 => 0.015,
            _ => 0.017,
        };
        let hold = if mode == 0 {
            0.038 + raw_low * 0.014
        } else if mode == 1 {
            0.026
        } else {
            0.014
        };
        let mut release = if mode == 0 {
            0.178 + mass * 0.040
        } else if mode == 1 {
            0.140
        } else {
            0.104
        };
        let mut zoom_base = match mode {
            2 => 0.026 + low_drive * 0.024,
            1 => 0.052 + low_drive * 0.052,
            _ => 0.115 + low_drive * 0.170 + strength * 0.036,
        };
        let mut phi_amp = match mode {
            2 => 0.0024 + body_drive * 0.0040,
            1 => 0.0075 + body_drive * 0.018,
            _ => 0.0016 + body_drive * 0.0022,
        };
        let mut theta_amp = match mode {
            2 => 0.0009 + snap_drive * 0.0018,
            1 => 0.0018 + body_drive * 0.0046,
            _ => 0.0006 + body_drive * 0.0012,
        };
        let mut roll_amp = match mode {
            2 => 0.0048 + snap_drive * 0.0095,
            1 => 0.0014 + snap_drive * 0.0022,
            _ => 0.0006 + snap_drive * 0.0016,
        };
        // Combo multipliers (DJ table).
        let combo = combo_of(beat.combo).or_else(|| {
            let idx = (beat.time * 2.7).floor() as i64;
            Some(match idx.unsigned_abs() % 4 {
                0 => Combo::Downbeat,
                1 => Combo::Push,
                2 => Combo::Drop,
                _ => Combo::Rebound,
            })
        });
        if let Some(combo) = combo {
            match combo {
                Combo::Downbeat => {
                    amp *= 1.12;
                    zoom_base *= if mode == 0 { 1.28 } else { 1.06 };
                    phi_amp *= 0.76;
                    self.downbeat = 1.0;
                }
                Combo::Push => {
                    amp *= if mode == 0 { 0.76 } else { 0.68 };
                    zoom_base *= 0.62;
                    theta_amp *= 1.15;
                }
                Combo::Drop => {
                    amp *= 0.82;
                    zoom_base *= 0.50;
                    phi_amp *= 1.38;
                }
                Combo::Rebound => {
                    amp *= 0.62;
                    zoom_base *= 0.40;
                    phi_amp *= 0.70;
                }
                Combo::Accent => {
                    amp *= if mode == 2 { 0.78 } else { 0.94 };
                    zoom_base *= if mode == 2 { 0.42 } else { 0.78 };
                    roll_amp *= 1.58;
                }
            }
        }
        // Offline DJ-map gain stages.
        let contrast = ((impact - 0.16) / 0.72).clamp(0.0, 1.0).powf(1.06);
        let drive = 0.72 + contrast * 0.94 + strength.powf(1.22) * 0.14;
        let section_low_gate = ((section_low - 0.030) / 0.32).clamp(0.0, 1.0);
        let section_energy_gate = ((section_energy - 0.045) / 0.40).clamp(0.0, 1.0);
        let live_section_gate =
            (section_low_gate * 0.58 + section_energy_gate * 0.34).max(impact * 0.82);
        let weak_section = 0.54 + live_section_gate.clamp(0.0, 1.0).powf(0.78) * 0.46;
        let combo_drive = match combo {
            Some(Combo::Downbeat) => 0.96 + contrast * 0.38,
            Some(Combo::Drop) => 0.80 + contrast * 0.26,
            Some(Combo::Accent) => 0.74 + contrast * 0.30,
            Some(Combo::Push) => 0.68 + contrast * 0.16,
            Some(Combo::Rebound) => 0.52 + contrast * 0.12,
            None => 1.0,
        };
        match mode {
            0 => {
                amp *= drive * combo_drive * 1.38;
                zoom_base *= 1.14 + contrast * 0.68 + low_drive * 0.20;
                phi_amp *= 0.72 + contrast * 0.22;
                theta_amp *= 0.72 + contrast * 0.20;
                release *= 0.98 + contrast * 0.20;
            }
            1 => {
                amp *= drive * combo_drive * 1.24;
                zoom_base *= 0.90 + contrast * 0.32;
                phi_amp *= 1.00 + contrast * 0.42 + body_drive * 0.18;
                theta_amp *= 0.98 + contrast * 0.36 + body_drive * 0.14;
                release *= 0.96 + contrast * 0.12;
            }
            _ => {
                amp *= drive * combo_drive * 0.94;
                zoom_base *= 0.52 + contrast * 0.24;
                phi_amp *= 0.84 + contrast * 0.28;
                theta_amp *= 0.86 + contrast * 0.30;
                roll_amp *= 1.02 + contrast * 0.76 + snap_drive * 0.22;
                attack *= 0.92;
                release *= 0.78 + contrast * 0.14;
            }
        }
        match combo {
            Some(Combo::Downbeat) => {
                zoom_base *= if mode == 0 {
                    1.04 + contrast * 0.18
                } else {
                    0.96 + contrast * 0.12
                };
            }
            Some(Combo::Drop) => phi_amp *= 0.96 + contrast * 0.28,
            Some(Combo::Accent) => {
                roll_amp *= 1.02 + contrast * 0.34;
                zoom_base *= 0.72 + contrast * 0.20;
            }
            _ => {}
        }
        let peak_tame = ((impact - 0.76) / 0.24).clamp(0.0, 1.0).powf(1.35);
        let downbeat_tame = if combo == Some(Combo::Downbeat) { 1.0 } else { 0.58 };
        amp *= 1.0 - peak_tame * (0.070 + downbeat_tame * 0.050);
        zoom_base *= 1.0 - peak_tame * (0.060 + downbeat_tame * 0.050);
        phi_amp *= 1.0 - peak_tame * 0.035;
        release *= 1.0 - peak_tame * 0.045;
        if impact < 0.12 && live_section_gate < 0.18 {
            let soft = (weak_section * (0.72 + impact * 1.10)).min(1.0);
            amp *= soft;
            zoom_base *= 0.58 + soft * 0.34;
            phi_amp *= 0.62 + soft * 0.30;
            theta_amp *= 0.62 + soft * 0.28;
            roll_amp *= 0.66 + soft * 0.24;
            release *= 0.86 + soft * 0.16;
        }
        // Compression + clamps.
        let mut zoom_amp = zoom_base;
        if amp > 0.74 {
            amp = 0.74 + (amp - 0.74) * 0.56;
        }
        if zoom_amp > 0.30 {
            zoom_amp = 0.30 + (zoom_amp - 0.30) * 0.52;
        }
        amp = amp.clamp(0.018, 0.92);
        let gap = (beat.step * 0.52).clamp(0.255, 0.470);
        if beat.time - self.last_map_at < gap && strength < 0.86 {
            return false;
        }
        self.last_map_at = beat.time;
        let idx = (beat.time * 2.7).floor() as i64;
        let phase = idx as f32 * 2.399_963 + (raw_snap - raw_low) * 1.4;
        self.events.push(BeatEvent {
            start: beat.time - attack as f64,
            hit: beat.time,
            attack,
            hold,
            release,
            amp,
            zoom_amp,
            theta_amp,
            phi_amp,
            roll_amp,
            combo: combo.unwrap_or(Combo::Downbeat),
            phase,
            low: raw_low,
            body: raw_body,
            snap: raw_snap,
            mass,
            mode,
            dj: true,
            source: BeatSource::DjMap,
        });
        if self.events.len() > 12 {
            let excess = self.events.len() - 12;
            self.events.drain(0..excess);
        }
        true
    }

    /// Schedules a realtime sonic-monitor hit (`source === 'live'`), merging
    /// into a pending map event inside `realtimeMergeWindow` when possible.
    pub fn schedule_live_beat(
        &mut self,
        beat: &BeatInput,
        now: f64,
        track_scale: f32,
        preview: bool,
        dj: bool,
    ) -> bool {
        let strength = beat.strength.clamp(0.0, 1.0);
        let impact = beat.impact.clamp(0.0, 1.0);
        if track_scale < 0.50 && strength < if dj { 0.58 } else { 0.84 } && impact < if dj { 0.42 } else { 0.56 } {
            return false;
        }
        let interval = if dj {
            (self.tempo_interval_hint() * 0.54).clamp(0.255, 0.430)
        } else {
            (0.460f32 * 0.72).max(0.255)
        };
        if now - self.last_live_at < interval as f64 && strength < if dj { 0.66 } else { 0.68 } {
            return false;
        }
        self.last_live_at = now;
        let low = beat.low.max(0.0);
        let body = beat.body.max(0.0);
        let snap = beat.snap.max(0.0);
        let tone_sum = (low + body + snap).max(0.001);
        let low_tone = low / tone_sum;
        let body_tone = body / tone_sum;
        let snap_tone = snap / tone_sum;
        let mode: u8 = if snap_tone > 0.42 && snap_tone > low_tone * 1.18 && snap_tone > body_tone * 1.08 {
            2
        } else if body_tone > 0.46 && body_tone > low_tone * 1.12 {
            1
        } else {
            0
        };
        let mass = low_tone * 0.72 + body_tone * 0.36 + strength * 0.20;
        let mut amp = (0.15
            + strength * 0.34
            + beat.confidence * 0.06
            + mass * 0.13
            + snap_tone * 0.04)
            .clamp(0.18, 0.72);
        if mode == 0 {
            amp = (amp * 1.12).min(0.62);
        }
        amp *= if preview { 0.78 } else { 0.92 };
        let dyn_scale = self.camera_dynamics_scale(0.92 + impact * 0.12 + mass * 0.08);
        amp *= dyn_scale;
        let attack = (self.attack * (1.18 - snap_tone * 0.55)).clamp(0.014, 0.038);
        let hold = (self.hold * (0.62 + low_tone * 0.55 + body_tone * 0.25)).clamp(0.014, 0.052);
        let mut release = (self.release
            * (0.76 + mass * 0.56 + body_tone * 0.18 - snap_tone * 0.18))
            .clamp(0.110, 0.255);
        let mut zoom_amp = 0.070 + mass * 0.190 + if mode == 0 { 0.095 } else { 0.018 }
            + strength * 0.045;
        let mut theta_amp = 0.00035;
        let mut phi_amp = 0.002
            + match mode {
                1 => 0.012,
                2 => 0.005,
                _ => 0.002,
            };
        let mut roll_amp = if mode == 2 {
            0.003 + snap_tone * 0.004
        } else {
            0.0008
        };
        zoom_amp *= 0.76 + dyn_scale * 0.28;
        phi_amp *= 0.82 + dyn_scale * 0.20;
        roll_amp *= 0.78 + dyn_scale * 0.24;
        let combo = combo_of(beat.combo);
        if let Some(combo) = combo {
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
        }
        // Live preview tone damping.
        let preview_tone = (impact * 0.54
            + low * 0.22
            + beat.confidence * 0.18
            + strength * 0.06)
            .clamp(0.0, 1.0);
        amp *= 0.72 + preview_tone * 0.16;
        zoom_amp *= 0.62 + preview_tone * 0.18;
        phi_amp *= 0.70 + preview_tone * 0.12;
        theta_amp *= 0.70 + preview_tone * 0.12;
        roll_amp *= 0.54 + preview_tone * 0.16;
        release *= 1.08 + preview_tone * 0.08;
        // Merge into a nearby pending map event (realtimeMergeWindow .135).
        let mut merged = false;
        for ev in self.events.iter_mut() {
            if matches!(ev.source, BeatSource::Map | BeatSource::DjMap)
                && (ev.hit - now).abs() <= 0.135
            {
                ev.amp = ev.amp.max(amp).min(0.62);
                ev.zoom_amp = ev.zoom_amp.max(zoom_amp);
                ev.phi_amp = ev.phi_amp.max(phi_amp);
                ev.roll_amp = ev.roll_amp.max(roll_amp);
                ev.low = ev.low.max(low_tone);
                ev.body = ev.body.max(body_tone);
                ev.snap = ev.snap.max(snap_tone);
                ev.source = BeatSource::Hybrid;
                merged = true;
                break;
            }
        }
        if merged {
            return true;
        }
        // Otherwise drop pending map events within .135 after this hit.
        self.events.retain(|ev| {
            !(matches!(ev.source, BeatSource::Map | BeatSource::DjMap) && (ev.hit - now).abs() <= 0.135)
        });
        amp = amp.clamp(0.08, 0.68);
        let idx = (now * 2.7).floor() as i64;
        let phase = idx as f32 * 2.399_963 + (snap_tone - low_tone) * 1.4;
        self.events.push(BeatEvent {
            start: now - attack as f64 * 0.42,
            hit: now,
            attack,
            hold,
            release,
            amp,
            zoom_amp,
            theta_amp,
            phi_amp,
            roll_amp,
            combo: combo.unwrap_or(Combo::Downbeat),
            phase,
            low: low_tone,
            body: body_tone,
            snap: snap_tone,
            mass,
            mode,
            dj,
            source: BeatSource::Live,
        });
        if self.events.len() > 8 {
            let excess = self.events.len() - 8;
            self.events.drain(0..excess);
        }
        true
    }

    fn tempo_interval_hint(&self) -> f32 {
        // The live path uses the tempo gap from the realtime tracker; the
        // default matches its initial value.
        0.0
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
        let dj_events = self.events.iter().any(|e| e.dj);
        if let Some((ev, lead_punch, lead_val)) = lead {
            let sign = if ev.phase.sin() >= 0.0 { 1.0 } else { -1.0 };
            let snap_flick = 1.0 - ((lead_val - 0.25) / 0.75).clamp(0.0, 1.0);
            match ev.combo {
                Combo::Downbeat => {
                    radius = lead_punch * ev.zoom_amp * if ev.dj { 1.06 } else { 1.0 };
                    phi = -lead_punch * 0.0032;
                }
                Combo::Push => {
                    radius = lead_punch * ev.zoom_amp * 0.72;
                    phi = -lead_punch * 0.0014;
                }
                Combo::Drop => {
                    radius = lead_punch * ev.zoom_amp * 0.46;
                    phi = lead_punch * ev.phi_amp * 0.92 * if ev.dj { 1.18 } else { 1.0 };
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
            if ev.dj {
                theta = sign * lead_punch * ev.theta_amp * (0.70 + ev.body * 0.65 + ev.snap * 0.35);
                roll = sign * lead_punch * ev.roll_amp * (0.52 + snap_flick * 0.34);
                if matches!(ev.combo, Combo::Downbeat | Combo::Accent) {
                    roll = roll.max(sign * lead_punch * ev.roll_amp * (0.52 + snap_flick * 0.34));
                }
                punch = (punch * (1.04 + ev.mass * 0.10)).min(0.90);
            }
        }

        // Per-frame lerps converted to dt-stable form.
        let approach = |cur: f32, target: f32, up: f32, down: f32| {
            let k = if target.abs() > cur.abs() { up } else { down };
            cur + (target - cur) * (1.0 - (1.0 - k).powf(frames))
        };
        if dj_events {
            self.punch = approach(self.punch, punch, 0.82, 0.44);
            self.theta_kick = approach(self.theta_kick, theta, 0.80, 0.42);
            self.phi_kick = approach(self.phi_kick, phi, 0.80, 0.42);
            self.radius_kick = approach(self.radius_kick, radius, 0.82, 0.40);
            self.roll_kick = approach(self.roll_kick, roll, 0.82, 0.44);
        } else {
            self.punch = approach(self.punch, punch, 0.72, 0.38);
            self.theta_kick = approach(self.theta_kick, theta, 0.70, 0.36);
            self.phi_kick = approach(self.phi_kick, phi, 0.70, 0.36);
            self.radius_kick = approach(self.radius_kick, radius, 0.72, 0.34);
            self.roll_kick = approach(self.roll_kick, roll, 0.72, 0.38);
        }
        // Downbeat accent for the lyric sway: 0.15 s exponential release.
        self.downbeat *= (-dt / 0.15).exp();

        // Camera punch + FOV (applyFreeCameraToCamera / orbit path):
        // targetFOV = 45 - punch * 2.35 * cinemaShake, ease 0.24/0.12.
        let shake = self.shake.clamp(0.0, 1.8);
        let camera_punch = (self.cam_punch * 0.55)
            .max(self.punch * 0.54 + self.radius_kick * 0.16)
            * shake;
        let fov_factor = if dj_events { 2.62 } else { 2.35 };
        let target_fov = (45.0 - camera_punch * fov_factor).clamp(26.0, 72.0);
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
