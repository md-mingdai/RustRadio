//! 3D lyric stage.
//!
//! Port of the Canvas2D -> GLSL pipeline in
//! `public/js/modules/02-visual/{05,10,11,12,13,14}-*.js`: each lyric row is
//! rasterized on the CPU (`text.rs`) into a mask / readability / glow texture
//! set, mapped onto a displaced grid mesh and drawn as an additive glassy
//! overlay with karaoke sweep, edge glow, glitch slices and chromatic
//! aberration (`lyrics.wgsl`). Rows are stacked in world space like the
//! original `lyricRowLayers` group: previous / current / translation / next
//! with their opacity, scale and z ordering.
//!
//! The stage itself is owned by `SceneResources`; the app hands it a
//! [`LyricPayload`] through [`crate::SceneFrame::lyrics`] and the scene
//! callback uploads (only when `rev` changes) and draws it inside the main
//! pass, after the cover particles — matching original renderOrder 38-45.

use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt as _;
use glam::Mat4;

use crate::text::{AlphaCanvas, TextRaster};
use crate::{DEPTH_FORMAT, SCENE_FORMAT};

/// One karaoke word timing inside a lyric line.
#[derive(Debug, Clone, Default)]
pub struct LyricWord {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

/// One lyric line ready for the stage.
#[derive(Debug, Clone, Default)]
pub struct LyricRow {
    pub text: String,
    pub translation: Option<String>,
    pub start: f64,
    pub end: f64,
    pub words: Vec<LyricWord>,
}

/// A full lyric sheet handed to the scene, with the karaoke clock and a
/// revision counter so textures are rebuilt only when the track changes.
/// `rows` is shared so the app can rebuild the per-frame payload without
/// cloning the whole sheet.
#[derive(Debug, Clone, Default)]
pub struct LyricPayload {
    pub rows: std::sync::Arc<Vec<LyricRow>>,
    pub rev: u64,
    /// Playback position in seconds (already includes the lyric offset).
    pub now: f64,
    /// 0..1 beat energy driving glitch/glow modulation.
    pub beat_energy: f32,
    /// 0..1 stage fade (original lyric-stage GSAP fade-in/out).
    pub opacity: f32,
    /// Particle-group rotation (original `stageLyrics.group.quaternion`
    /// copies the particles world quaternion), radians, Euler XYZ.
    pub particle_rot: [f32; 2],
    /// Monotonic scene clock (seconds). The sway must not use the audio
    /// clock: seeking would make it jump.
    pub time: f32,
    /// 0..1 smoothed energy (feeds the sustained solar bloom).
    pub energy: f32,
    /// Beat-camera kicks `[punch, radius, theta, phi, roll]`; the lyric glow
    /// and sway follow them (`14-stage-lyrics-rendering.js:2048-2074`).
    pub beat_cam: [f32; 5],
    /// 0..1 downbeat accent (set by `BeatCamera` on Downbeat combos).
    pub downbeat: f32,
}

// -- layout constants (world units, original stage proportions) -------------

/// Texture width cap per row.
const MASK_W: u32 = 1024;
/// Row texture height.
const MASK_H: u32 = 176;
/// Inner horizontal padding around the text, in pixels.
const PAD_X: u32 = 40;
/// Current-line font size in texture pixels.
const FONT_CURRENT: f32 = 96.0;
/// Context rows keep the same glyph size as the current line in the
/// reference (`10-lyrics-mask-textures.js:70-80`); they only lose depth,
/// scale and opacity (`12-lyrics-row-layers.js:1596-1640`).
const FONT_CONTEXT: f32 = 96.0;
/// Translation font size in texture pixels (0.65 × the primary glyph).
const FONT_TRANSLATION: f32 = 62.0;
/// Plane heights in world units (MR glyph cap ≈ 0.268 world).
const H_CURRENT: f32 = 0.70;
const H_CONTEXT: f32 = 0.70;
const H_TRANSLATION: f32 = 0.70;
/// Vertical anchors (world Y) for each layer role. The column rolls around
/// ONE shared scroll position (`mr` 12-lyrics-row-layers.js) with a compact
/// uniform step.
const Y_CURRENT: f32 = 0.20;
/// Compact roller step: MR defaults to ≈0.528 world (about 1.97 glyph
/// heights) per line.
const LYRIC_STEP: f32 = 0.55;
/// Translation baseline sits 0.48 world below its parent line.
const Y_TRANSLATION: f32 = -0.28;
/// Plane depth: just in front of the cover particles' origin plane.
const Z_STAGE: f32 = 1.6;
/// Grid tessellation of the unit plane.
const GRID_X: u32 = 32;
const GRID_Y: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct LyricUniform {
    view_proj: [[f32; 4]; 4],
    model: [[f32; 4]; 4],
    base_color: [f32; 4],
    hi_color: [f32; 4],
    glow_color: [f32; 4],
    solar_color: [f32; 4],
    p0: [f32; 4], // time, progress, text_min, text_max
    p1: [f32; 4], // opacity, feather, solar, sweep
    p2: [f32; 4], // shimmer, glitch, glitch_slice, glitch_chroma
    p3: [f32; 4], // glitch_rate, glitch_seed, glitch_burst, edge_boost
    p4: [f32; 4], // active_mix, displace, pad, pad
    grad_top: [f32; 4],
    grad_mid: [f32; 4],
    grad_low: [f32; 4],
    p5: [f32; 4], // glow_opacity, glow_beat, readability_opacity, gradient_mix
}

impl Default for LyricUniform {
    fn default() -> Self {
        Self {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            model: Mat4::IDENTITY.to_cols_array_2d(),
            base_color: [0.93, 0.94, 0.92, 1.0],
            hi_color: [1.0, 1.0, 1.0, 1.0],
            glow_color: [0.62, 0.78, 0.84, 1.0],
            solar_color: [0.96, 0.82, 0.54, 1.0],
            p0: [0.0; 4],
            p1: [1.0, 0.08, 0.4, 0.7],
            p2: [0.35, 0.0, 0.5, 0.7],
            p3: [0.8, 0.0, 0.0, 1.0],
            p4: [1.0, 0.6, 0.0, 0.0],
            grad_top: [1.0, 1.0, 1.0, 1.0],
            grad_mid: [0.84, 0.97, 1.0, 1.0],
            grad_low: [0.52, 0.82, 1.0, 1.0],
            p5: [0.0, 0.0, 0.5, 0.88],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct LyricVertex {
    pos: [f32; 3],
    uv: [f32; 2],
}

/// Per-row GPU resources. Textures are (re)built in `set_rows`.
struct RowGpu {
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// The bind group holds the views; these fields keep the textures alive
    /// (and give the readback diagnostic a handle on the first row's mask).
    _mask_tex: wgpu::Texture,
    _read_tex: wgpu::Texture,
    _glow_tex: wgpu::Texture,
    /// Separate handle for the readback diagnostic.
    mask_tex: wgpu::Texture,
    /// `text_min` / `text_max` in UV space (padding excluded).
    text_min: f32,
    text_max: f32,
    /// Cached CPU-side row (timings/words).
    row: LyricRow,
    /// World aspect (width / height of the plane).
    aspect: f32,
    /// Separate translation plane (`12-lyrics-row-layers.js`: own texture,
    /// 0.65 scale, 0.86 opacity, 0.48 below the parent line).
    trans: Option<TransGpu>,
}

/// GPU resources for one row's translation line.
struct TransGpu {
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    _mask_tex: wgpu::Texture,
    _read_tex: wgpu::Texture,
    _glow_tex: wgpu::Texture,
    /// World aspect (width / height of the plane).
    aspect: f32,
}

enum DrawItem {
    /// Karaoke / context row: `role` 1 = current, 2 = context.
    Row { index: usize, role: f32 },
    /// Translation plane under its parent row.
    Trans { index: usize },
    /// Procedural solar bloom behind the current line.
    Sun,
}

pub struct LyricStage {
    row_pipeline: wgpu::RenderPipeline,
    plain_pipeline: wgpu::RenderPipeline,
    glow_pipeline: wgpu::RenderPipeline,
    /// Readability halo (`fs_read`).
    read_pipeline: wgpu::RenderPipeline,
    /// Procedural solar bloom (`fs_sun`), additive, current line only.
    sun_pipeline: wgpu::RenderPipeline,
    sun_uniform: wgpu::Buffer,
    sun_bg: wgpu::BindGroup,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    vbo: wgpu::Buffer,
    ibo: wgpu::Buffer,
    index_count: u32,
    rows: Vec<RowGpu>,
    rev: u64,
    palette: ([f32; 3], [f32; 3]),
    draw_items: Vec<DrawItem>,
    view_proj: Mat4,
    last_now: f64,
    /// Roller scroll phase: rows keep a stable offset from this one shared
    /// value (never snapped to a whole line), so the column rolls smoothly.
    scroll: f32,
    scrolled: bool,
    /// Per-row eased opacity.
    row_alpha: Vec<f32>,
    /// Monotonic clock for the sway (audio time jumps on seek).
    clock: f32,
    last_time: f32,
    /// Asymmetric beat envelope (fast attack, slow release).
    beat_glow: f32,
    /// Sustained solar bloom.
    high_bloom: f32,
    /// Gated sustained energy follower (`lyricSunEnergy`).
    sun_energy: f32,
}

impl LyricStage {
    pub fn new(device: &wgpu::Device, _target_format: wgpu::TextureFormat, samples: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.lyrics"),
            source: wgpu::ShaderSource::Wgsl(include_str!("lyrics.wgsl").into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.lyrics.bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mr.lyrics.layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let verts = build_grid();
        let (vbo, ibo, index_count) = (
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mr.lyrics.vbo"),
                contents: bytemuck::cast_slice(&verts.0),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mr.lyrics.ibo"),
                contents: bytemuck::cast_slice(&verts.1),
                usage: wgpu::BufferUsages::INDEX,
            }),
            verts.1.len() as u32,
        );

        let attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 12,
                shader_location: 1,
            },
        ];
        let vb_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LyricVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attrs,
        };
        let vbufs = [Some(vb_layout)];

        let depth = Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        });
        let multisample = wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        };

        let make = |label: &str, entry: &str, blend: wgpu::BlendState, depth: Option<wgpu::DepthStencilState>| -> wgpu::RenderPipeline {            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: vertex_state(&shader, "vs_main", &vbufs),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: SCENE_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: depth,
                multisample,
                multiview_mask: None,
                cache: None,
            })
        };

        let row_pipeline = make(
            "mr.lyrics.row",
            "fs_row",
            wgpu::BlendState::ALPHA_BLENDING,
            depth.clone(),
        );
        let plain_pipeline = make(
            "mr.lyrics.plain",
            "fs_plain",
            wgpu::BlendState::ALPHA_BLENDING,
            depth.clone(),
        );
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let read_pipeline = make(
            "mr.lyrics.read",
            "fs_read",
            wgpu::BlendState::ALPHA_BLENDING,
            depth.clone(),
        );
        let glow_pipeline = make("mr.lyrics.glow", "fs_glow", additive.clone(), depth.clone());
        let sun_pipeline = make("mr.lyrics.sun", "fs_sun", additive, depth);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mr.lyrics.sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        // Solar bloom resources: the shader samples nothing, so the bind
        // group is built once over 1x1 dummy masks and a dedicated uniform.
        let sun_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mr.lyrics.sun.uniform"),
            contents: bytemuck::bytes_of(&LyricUniform::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let dummy_tex = |label: &str| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let sun_mask = dummy_tex("mr.lyrics.sun.mask");
        let sun_read = dummy_tex("mr.lyrics.sun.read");
        let sun_glow = dummy_tex("mr.lyrics.sun.glow");
        let sun_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mr.lyrics.sun.bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sun_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &sun_mask.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &sun_read.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        &sun_glow.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Self {
            row_pipeline,
            plain_pipeline,
            glow_pipeline,
            read_pipeline,
            sun_pipeline,
            sun_uniform,
            sun_bg,
            bgl,
            sampler,
            vbo,
            ibo,
            index_count,
            rows: Vec::new(),
            rev: 0,
            palette: ([0.93, 0.94, 0.92], [0.62, 0.78, 0.84]),
            draw_items: Vec::new(),
            view_proj: Mat4::IDENTITY,
            last_now: 0.0,
            scroll: 0.0,
            scrolled: false,
            row_alpha: Vec::new(),
            clock: 0.0,
            last_time: 0.0,
            beat_glow: 0.0,
            high_bloom: 0.0,
            sun_energy: 0.0,
        }
    }

    /// Overrides the text colour and glow tint (original `lyricsPalette`).
    pub fn set_palette(&mut self, primary: [f32; 3], glow: [f32; 3]) {
        self.palette = (primary, glow);
    }

    pub fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    /// Copies the first row's mask texture into a staging buffer and returns
    /// (bytes, width, height) after a device poll. Diagnostic only: proves
    /// what the GPU actually holds after `set_payload`.
    pub fn first_row_mask_readback(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<(Vec<u8>, u32, u32)> {
        let row = self.rows.first()?;
        let width = row.mask_tex.width();
        let height = row.mask_tex.height();
        // Copy rows must respect the 256-byte alignment; pad and de-pad.
        let unpadded = width as usize;
        let padded = unpadded
            .div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mr.lyrics.mask.readback"),
            size: (padded * height as usize) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mr.lyrics.mask.readback.enc"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &row.mask_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded as u32),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let data = match slice.get_mapped_range() {
            Ok(view) => {
                // De-pad: keep the first `width` bytes of every row.
                let mut out = Vec::with_capacity(unpadded * height as usize);
                for y in 0..height as usize {
                    let start = y * padded;
                    out.extend_from_slice(&view[start..start + unpadded]);
                }
                out
            }
            Err(err) => {
                tracing::warn!(?err, "lyric mask readback map failed");
                return None;
            }
        };
        buffer.unmap();
        Some((data, width, height))
    }

    /// Rebuilds textures/meshes when `rev` changed; otherwise no-op.
    pub fn set_payload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, payload: &LyricPayload) {
        if payload.rev == self.rev && !self.rows.is_empty() {
            return;
        }
        self.rev = payload.rev;
        self.rows.clear();
        self.draw_items.clear();
        if payload.rows.is_empty() {
            return;
        }
        let raster = TextRaster::new();
        let max_text_w = (MASK_W - PAD_X * 2) as f32;
        for row in payload.rows.iter() {
            // Over-long lines: shrink the font (never squeeze glyphs), then
            // wrap to two balanced lines when even the smallest size cannot
            // fit — the original never horizontally compresses text either.
            let mut font_px = FONT_CURRENT;
            let mut measure = raster.measure(&row.text, font_px, 0.0);
            if measure > max_text_w {
                font_px = (font_px * max_text_w / measure).max(52.0);
                measure = raster.measure(&row.text, font_px, 0.0);
            }
            let mut lines: Vec<String> = vec![row.text.clone()];
            if measure > max_text_w {
                let chars: Vec<char> = row.text.chars().collect();
                let mut best = chars.len() / 2;
                let mut best_w = f32::MAX;
                let lo = (chars.len() / 4).max(1);
                let hi = (chars.len() * 3 / 4).max(lo + 1);
                for split in lo..hi.min(chars.len()) {
                    let lhs: String = chars[..split].iter().collect();
                    let rhs: String = chars[split..].iter().collect();
                    let w = raster
                        .measure(&lhs, font_px, 0.0)
                        .max(raster.measure(&rhs, font_px, 0.0));
                    if w < best_w {
                        best_w = w;
                        best = split;
                    }
                }
                if best_w > max_text_w {
                    font_px = (font_px * max_text_w / best_w).max(44.0);
                }
                let lhs: String = chars[..best].iter().collect();
                let rhs: String = chars[best..].iter().collect();
                lines = vec![lhs.trim().to_string(), rhs.trim().to_string()];
                measure = raster
                    .measure(&lines[0], font_px, 0.0)
                    .max(raster.measure(&lines[1], font_px, 0.0));
            }
            let width = ((measure.ceil() as u32) + PAD_X * 2)
                .clamp(256, MASK_W)
                .next_multiple_of(4);
            let height = MASK_H;

            let mut mask = AlphaCanvas::new(width, height);
            if lines.len() == 1 {
                raster.draw_centered(
                    &mut mask,
                    &lines[0],
                    font_px,
                    0.0,
                    width as f32 * 0.5,
                    height as f32 * 0.76,
                    1.0,
                    750.0,
                );
            } else {
                raster.draw_centered(
                    &mut mask,
                    &lines[0],
                    font_px,
                    0.0,
                    width as f32 * 0.5,
                    height as f32 * 0.44,
                    1.0,
                    750.0,
                );
                raster.draw_centered(
                    &mut mask,
                    &lines[1],
                    font_px,
                    0.0,
                    width as f32 * 0.5,
                    height as f32 * 0.86,
                    1.0,
                    750.0,
                );
            }
            let glow = blur(&mask, 3, 5);
            let read = halo(&mask);
            if std::env::var_os("MR_SHOT_LYRIC_MARKER").is_some() {
                // Orientation probe for the CI screenshots: a solid block in
                // the raster's top-left corner shows where texture-top-left
                // lands on screen (above the text and left of it = identity).
                for y in 8..40u32 {
                    for x in 8..40u32 {
                        mask.add_pixel(x as i32, y as i32, 1.0);
                    }
                }
            }
            let ink = mask.data.iter().filter(|v| **v > 0.25).count();
            if ink == 0 {
                tracing::warn!(text = %row.text, "lyric row mask is empty");
            }

            let mask_tex = upload_mask(device, queue, "mr.lyrics.mask", width, height, &mask.to_u8());
            let read_tex = upload_mask(device, queue, "mr.lyrics.read", width, height, &read.to_u8());
            let glow_tex = upload_mask(device, queue, "mr.lyrics.glow", width, height, &glow.to_u8());

            let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mr.lyrics.uniform"),
                contents: bytemuck::bytes_of(&LyricUniform::default()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mr.lyrics.bg"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(
                            &mask_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(
                            &read_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(
                            &glow_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });

            let pad_uv = PAD_X as f32 / width as f32;
            // Translation plane (`12-lyrics-row-layers.js`): its own 62px
            // texture, drawn at 0.65 scale with 0.86 opacity, 0.48 world
            // below the parent line.
            let trans = row.translation.as_ref().filter(|tr| !tr.is_empty()).map(|tr| {
                let tr_measure = raster.measure(tr, FONT_TRANSLATION, 0.0);
                let tr_font = if tr_measure > max_text_w {
                    (FONT_TRANSLATION * max_text_w / tr_measure).max(30.0)
                } else {
                    FONT_TRANSLATION
                };
                let tw = (((tr_font / FONT_TRANSLATION) * tr_measure).ceil() as u32 + PAD_X * 2)
                    .clamp(128, MASK_W)
                    .next_multiple_of(4);
                let th = MASK_H;
                let mut tmask = AlphaCanvas::new(tw, th);
                raster.draw_centered(
                    &mut tmask,
                    tr,
                    tr_font,
                    0.0,
                    tw as f32 * 0.5,
                    th as f32 * 0.76,
                    1.0,
                    500.0,
                );
                let tread = halo(&tmask);
                let tglow = blur(&tmask, 3, 5);
                let tmask_tex = upload_mask(device, queue, "mr.lyrics.trans.mask", tw, th, &tmask.to_u8());
                let tread_tex = upload_mask(device, queue, "mr.lyrics.trans.read", tw, th, &tread.to_u8());
                let tglow_tex = upload_mask(device, queue, "mr.lyrics.trans.glow", tw, th, &tglow.to_u8());
                let tuniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mr.lyrics.trans.uniform"),
                    contents: bytemuck::bytes_of(&LyricUniform::default()),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
                let tbind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("mr.lyrics.trans.bg"),
                    layout: &self.bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: tuniform.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(
                                &tmask_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(
                                &tread_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(
                                &tglow_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                });
                TransGpu {
                    uniform: tuniform,
                    bind_group: tbind,
                    _mask_tex: tmask_tex,
                    _read_tex: tread_tex,
                    _glow_tex: tglow_tex,
                    aspect: tw as f32 / th as f32,
                }
            });
            self.rows.push(RowGpu {
                uniform,
                bind_group,
                _mask_tex: mask_tex.clone(),
                _read_tex: read_tex,
                _glow_tex: glow_tex,
                mask_tex,
                // Padding is symmetric, so the sweep range is unchanged by the
                // mirror.
                text_min: pad_uv,
                text_max: 1.0 - pad_uv,
                row: row.clone(),
                aspect: width as f32 / height as f32,
                trans,
            });
        }
    }

    /// Writes per-row uniforms for the current karaoke clock and camera.
    pub fn update(&mut self, queue: &wgpu::Queue, payload: &LyricPayload, view_proj: Mat4) {
        self.view_proj = view_proj;
        let dt = if payload.time > 0.0 {
            (payload.time - self.last_time).clamp(0.0, 0.12)
        } else {
            ((payload.now - self.last_now) as f32).clamp(0.0, 0.12)
        };
        self.last_time = payload.time;
        self.last_now = payload.now;
        self.clock += dt;
        self.draw_items.clear();
        let stage_opacity = payload.opacity.clamp(0.0, 1.0);
        if self.rows.is_empty() || stage_opacity <= 0.001 {
            return;
        }
        let now = payload.now;
        let current = self.row_index_at(now);
        let beat = payload.beat_energy.clamp(0.0, 1.0);
        let (primary, glow) = self.palette;
        // Roller: the whole column shares one eased scroll phase of
        // `current * LYRIC_STEP` (12-lyrics-row-layers.js:1380-1410);
        // Math.pow-based frame-rate-independent ease, clamped so no frame
        // sweeps more than 0.68 rows.
        let scroll_target = current as f32 * LYRIC_STEP;
        if self.row_alpha.len() != self.rows.len() {
            self.row_alpha = vec![0.0; self.rows.len()];
            self.scrolled = false;
        }
        let frame_scale = (dt * 60.0).clamp(0.25, 3.0);
        let ease = 1.0 - (1.0 - 0.16f32).powf(frame_scale);
        // ---- beat envelope (`14-stage-lyrics-rendering.js:2048-2074`) ----
        let t = self.clock;
        let kf = |base: f32| 1.0 - (1.0 - base).powf(frame_scale);
        let [punch, rkick, ..] = payload.beat_cam;
        let beat_target = (beat * 1.22)
            .max(punch * 0.86 + rkick * 1.85)
            .clamp(0.0, 1.35);
        self.beat_glow += (beat_target - self.beat_glow)
            * if beat_target > self.beat_glow { kf(0.32) } else { kf(0.10) };
        let breath_glow = 0.5 + 0.5 * (t * 1.05).sin();
        let sun_target = ((payload.energy - 0.35) / 0.40).clamp(0.0, 1.0);
        self.sun_energy += (sun_target - self.sun_energy)
            * if sun_target > self.sun_energy { kf(0.075) } else { kf(0.030) };
        let music_bloom = self.sun_energy.max(beat * 0.10);
        let glow_drive = (0.28f32 / 0.50).clamp(0.0, 1.7);
        let solar = ((0.18
            + breath_glow * 0.16
            + music_bloom * 0.90
            + self.beat_glow * 1.18
            + (t * 0.37 + 1.2).sin() * 0.035)
            * glow_drive)
            .clamp(0.0, 1.45);
        self.high_bloom += (solar - self.high_bloom)
            * if solar > self.high_bloom { kf(0.075) } else { kf(0.050) };
        if !self.scrolled {
            self.scroll = scroll_target;
        } else {
            let max_move = LYRIC_STEP * 0.68 * frame_scale;
            self.scroll +=
                ((scroll_target - self.scroll) * ease).clamp(-max_move, max_move);
        }
        self.scrolled = true;
        for (i, row_gpu) in self.rows.iter().enumerate() {
            // Each row holds a stable offset from the shared scroll.
            let delta = i as f32 * LYRIC_STEP - self.scroll; // + => below current
            let slot = delta / LYRIC_STEP;
            let abs_s = slot.abs();
            let anchor = abs_s < 0.5;
            // Continuous context opacity (`12-lyrics-row-layers.js:1450-1730`).
            let context_alpha =
                (0.54 * (1.0 - (abs_s - 0.25).max(0.0) * 0.070)).clamp(0.16, 0.92);
            let vis_radius = 2.5f32;
            let visible_fade =
                smoothstep01(((vis_radius + 1.10 - abs_s) / 1.10).clamp(0.0, 1.0));
            let depth_fade = (1.0 - abs_s * 0.055).clamp(0.54, 1.0) * visible_fade;
            let (role, height, ta): (f32, f32, f32) = if anchor {
                (1.0, H_CURRENT, 1.0)
            } else {
                (2.0, H_CONTEXT, context_alpha * visible_fade)
            };
            if ta <= 0.0 && self.row_alpha[i] <= 0.01 {
                continue;
            }
            let k = 1.0 - (-dt * 9.0).exp();
            self.row_alpha[i] += (ta - self.row_alpha[i]) * k;
            if self.row_alpha[i] < 0.01 {
                continue;
            }
            let opacity = self.row_alpha[i];
            // Roller slot plus the per-row breathing/sway of the float style.
            let seed = i as f32 * 1.37;
            let breathe_row = ((t * 0.92 + seed).sin() * 0.050
                + (t * 0.41 + seed * 0.7).sin() * 0.028)
                * 1.45;
            let tag = (now - row_gpu.row.start).max(0.0) as f32;
            let a = smoothstep01((tag / 0.62).min(1.0));
            let progress = karaoke_progress(&row_gpu.row, now);
            let row_drift = (0.5 - progress as f32) * 0.120;
            let y = Y_CURRENT - delta
                + if anchor {
                    (t * 0.55 + seed).sin() * 0.046 + (t * 1.35 + seed).sin() * 0.012
                } else {
                    row_drift * (0.70 + abs_s * 0.10).clamp(0.65, 1.20)
                };
            let z = Z_STAGE - abs_s.min(5.5).powf(1.06) * 0.045;
            let is_current = (role - 1.0).abs() < 0.5;
            let mut u = LyricUniform::default();
            u.view_proj = view_proj.to_cols_array_2d();
            let world_h = height;
            let world_w = (world_h * row_gpu.aspect).min(8.0);
            let depth_scale = (1.0 - abs_s.min(5.5) * 0.026).clamp(0.84, 1.02);
            let pulse_scale = if anchor {
                0.96 + 0.055 * a + breathe_row + beat * 0.045
            } else {
                1.0 + (t * 0.68 + seed + slot * 0.71).sin() * 0.012
            };
            let scale = pulse_scale * depth_scale * (1.0 + self.high_bloom * 0.010);
            let rot_z = (t * 0.34 + seed).sin() * 0.026 + payload.downbeat * 0.008;
            // The original lyric group copies the particle world quaternion
            // (Three.js Euler 'XYZ': R = Rx * Ry), so the whole stage tilts
            // with the drag-spun dot matrix.
            let rot = glam::Quat::from_rotation_x(payload.particle_rot[0])
                * glam::Quat::from_rotation_y(payload.particle_rot[1]);
            let local = Mat4::from_scale_rotation_translation(
                glam::Vec3::new(world_w * scale, world_h * scale, 1.0),
                glam::Quat::from_rotation_z(rot_z),
                glam::Vec3::new(0.0, y, z),
            );
            u.model = (Mat4::from_quat(rot) * local).to_cols_array_2d();
            u.base_color = [primary[0], primary[1], primary[2], 1.0];
            u.hi_color = [
                (primary[0] + 0.10).min(1.0),
                (primary[1] + 0.10).min(1.0),
                (primary[2] + 0.10).min(1.0),
                1.0,
            ];
            u.glow_color = [glow[0], glow[1], glow[2], 1.0];
            u.solar_color = [0.96, 0.82, 0.54, 1.0];
            // Vertical white → primary → glow gradient (`index.css:16542`).
            let mut grad_top = [0.0f32; 3];
            let mut grad_low = [0.0f32; 3];
            for c in 0..3 {
                grad_top[c] = primary[c] + (1.0 - primary[c]) * 0.65;
                grad_low[c] = primary[c] + (glow[c] - primary[c]) * 0.55;
            }
            u.grad_top = [grad_top[0], grad_top[1], grad_top[2], 1.0];
            u.grad_mid = [primary[0], primary[1], primary[2], 1.0];
            u.grad_low = [grad_low[0], grad_low[1], grad_low[2], 1.0];
            u.p0 = [t, progress as f32, row_gpu.text_min, row_gpu.text_max];
            u.p1 = [
                opacity * stage_opacity * depth_fade,
                0.055,
                if is_current {
                    self.high_bloom
                } else {
                    self.high_bloom * 0.25
                },
                if is_current { 0.85 } else { 0.0 },
            ];
            u.p5 = [
                if is_current { 1.0 } else { 0.0 },
                self.beat_glow,
                if is_current { opacity * 0.86 * 0.74 } else { opacity * 0.86 * 0.52 },
                0.88,
            ];
            // The reference defaults to the "float" motion style with the
            // glitch style fully off (`00-state/04-fx-defaults.js`:
            // lyricGlitch/slice/chroma = 0); do not invent a beat-driven
            // glitch, it visibly shreds the current line.
            let glitch = 0.0;
            u.p2 = [0.35, glitch, 0.6, 0.7];
            u.p3 = [
                0.8,
                hash_f32(i as f32 * 17.13),
                beat,
                1.0,
            ];
            u.p4 = [if is_current { 1.0 } else { 0.0 }, 0.7, 0.0, 0.0];
            queue.write_buffer(&row_gpu.uniform, 0, bytemuck::bytes_of(&u));
            self.draw_items.push(DrawItem::Row { index: i, role });
            // Translation plane: same sway/roll, 0.65 scale, 0.86 opacity,
            // 0.48 world below the parent line.
            if let Some(trans) = &row_gpu.trans {
                let trans_scale = 0.65 * depth_scale;
                let mut tu = LyricUniform::default();
                tu.view_proj = view_proj.to_cols_array_2d();
                let tlocal = Mat4::from_scale_rotation_translation(
                    glam::Vec3::new(
                        (H_TRANSLATION * trans.aspect).min(8.0) * trans_scale,
                        H_TRANSLATION * trans_scale,
                        1.0,
                    ),
                    glam::Quat::from_rotation_z(rot_z),
                    glam::Vec3::new(0.0, y - 0.48, z - 0.002),
                );
                tu.model = (Mat4::from_quat(rot) * tlocal).to_cols_array_2d();
                tu.base_color = [0.94, 0.95, 0.93, 1.0];
                tu.p0 = [t, 1.0, 0.0, 1.0];
                tu.p1 = [opacity * stage_opacity * depth_fade * 0.86, 0.055, 0.0, 0.0];
                tu.p5 = [0.0, 0.0, opacity * 0.30, 0.0];
                queue.write_buffer(&trans.uniform, 0, bytemuck::bytes_of(&tu));
                self.draw_items.push(DrawItem::Trans { index: i });
            }
            // Solar bloom: current line only, additive, gated by the
            // asymmetric `high_bloom` envelope.
            if is_current && self.high_bloom > 0.02 {
                let mut su = LyricUniform::default();
                su.view_proj = view_proj.to_cols_array_2d();
                let sun_scale = 1.0 + self.high_bloom * 0.12;
                let slocal = Mat4::from_scale_rotation_translation(
                    glam::Vec3::new(world_w * 1.8 * sun_scale, world_h * 2.6 * sun_scale, 1.0),
                    glam::Quat::from_rotation_z(rot_z * 0.5),
                    glam::Vec3::new(0.0, y + 0.06, z - 0.03),
                );
                su.model = (Mat4::from_quat(rot) * slocal).to_cols_array_2d();
                su.solar_color = [1.0, 0.87, 0.58, 1.0];
                su.p1 = [
                    0.0,
                    0.0,
                    (self.high_bloom * 0.9 * opacity * stage_opacity).clamp(0.0, 1.2),
                    0.0,
                ];
                queue.write_buffer(&self.sun_uniform, 0, bytemuck::bytes_of(&su));
                self.draw_items.push(DrawItem::Sun);
            }
        }
    }

    /// Draws the prepared rows. Call inside the main scene pass after the
    /// particle stage (original renderOrder 38-45).
    pub fn render(&mut self, pass: &mut wgpu::RenderPass<'_>) {
        if self.draw_items.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, self.vbo.slice(..));
        pass.set_index_buffer(self.ibo.slice(..), wgpu::IndexFormat::Uint16);
        // Pass 0: procedural solar bloom behind the current line.
        if self.draw_items.iter().any(|item| matches!(item, DrawItem::Sun)) {
            pass.set_pipeline(&self.sun_pipeline);
            pass.set_bind_group(0, &self.sun_bg, &[]);
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
        // Pass 1: additive glow cards behind the text.
        pass.set_pipeline(&self.glow_pipeline);
        for item in &self.draw_items {
            let DrawItem::Row { index, role } = item else {
                continue;
            };
            if *role < 0.5 {
                continue;
            }
            pass.set_bind_group(0, &self.rows[*index].bind_group, &[]);
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
        // Pass 2: readability halo behind the glyphs (white outline,
        // `p5.z` carries its opacity).
        pass.set_pipeline(&self.read_pipeline);
        for item in &self.draw_items {
            match item {
                DrawItem::Row { index, .. } => {
                    pass.set_bind_group(0, &self.rows[*index].bind_group, &[]);
                }
                DrawItem::Trans { index } => {
                    if let Some(trans) = &self.rows[*index].trans {
                        pass.set_bind_group(0, &trans.bind_group, &[]);
                    } else {
                        continue;
                    }
                }
                DrawItem::Sun => continue,
            }
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
        // Pass 3: text. Current line uses the karaoke material, context rows
        // and translation lines use the plain mask material.
        for item in &self.draw_items {
            match item {
                DrawItem::Row { index, role } => {
                    pass.set_pipeline(if *role > 0.5 && *role < 1.5 {
                        &self.row_pipeline
                    } else {
                        &self.plain_pipeline
                    });
                    pass.set_bind_group(0, &self.rows[*index].bind_group, &[]);
                }
                DrawItem::Trans { index } => {
                    if let Some(trans) = &self.rows[*index].trans {
                        pass.set_pipeline(&self.plain_pipeline);
                        pass.set_bind_group(0, &trans.bind_group, &[]);
                    } else {
                        continue;
                    }
                }
                DrawItem::Sun => continue,
            }
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
    }

    fn row_index_at(&self, now: f64) -> usize {
        // Last row whose start <= now; 0 when before the first line.
        let mut current = 0;
        for (i, row) in self.rows.iter().enumerate() {
            if row.row.start <= now + 1e-6 {
                current = i;
            } else {
                break;
            }
        }
        current
    }
}

/// Karaoke fraction (0..1) across the current line: word timings when
/// available, linear across the line otherwise.
fn karaoke_progress(row: &LyricRow, now: f64) -> f64 {
    if row.words.is_empty() {
        let span = (row.end - row.start).max(0.001);
        return ((now - row.start) / span).clamp(0.0, 1.0);
    }
    let total: f64 = row.words.iter().map(|w| (w.end - w.start).max(0.0)).sum();
    if total <= 0.0 {
        return 0.0;
    }
    let mut done = 0.0;
    for word in &row.words {
        let span = (word.end - word.start).max(0.0);
        if now >= word.end {
            done += span;
        } else if now > word.start {
            done += (now - word.start).min(span);
            break;
        } else {
            break;
        }
    }
    (done / total).clamp(0.0, 1.0)
}

fn hash_f32(n: f32) -> f32 {
    let x = (n * 12.9898).sin() * 43758.5453;
    x - x.floor()
}

fn vertex_state<'a>(
    module: &'a wgpu::ShaderModule,
    entry: &'a str,
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
) -> wgpu::VertexState<'a> {
    wgpu::VertexState {
        module,
        entry_point: Some(entry),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        buffers,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn upload_mask(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    data: &[u8],
) -> wgpu::Texture {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    tex
}

/// Separable box blur approximating the original canvas glow.
fn blur(canvas: &AlphaCanvas, radius: u32, passes: u32) -> AlphaCanvas {
    let mut current = AlphaCanvas {
        width: canvas.width,
        height: canvas.height,
        data: canvas.data.clone(),
    };
    let (w, h) = (canvas.width as i32, canvas.height as i32);
    let r = radius as i32;
    for _ in 0..passes {
        let mut tmp = AlphaCanvas::new(current.width, current.height);
        // Horizontal.
        for y in 0..h {
            let mut acc = 0.0f32;
            let mut count = 0.0f32;
            for x in -r..=r {
                if x >= 0 && x < w {
                    acc += current.data[(y * w + x) as usize];
                    count += 1.0;
                }
            }
            for x in 0..w {
                tmp.data[(y * w + x) as usize] = if count > 0.0 { acc / count } else { 0.0 };
                let out_x = x - r;
                let in_x = x + r + 1;
                if out_x >= 0 && out_x < w {
                    acc -= current.data[(y * w + out_x) as usize];
                    count -= 1.0;
                }
                if in_x >= 0 && in_x < w {
                    acc += current.data[(y * w + in_x) as usize];
                    count += 1.0;
                }
            }
        }
        // Vertical.
        let mut out = AlphaCanvas::new(current.width, current.height);
        for x in 0..w {
            let mut acc = 0.0f32;
            let mut count = 0.0f32;
            for y in -r..=r {
                if y >= 0 && y < h {
                    acc += tmp.data[(y * w + x) as usize];
                    count += 1.0;
                }
            }
            for y in 0..h {
                out.data[(y * w + x) as usize] = if count > 0.0 { acc / count } else { 0.0 };
                let out_y = y - r;
                let in_y = y + r + 1;
                if out_y >= 0 && out_y < h {
                    acc -= tmp.data[(out_y * w + x) as usize];
                    count -= 1.0;
                }
                if in_y >= 0 && in_y < h {
                    acc += tmp.data[(in_y * w + x) as usize];
                    count += 1.0;
                }
            }
        }
        current = out;
    }
    current
}

/// Readability halo: a tight, steepened rim around the glyph edges (the
/// original canvas drew a dark stroke behind the text).
fn halo(canvas: &AlphaCanvas) -> AlphaCanvas {
    let blurred = blur(canvas, 2, 2);
    let mut out = AlphaCanvas::new(canvas.width, canvas.height);
    for (i, value) in blurred.data.iter().enumerate() {
        let rim = (value * 1.6).clamp(0.0, 1.0);
        let edge = (rim - canvas.data[i] * 0.85).max(0.0);
        out.data[i] = edge.min(1.0);
    }
    out
}

fn build_grid() -> (Vec<LyricVertex>, Vec<u16>) {
    let nx = GRID_X + 1;
    let ny = GRID_Y + 1;
    let mut verts = Vec::with_capacity((nx * ny) as usize);
    for y in 0..ny {
        for x in 0..nx {
            let u = x as f32 / GRID_X as f32;
            let v = y as f32 / GRID_Y as f32;
            verts.push(LyricVertex {
                pos: [u - 0.5, v - 0.5, 0.0],
                uv: [u, v],
            });
        }
    }
    let mut indices = Vec::with_capacity((GRID_X * GRID_Y * 6) as usize);
    for y in 0..GRID_Y {
        for x in 0..GRID_X {
            let i = y * nx + x;
            indices.extend_from_slice(&[
                i as u16,
                (i + 1) as u16,
                (i + nx) as u16,
                (i + 1) as u16,
                (i + nx + 1) as u16,
                (i + nx) as u16,
            ]);
        }
    }
    (verts, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(start: f64, end: f64, words: &[(f64, f64)]) -> LyricRow {
        LyricRow {
            text: "test".to_string(),
            translation: None,
            start,
            end,
            words: words
                .iter()
                .map(|(s, e)| LyricWord {
                    text: "w".to_string(),
                    start: *s,
                    end: *e,
                })
                .collect(),
        }
    }

    #[test]
    fn karaoke_linear_progress() {
        let r = row(10.0, 14.0, &[]);
        assert!((karaoke_progress(&r, 10.0) - 0.0).abs() < 1e-9);
        assert!((karaoke_progress(&r, 12.0) - 0.5).abs() < 1e-9);
        assert!((karaoke_progress(&r, 14.0) - 1.0).abs() < 1e-9);
        assert!((karaoke_progress(&r, 20.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn karaoke_word_progress() {
        let r = row(0.0, 4.0, &[(0.0, 1.0), (1.0, 2.0), (2.0, 4.0)]);
        // Halfway through word two: (1 + 0.5) / 4.
        assert!((karaoke_progress(&r, 1.5) - 0.375).abs() < 1e-9);
        assert!((karaoke_progress(&r, 3.0) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn grid_indices_in_range() {
        let (verts, indices) = build_grid();
        assert_eq!(verts.len(), ((GRID_X + 1) * (GRID_Y + 1)) as usize);
        assert_eq!(indices.len(), (GRID_X * GRID_Y * 6) as usize);
        let max = verts.len() as u16;
        assert!(indices.iter().all(|i| *i < max));
    }

    #[test]
    fn halo_has_edge_response() {
        let mut canvas = AlphaCanvas::new(32, 32);
        for y in 12..20 {
            for x in 12..20 {
                canvas.add_pixel(x, y, 1.0);
            }
        }
        let h = halo(&canvas);
        let rim = h.data[(12 * 32 + 16) as usize];
        assert!(rim >= 0.0 && rim <= 1.0);
        // Interior pixels keep a low halo (the stroke ring is at the border).
        assert!(h.data[(16 * 32 + 16) as usize] < 0.95);
    }
}
fn smoothstep01(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
