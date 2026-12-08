//! 3D playlist shelf stage.
//!
//! Port of `public/js/modules/04-shelf`: the shelf is a stack of textured
//! planes living in the same WebGL scene as the cover particles (renderOrder
//! 60+), not a DOM overlay. Each card / detail panel / detail row is a CPU
//! canvas ([`ShelfCanvas`], the analogue of the original CanvasTexture) drawn
//! onto a quad in world space with a per-quad opacity, then sorted by the
//! original render order and composited inside the scene pass.
//!
//! The app owns the layout state (which card is centred, hover, detail rows)
//! and hands the scene a [`ShelfFrame`] every frame; textures only upload when
//! their revision changes.

use std::collections::HashMap;
use std::sync::Arc;

use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt as _;
use glam::{Mat4, Quat, Vec3};

use crate::text::{AlphaCanvas, TextRaster};
use crate::{DEPTH_FORMAT, SCENE_FORMAT};

/// Max quads per frame (11 visible cards + detail panel + rows).
const MAX_QUADS: usize = 64;
/// wgpu's minimum dynamic-offset alignment.
const QUAD_SLOT: usize = 256;

/// One RGBA canvas uploaded as a sampled texture.
#[derive(Clone)]
pub struct ShelfTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Monotonic revision; the stage re-uploads only when it changes.
    pub rev: u64,
}

impl ShelfTexture {
    pub fn to_arc(self) -> Arc<ShelfTexture> {
        Arc::new(self)
    }
}

/// One textured plane in the shelf group.
#[derive(Clone)]
pub struct ShelfQuad {
    pub tex: Arc<ShelfTexture>,
    /// World-space centre.
    pub center: [f32; 3],
    /// World-space width / height.
    pub size: [f32; 2],
    /// Yaw (Y), pitch (X) and roll (Z) in radians.
    pub rot: [f32; 3],
    pub opacity: f32,
    /// Painter's order (original renderOrder; higher draws on top).
    pub order: f32,
    /// Colour scalar (`material.color.setScalar`): the detail view dims the
    /// cards to 0.42 / 0.25 (`01-manager-core.js:494-504`).
    pub dim: f32,
    /// The quad lives in the detail group's local space
    /// (`03-content-list-manager.js`: panel at (-0.02, 0, 0.20), rows on a
    /// 0.42 step inside the tilted group).
    pub in_detail: bool,
}

/// A shelf sub-group transform (the detail panel's tilted group).
#[derive(Clone, Copy, Debug)]
pub struct ShelfGroup {
    pub center: [f32; 3],
    pub rot: [f32; 2],
    pub scale: f32,
}

impl Default for ShelfGroup {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0, 0.0],
            rot: [0.0, 0.0],
            scale: 1.0,
        }
    }
}

impl ShelfGroup {
    fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            Vec3::splat(self.scale.max(0.0001)),
            Quat::from_rotation_y(self.rot[0]) * Quat::from_rotation_x(self.rot[1]),
            Vec3::from(self.center),
        )
    }
}

/// Everything the shelf stage needs for one frame.
#[derive(Clone, Default)]
pub struct ShelfFrame {
    /// Whole-shelf fade (summon / dismiss).
    pub visible: f32,
    /// Group rotation copied from the particle world quaternion
    /// (Euler XYZ like the original lyrist/shelf group).
    pub rot: [f32; 2],
    pub quads: Vec<ShelfQuad>,
    /// Tilted detail group wrapping the panel and its rows.
    pub detail_group: Option<ShelfGroup>,
}

impl ShelfFrame {
    pub fn is_empty(&self) -> bool {
        self.visible <= 0.001 || self.quads.is_empty()
    }
}

// ---------------------------------------------------------------------------
// CPU canvas
// ---------------------------------------------------------------------------

/// Straight-alpha RGBA canvas with the small set of primitives the shelf
/// canvases need (rounded glass fills, gradients, glow, text, cover blits).
pub struct ShelfCanvas {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<f32>,
    raster: TextRaster,
}

fn round_rect_sdf(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = ((x1 - x0) * 0.5 - r).max(0.0);
    let hy = ((y1 - y0) * 0.5 - r).max(0.0);
    let dx = (x - cx).abs() - hx;
    let dy = (y - cy).abs() - hy;
    let ax = dx.max(0.0);
    let ay = dy.max(0.0);
    (ax * ax + ay * ay).sqrt() + dx.max(dy).min(0.0) - r
}

impl ShelfCanvas {
    pub fn new(width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self {
            width,
            height,
            rgba: vec![0.0; (width * height * 4) as usize],
            raster: TextRaster::new(),
        }
    }

    /// `ctx.clearRect` + solid fill (`ctx.fillStyle = rgba`).
    pub fn fill_all(&mut self, c: [f32; 4]) {
        for px in self.rgba.chunks_exact_mut(4) {
            px[0] = c[0];
            px[1] = c[1];
            px[2] = c[2];
            px[3] = c[3];
        }
    }

    fn blend_px(&mut self, x: i32, y: i32, c: [f32; 4], coverage: f32) {
        if coverage <= 0.0 || c[3] <= 0.0 {
            return;
        }
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let idx = ((y as u32 * self.width + x as u32) * 4) as usize;
        let sa = (c[3] * coverage).clamp(0.0, 1.0);
        if sa >= 0.999 {
            self.rgba[idx] = c[0];
            self.rgba[idx + 1] = c[1];
            self.rgba[idx + 2] = c[2];
            self.rgba[idx + 3] = 1.0;
            return;
        }
        let da = self.rgba[idx + 3];
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 0.0001 {
            self.rgba[idx + 3] = 0.0;
            return;
        }
        for k in 0..3 {
            self.rgba[idx + k] =
                (c[k] * sa + self.rgba[idx + k] * da * (1.0 - sa)) / out_a;
        }
        self.rgba[idx + 3] = out_a;
    }

    /// Filled rounded rect with 1px analytic AA, sampling `color(x, y)`.
    pub fn round_rect(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        radius: f32,
        color: impl Fn(f32, f32) -> [f32; 4],
    ) {
        let ix0 = x0.floor().max(0.0) as i32;
        let iy0 = y0.floor().max(0.0) as i32;
        let ix1 = x1.ceil().min(self.width as f32) as i32;
        let iy1 = y1.ceil().min(self.height as f32) as i32;
        let r = radius.min((x1 - x0).min(y1 - y0) * 0.5);
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let sdf = round_rect_sdf(px, py, x0, y0, x1, y1, r);
                let cov = (0.5 - sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let c = color(px, py);
                    self.blend_px(x, y, c, cov);
                }
            }
        }
    }

    pub fn fill_round_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32, c: [f32; 4]) {
        self.round_rect(x0, y0, x1, y1, radius, |_, _| c);
    }

    /// Rounded stroke: the band between the outer and inner rounded rects.
    pub fn stroke_round_rect(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        radius: f32,
        width: f32,
        c: [f32; 4],
    ) {
        let half = width * 0.5;
        let ix0 = x0.floor().max(0.0) as i32;
        let iy0 = y0.floor().max(0.0) as i32;
        let ix1 = x1.ceil().min(self.width as f32) as i32;
        let iy1 = y1.ceil().min(self.height as f32) as i32;
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let d = round_rect_sdf(px, py, x0, y0, x1, y1, radius).abs();
                let cov = (half + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(x, y, c, cov);
                }
            }
        }
    }

    /// Linear gradient clipped to a rounded rect. `dir` is the gradient axis
    /// in canvas space (`(1, 0)` = left→right).
    pub fn linear_gradient(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        radius: f32,
        c0: [f32; 4],
        c1: [f32; 4],
        dir: (f32, f32),
    ) {
        let len = (dir.0 * dir.0 + dir.1 * dir.1).sqrt().max(0.0001);
        let (dx, dy) = (dir.0 / len, dir.1 / len);
        let span = ((x1 - x0) * dx.abs() + (y1 - y0) * dy.abs()).max(0.0001);
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        self.round_rect(x0, y0, x1, y1, radius, |px, py| {
            let t = (((px - cx) * dx + (py - cy) * dy) / span + 0.5).clamp(0.0, 1.0);
            [
                c0[0] + (c1[0] - c0[0]) * t,
                c0[1] + (c1[1] - c0[1]) * t,
                c0[2] + (c1[2] - c0[2]) * t,
                c0[3] + (c1[3] - c0[3]) * t,
            ]
        });
    }

    /// Radial glow (`createRadialGradient` + additive-ish falloff).
    pub fn radial_glow(&mut self, cx: f32, cy: f32, radius: f32, c: [f32; 4]) {
        let ix0 = (cx - radius).floor().max(0.0) as i32;
        let iy0 = (cy - radius).floor().max(0.0) as i32;
        let ix1 = (cx + radius).ceil().min(self.width as f32) as i32;
        let iy1 = (cy + radius).ceil().min(self.height as f32) as i32;
        let r = radius.max(0.0001);
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let px = x as f32 + 0.5 - cx;
                let py = y as f32 + 0.5 - cy;
                let d = (px * px + py * py).sqrt() / r;
                if d >= 1.0 {
                    continue;
                }
                let falloff = (1.0 - d) * (1.0 - d);
                self.blend_px(x, y, c, falloff);
            }
        }
    }

    /// Axis-aligned solid rect (no AA beyond the 1px edge coverage).
    pub fn fill_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: [f32; 4]) {
        let ix0 = x0.floor().max(0.0) as i32;
        let iy0 = y0.floor().max(0.0) as i32;
        let ix1 = x1.ceil().min(self.width as f32) as i32;
        let iy1 = y1.ceil().min(self.height as f32) as i32;
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let cov = (x1 - x as f32).min(x as f32 + 1.0 - x0)
                    .min(y1 - y as f32)
                    .min(y as f32 + 1.0 - y0)
                    .clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(x, y, c, cov);
                }
            }
        }
    }

    /// Round-capped line.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: [f32; 4]) {
        let half = width.max(0.5) * 0.5;
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        let steps = (len.max(1.0)).ceil() as i32;
        for k in 0..=steps {
            let t = k as f32 / steps as f32;
            let cx = x0 + (x1 - x0) * t;
            let cy = y0 + (y1 - y0) * t;
            self.fill_rect(cx - half, cy - half, cx + half, cy + half, c);
        }
    }

    /// Scanline-filled triangle (icons).
    pub fn triangle(
        &mut self,
        a: (f32, f32),
        b: (f32, f32),
        c: (f32, f32),
        color: [f32; 4],
    ) {
        let min_y = a.1.min(b.1).min(c.1).floor().max(0.0) as i32;
        let max_y = a.1.max(b.1).max(c.1).ceil().min(self.height as f32) as i32;
        let edge = |p: (f32, f32), q: (f32, f32), y: f32| -> Option<f32> {
            if (p.1 - q.1).abs() < 1e-6 {
                return None;
            }
            let t = (y - p.1) / (q.1 - p.1);
            if (0.0..=1.0).contains(&t) {
                Some(p.0 + (q.0 - p.0) * t)
            } else {
                None
            }
        };
        for y in min_y..max_y {
            let yf = y as f32 + 0.5;
            let mut xs: Vec<f32> = Vec::new();
            for (p, q) in [(a, b), (b, c), (c, a)] {
                if let Some(x) = edge(p, q, yf) {
                    xs.push(x);
                }
            }
            if xs.len() >= 2 {
                let lo = xs.iter().cloned().fold(f32::MAX, f32::min);
                let hi = xs.iter().cloned().fold(f32::MIN, f32::max);
                self.fill_rect(lo, yf - 0.5, hi, yf + 0.5, color);
            }
        }
    }

    /// Measures one line with the embedded rasterizer.
    pub fn measure(&self, text: &str, font_px: f32, letter_spacing: f32) -> f32 {
        self.raster.measure(text, font_px, letter_spacing)
    }

    /// Left-anchored text at a baseline.
    pub fn text_left(
        &mut self,
        text: &str,
        x: f32,
        baseline_y: f32,
        font_px: f32,
        letter_spacing: f32,
        color: [f32; 4],
        weight: f32,
    ) -> f32 {
        let w = self.raster.measure(text, font_px, letter_spacing);
        self.text_at_center(text, x + w * 0.5, baseline_y, font_px, letter_spacing, color, weight);
        w
    }

    /// Centred text at a baseline.
    pub fn text_at_center(
        &mut self,
        text: &str,
        center_x: f32,
        baseline_y: f32,
        font_px: f32,
        letter_spacing: f32,
        color: [f32; 4],
        weight: f32,
    ) {
        let mut mask = AlphaCanvas::new(self.width, self.height);
        self.raster
            .draw_centered(&mut mask, text, font_px, letter_spacing, center_x, baseline_y, 1.0, weight);
        for y in 0..self.height {
            for x in 0..self.width {
                let cov = mask.data[(y * self.width + x) as usize];
                if cov > 0.004 {
                    self.blend_px(x as i32, y as i32, color, cov);
                }
            }
        }
    }

    /// Draws text with a soft dark drop shadow (the reference cards put text
    /// over cover art, so labels carry `0 2px 8px rgba(0,0,0,.5)`).
    pub fn text_left_shadow(
        &mut self,
        text: &str,
        x: f32,
        baseline_y: f32,
        font_px: f32,
        letter_spacing: f32,
        color: [f32; 4],
        weight: f32,
    ) -> f32 {
        let w = self.measure(text, font_px, letter_spacing);
        let shadow = [0.0, 0.0, 0.0, color[3] * 0.45];
        self.text_at_center(text, x + w * 0.5, baseline_y + 2.0, font_px, letter_spacing, shadow, weight);
        self.text_at_center(text, x + w * 0.5, baseline_y, font_px, letter_spacing, color, weight);
        w
    }

    /// Bilinear-blits one RGBA image into a (rounded) destination rect.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_rgba(
        &mut self,
        src: &[u8],
        sw: u32,
        sh: u32,
        dx0: f32,
        dy0: f32,
        dx1: f32,
        dy1: f32,
        radius: f32,
        opacity: f32,
    ) {
        if sw == 0 || sh == 0 || src.len() < (sw * sh * 4) as usize {
            return;
        }
        let ix0 = dx0.floor().max(0.0) as i32;
        let iy0 = dy0.floor().max(0.0) as i32;
        let ix1 = dx1.ceil().min(self.width as f32) as i32;
        let iy1 = dy1.ceil().min(self.height as f32) as i32;
        let dw = (dx1 - dx0).max(0.0001);
        let dh = (dy1 - dy0).max(0.0001);
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let cov = if radius > 0.0 {
                    (0.5 - round_rect_sdf(px, py, dx0, dy0, dx1, dy1, radius)).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if cov <= 0.0 {
                    continue;
                }
                let u = ((px - dx0) / dw).clamp(0.0, 1.0);
                let v = ((py - dy0) / dh).clamp(0.0, 1.0);
                let sx = (u * (sw as f32 - 1.0)).round() as u32;
                let sy = (v * (sh as f32 - 1.0)).round() as u32;
                let idx = ((sy * sw + sx) * 4) as usize;
                let a = src[idx + 3] as f32 / 255.0 * opacity;
                let c = [
                    src[idx] as f32 / 255.0,
                    src[idx + 1] as f32 / 255.0,
                    src[idx + 2] as f32 / 255.0,
                    a,
                ];
                self.blend_px(x, y, c, cov);
            }
        }
    }

    /// Finalises the canvas into an uploadable texture.
    pub fn finish(self, rev: u64) -> ShelfTexture {
        let rgba = self
            .rgba
            .iter()
            .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect();
        ShelfTexture {
            width: self.width,
            height: self.height,
            rgba,
            rev,
        }
    }
}

// ---------------------------------------------------------------------------
// GPU stage
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadUniform {
    model: [[f32; 4]; 4],
    tint: [f32; 4],
}

struct CachedTex {
    _tex: wgpu::Texture,
    bg: wgpu::BindGroup,
}

pub struct ShelfStage {
    pipeline: wgpu::RenderPipeline,
    tex_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    vbo: wgpu::Buffer,
    ibo: wgpu::Buffer,
    index_count: u32,
    quad_buffer: wgpu::Buffer,
    quad_bg: wgpu::BindGroup,
    cache: HashMap<u64, CachedTex>,
    last_used: HashMap<u64, u32>,
    frame_counter: u32,
    /// Draw plan for the current frame: (quad index, texture rev).
    plan: Vec<(usize, u64)>,
}

/// Camera-space model matrix for a shelf quad: the group rotation (particle
/// world quaternion, Euler XYZ) times the quad's translation / rotation /
/// scale.
pub fn pose_model(
    group_rot: [f32; 2],
    center: [f32; 3],
    size: [f32; 2],
    rot: [f32; 3],
) -> Mat4 {
    pose_model_in(group_rot, None, center, size, rot)
}

/// Model matrix including the optional detail group.
pub fn pose_model_in(
    group_rot: [f32; 2],
    group: Option<&ShelfGroup>,
    center: [f32; 3],
    size: [f32; 2],
    rot: [f32; 3],
) -> Mat4 {
    let outer = Mat4::from_quat(
        Quat::from_rotation_x(group_rot[0]) * Quat::from_rotation_y(group_rot[1]),
    );
    let local = Mat4::from_scale_rotation_translation(
        Vec3::new(size[0], size[1], 1.0),
        Quat::from_rotation_y(rot[0])
            * Quat::from_rotation_x(rot[1])
            * Quat::from_rotation_z(rot[2]),
        Vec3::new(center[0], center[1], center[2]),
    );
    match group {
        Some(g) => outer * g.matrix() * local,
        None => outer * local,
    }
}

pub fn quad_model(group_rot: [f32; 2], group: Option<&ShelfGroup>, q: &ShelfQuad) -> Mat4 {
    let g = if q.in_detail { group } else { None };
    pose_model_in(group_rot, g, q.center, q.size, q.rot)
}

/// Projects the four unit-quad corners into NDC (`+y` up). The caller maps
/// NDC to the scene rect for hit tests.
pub fn project_pose(
    vp: &Mat4,
    group_rot: [f32; 2],
    center: [f32; 3],
    size: [f32; 2],
    rot: [f32; 3],
) -> [[f32; 2]; 4] {
    project_model(vp, pose_model(group_rot, center, size, rot))
}

/// Projects a prebuilt model matrix's unit-quad corners into NDC.
pub fn project_model(vp: &Mat4, model: Mat4) -> [[f32; 2]; 4] {
    let m = vp * model;
    let corners = [(-0.5f32, -0.5f32), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)];
    let mut out = [[0.0f32; 2]; 4];
    for (i, (x, y)) in corners.iter().enumerate() {
        let clip = m * glam::Vec4::new(*x, *y, 0.0, 1.0);
        let w = if clip.w.abs() < 1e-6 { 1e-6 } else { clip.w };
        out[i] = [clip.x / w, clip.y / w];
    }
    out
}

pub fn project_quad(
    vp: &Mat4,
    group_rot: [f32; 2],
    group: Option<&ShelfGroup>,
    q: &ShelfQuad,
) -> [[f32; 2]; 4] {
    let g = if q.in_detail { group } else { None };
    project_model(vp, pose_model_in(group_rot, g, q.center, q.size, q.rot))
}

impl ShelfStage {
    pub fn new(device: &wgpu::Device, _target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.shelf"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shelf.wgsl").into()),
        });

        let quad_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.shelf.quad.bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.shelf.tex.bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mr.shelf.layout"),
            bind_group_layouts: &[Some(&quad_bgl), Some(&tex_bgl)],
            immediate_size: 0,
        });

        // Unit quad, two triangles.
        let verts: [[f32; 2]; 4] = [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
        let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
        let vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mr.shelf.vbo"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mr.shelf.ibo"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let attrs = [wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 0,
        }];
        let vb_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 2]>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attrs,
        };

        let depth = Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.shelf.pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(vb_layout)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: depth,
            multisample: wgpu::MultisampleState {
                count: crate::SCENE_SAMPLES,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mr.shelf.sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        let quad_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mr.shelf.quads"),
            size: (MAX_QUADS * QUAD_SLOT) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let quad_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mr.shelf.quad.bg"),
            layout: &quad_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &quad_buffer,
                    offset: 0,
                    size: Some(
                        std::num::NonZeroU64::new(std::mem::size_of::<QuadUniform>() as u64)
                            .unwrap(),
                    ),
                }),
            }],
        });

        Self {
            pipeline,
            tex_bgl,
            sampler,
            vbo,
            ibo,
            index_count: indices.len() as u32,
            quad_buffer,
            quad_bg,
            cache: HashMap::new(),
            last_used: HashMap::new(),
            frame_counter: 0,
            plan: Vec::new(),
        }
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, tex: &ShelfTexture) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mr.shelf.tex"),
            size: wgpu::Extent3d {
                width: tex.width.max(1),
                height: tex.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &tex.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(tex.width * 4),
                rows_per_image: Some(tex.height),
            },
            wgpu::Extent3d {
                width: tex.width,
                height: tex.height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mr.shelf.tex.bg"),
            layout: &self.tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.cache.insert(tex.rev, CachedTex { _tex: texture, bg });
    }

    /// Uploads changed textures and writes the per-quad uniforms. `view_proj`
    /// is the scene camera matrix (the original shelf lives in the same
    /// WebGL scene as the cover particles).
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &ShelfFrame,
        view_proj: Mat4,
    ) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        self.plan.clear();
        if frame.is_empty() {
            self.prune_cache();
            return;
        }
        for quad in &frame.quads {
            let rev = quad.tex.rev;
            if !self.cache.contains_key(&rev) {
                self.upload(device, queue, &quad.tex);
            }
            self.last_used.insert(rev, self.frame_counter);
        }
        // Painter's order: ascending renderOrder draws earlier.
        let mut order: Vec<usize> = (0..frame.quads.len()).collect();
        order.sort_by(|a, b| {
            frame.quads[*a]
                .order
                .partial_cmp(&frame.quads[*b].order)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut bytes = vec![0u8; MAX_QUADS * QUAD_SLOT];
        for (slot, &qi) in order.iter().take(MAX_QUADS).enumerate() {
            let quad = &frame.quads[qi];
            let u = QuadUniform {
                model: (view_proj
                    * quad_model(frame.rot, frame.detail_group.as_ref(), quad))
                .to_cols_array_2d(),
                let dim = quad.dim.clamp(0.0, 1.0);
                tint: [dim, dim, dim, (quad.opacity * frame.visible).clamp(0.0, 1.0)],
            };
            let start = slot * QUAD_SLOT;
            bytes[start..start + std::mem::size_of::<QuadUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&u));
            self.plan.push((qi, quad.tex.rev));
        }
        queue.write_buffer(&self.quad_buffer, 0, &bytes);
        self.prune_cache();
    }

    fn prune_cache(&mut self) {
        let now = self.frame_counter;
        let stale: Vec<u64> = self
            .last_used
            .iter()
            .filter(|(_, used)| now.wrapping_sub(**used) > 600)
            .map(|(rev, _)| *rev)
            .collect();
        for rev in stale {
            self.cache.remove(&rev);
            self.last_used.remove(&rev);
        }
    }

    /// Draws the shelf inside the main scene pass, after the lyric stage.
    pub fn render(&mut self, pass: &mut wgpu::RenderPass<'_>) {
        if self.plan.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vbo.slice(..));
        pass.set_index_buffer(self.ibo.slice(..), wgpu::IndexFormat::Uint16);
        for (slot, &(_, rev)) in self.plan.iter().enumerate() {
            let Some(tex) = self.cache.get(&rev) else {
                continue;
            };
            pass.set_bind_group(0, &self.quad_bg, &[(slot * QUAD_SLOT) as u32]);
            pass.set_bind_group(1, &tex.bg, &[]);
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
    }

    /// Number of textures currently resident (diagnostics).
    pub fn texture_count(&self) -> usize {
        self.cache.len()
    }
}
