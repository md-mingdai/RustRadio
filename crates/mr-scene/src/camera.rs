//! Camera rigs ported from the original Mineradio JS.
//!
//! M1 implements the orbit composition (user orbit + cinema offsets) which is
//! the base for the beat camera, the focus/cinema targets, the free camera and
//! the skull camera. Constants are kept in sync with
//! `public/js/modules/01-scene/01-orbit-free-camera.js` and
//! `03-focus-cinema-camera.js`.

use glam::{Mat4, Vec3};

pub const BASE_FOV: f32 = 45.0;
pub const MIN_PHI: f32 = -std::f32::consts::PI * 0.45;
pub const MAX_PHI: f32 = std::f32::consts::PI * 0.45;
pub const MIN_RADIUS: f32 = 2.4;
pub const MAX_RADIUS: f32 = 14.0;

#[derive(Clone, Copy, Debug)]
pub struct OrbitCamera {
    pub theta: f32,
    pub phi: f32,
    pub radius: f32,
    pub look_at: Vec3,
    pub fov_deg: f32,
    pub roll: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            theta: 0.0,
            phi: 0.08,
            radius: 6.6,
            look_at: Vec3::ZERO,
            fov_deg: BASE_FOV,
            roll: 0.0,
        }
    }
}

impl OrbitCamera {
    pub fn position(&self) -> Vec3 {
        let phi = self.phi.clamp(MIN_PHI, MAX_PHI);
        let radius = self.radius.clamp(MIN_RADIUS, MAX_RADIUS);
        self.look_at
            + Vec3::new(
                radius * phi.cos() * self.theta.sin(),
                radius * phi.sin(),
                radius * phi.cos() * self.theta.cos(),
            )
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let eye = self.position();
        let view = glam::camera::rh::view::look_at_mat4(eye, self.look_at, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(
            self.fov_deg.clamp(1.0, 179.0).to_radians(),
            aspect.max(0.01),
            0.1,
            100.0,
        );
        let roll = Mat4::from_rotation_z(self.roll);
        proj * roll * view
    }

    /// Eased follow used by the focus/cinema camera. The two rates mirror the
    /// original `focusEase`/`radiusEase` split (default 0.10/0.07, focus
    /// 0.16/0.12).
    pub fn ease_towards(&mut self, target: OrbitCamera, focus_ease: f32, radius_ease: f32) {
        self.theta += (target.theta - self.theta) * focus_ease;
        self.phi = (self.phi + (target.phi - self.phi) * focus_ease).clamp(MIN_PHI, MAX_PHI);
        self.radius = (self.radius + (target.radius - self.radius) * radius_ease)
            .clamp(MIN_RADIUS, MAX_RADIUS);
        self.look_at += (target.look_at - self.look_at) * focus_ease;
        self.fov_deg += (target.fov_deg - self.fov_deg) * 0.18;
        self.roll += (target.roll - self.roll) * 0.18;
    }
}

/// Ray-casts the pointer (NDC in -1..1, +y up) into the cover-particle
/// cloud's local plane, a port of `particleLocalPointFromNdc`
/// (`02-visual/00-pointer-cover-particles.js`). The cloud sits at the world
/// origin and is spun by `particle_rot` (Three.js Euler XYZ: Rx * Ry), so the
/// hit is transformed back through the inverse rotation. `None` means the
/// pointer missed the plane (or the plane is nearly edge-on, |dot| < 0.16).
pub fn particle_pointer_local(
    camera: &OrbitCamera,
    aspect: f32,
    particle_rot: [f32; 2],
    ndc: [f32; 2],
) -> Option<[f32; 2]> {
    let inv = camera.view_proj(aspect).inverse();
    let unproject = |z: f32| {
        let v = inv * glam::Vec4::new(ndc[0], ndc[1], z, 1.0);
        v.truncate() / v.w
    };
    let near = unproject(0.0);
    let far = unproject(1.0);
    let dir = (far - near).normalize_or_zero();
    if dir.length_squared() < 1e-6 {
        return None;
    }
    let rot = glam::Mat3::from_rotation_x(particle_rot[0])
        * glam::Mat3::from_rotation_y(particle_rot[1]);
    let normal = rot * glam::Vec3::Z;
    let denom = normal.dot(dir);
    if denom.abs() < 0.16 {
        return None;
    }
    let t = -normal.dot(near) / denom;
    if t <= 0.0 {
        return None;
    }
    let local = rot.transpose() * (near + dir * t);
    if local.x.abs() < 8.5 && local.y.abs() < 8.5 {
        Some([local.x, local.y])
    } else {
        None
    }
}

/// Preset orbit baselines from the original (`presetOrbitBaseline`).
pub fn preset_orbit_baseline(preset: u32) -> Option<(f32, f32, f32)> {
    match preset {
        0 => Some((0.0, 0.08, 6.6)),
        1 => Some((0.0, 0.03, 6.2)),
        2 => Some((0.0, 0.15, 7.0)),
        3 => Some((0.0, 0.05, 8.0)),
        4 => Some((0.0, 0.04, 6.5)),
        6 => Some((0.18, 0.10, 7.4)),
        7 => Some((0.0, 0.18, 8.4)),
        9 => Some((-0.08, 0.12, 7.4)),
        10 => Some((0.0, 0.02, 7.15)),
        11 => Some((0.10, 0.11, 7.0)),
        12 => Some((-0.12, 0.18, 7.35)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_camera_matches_original() {
        let cam = OrbitCamera::default();
        let p = cam.position();
        assert!((p.z - 6.6 * 0.08f32.cos()).abs() < 1e-4);
        assert!((p.y - 6.6 * 0.08f32.sin()).abs() < 1e-4);
        assert!(p.x.abs() < 1e-5);
    }

    #[test]
    fn radii_are_clamped() {
        let mut cam = OrbitCamera {
            radius: 100.0,
            ..Default::default()
        };
        let p = cam.position();
        assert!(p.length() <= MAX_RADIUS + 1e-3);
        cam.radius = 0.0;
        let p = cam.position();
        assert!(p.length() >= MIN_RADIUS - 1e-3);
    }
}
