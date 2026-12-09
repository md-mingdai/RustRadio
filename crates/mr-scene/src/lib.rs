//! GPU scene runtime for RustRadio.
//!
//! M1 draws the splash and the first real scene slice: the album-background
//! star field plus the "emily / silk" cover-particle stage. Later milestones
//! add the remaining presets, the skull point cloud, the lyric stage, the
//! playlist shelf and the glass blur chain.

pub mod beat_camera;
pub mod camera;
pub mod cover;
pub mod lyrics;
pub mod shelf;
pub mod text;

pub use beat_camera::BeatCamera;
pub use camera::OrbitCamera;
pub use cover::CoverPixels;
pub use lyrics::{LyricPayload, LyricRow, LyricStage, LyricWord};
pub use shelf::{
    pose_model, pose_model_in, project_model, project_pose, project_quad, quad_model, ShelfCanvas,
    ShelfFrame, ShelfGroup, ShelfQuad, ShelfStage, ShelfTexture,
};

use std::sync::Arc;

use glam::{Mat4, Vec3};
use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt as _;
use egui_wgpu::{CallbackResources, CallbackTrait, RenderState, ScreenDescriptor};

pub const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Intermediate format for the glass blur chain.
/// 4× MSAA for the offscreen scene (particles, lyric planes, glass panels):
/// egui content is already tessellated with feathering, the wgpu scene was
/// the aliased half of the UI.
pub(crate) const SCENE_SAMPLES: u32 = 4;

/// Runtime MSAA sample count for the scene pass. Defaults to 4×; the
/// `RUST_RADIO_SCENE_MSAA=1|2|4` override lets low-VRAM machines trade the
/// 4× HDR multisample targets for memory (the failure this guards against is
/// wgpu "Out of Memory" while allocating the scene attachments).
pub fn scene_samples() -> u32 {
    std::env::var("RUST_RADIO_SCENE_MSAA")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| matches!(n, 1 | 2 | 4))
        .unwrap_or(SCENE_SAMPLES)
}

const GLASS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Max glass panels per frame, and the uniform slot stride (wgpu's minimum
/// dynamic-offset alignment is 256). Each slot holds one `GlassUniform`.
const GLASS_SLOTS: usize = 32;
const GLASS_SLOT: usize = 256;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

const COVER_SIZE: u32 = 512;
const EDGE_SIZE: u32 = 256;
const DOT_SIZE: u32 = 64;
const DEFAULT_GRID: u32 = 183;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SceneMode {
    Splash,
    Main,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AudioLevels {
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub beat: f32,
    pub energy: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct SceneFx {
    pub intensity: f32,
    pub point_scale: f32,
    pub speed: f32,
    pub twist: f32,
    pub color_boost: f32,
    pub scatter: f32,
    pub depth: f32,
    pub tint: [f32; 3],
    pub tint_strength: f32,
    pub particle_dim: f32,
    pub backdrop_adapt: f32,
    pub cover_resolution: f32,
    pub bg_fade: f32,
    pub color_mix: f32,
    pub has_cover: f32,
    /// Short bright pulse played on preset switches (original `uBurstAmt`,
    /// authored on the CPU and decayed every frame). 0..1.
    pub burst: f32,
    /// Extra multiplier for the silk depth displacement (original `uAiBoost`:
    /// it ramps 0 -> 1 once AI depth is available). The Rust scene keeps it at
    /// 1.0 so the previous silk depth look is preserved.
    pub ai_boost: f32,
}

impl Default for SceneFx {
    fn default() -> Self {
        Self {
            intensity: 0.85,
            point_scale: 1.35,
            speed: 1.0,
            twist: 0.0,
            color_boost: 1.1,
            scatter: 0.0,
            depth: 0.2,
            tint: [0.62, 0.72, 0.81],
            tint_strength: 0.0,
            particle_dim: 1.0,
            backdrop_adapt: 0.72,
            cover_resolution: 1.55,
            bg_fade: 0.2,
            color_mix: 1.0,
            has_cover: 1.0,
            burst: 0.0,
            ai_boost: 1.0,
        }
    }
}

#[derive(Clone)]
pub struct SceneFrame {
    pub mode: SceneMode,
    pub time: f32,
    pub camera: OrbitCamera,
    pub audio: AudioLevels,
    pub fx: SceneFx,
    pub cover: Option<Arc<CoverPixels>>,
    /// Karaoke lyric sheet for the 3D stage; uploaded only when `rev` changes.
    pub lyrics: Option<Arc<LyricPayload>>,
    pub star_opacity: f32,
    pub preset: u32,
    /// Window corner radius in logical points (`0` = square). The original
    /// clips its shell with `inset(0 round 34px)`; maximised/fullscreen is 0.
    pub window_radius: f32,
    /// Particle-group rotation (original `particles.rotation.x/y`, radians),
    /// driven by the drag spin inertia in the app.
    pub particle_rot: [f32; 2],
    /// Pointer position in normalised device coords (-1..1, +y up), used for
    /// the cover-particle dent (`particleLocalPointFromNdc`). `None` when the
    /// pointer is outside the window or over the UI.
    pub pointer_ndc: Option<[f32; 2]>,
    /// Liquid-glass panels to composite over the scene this frame
    /// (`public/index.html` `mineradio-*-glass-filter`).
    pub glass: Vec<GlassPanel>,
    /// 3D playlist shelf (textured cards / detail panel in world space).
    pub shelf: Option<shelf::ShelfFrame>,
}

/// One glass surface, in logical points relative to the scene rect.
#[derive(Clone, Copy, Debug)]
pub struct GlassPanel {
    pub rect: [f32; 4],
    pub radius: f32,
    /// Chroma spread in px (`controlGlassChromaticOffset / 140 * 22`).
    pub chroma: f32,
    pub saturate: f32,
    pub brightness: f32,
    /// Glass wash (rgb, alpha), the `--saved-panel-glass-bg` equivalent.
    pub wash: [f32; 4],
    /// Rim highlight strength (1 = the original's inset white rims).
    pub rim: f32,
    /// Extra backdrop blur radius in px for the plain `blur(Npx)` panels
    /// (search results, toasts, playlist panel). 0 keeps the sharp SVG-filter
    /// refraction used by the player bar and search box.
    pub soft: f32,
    /// Whole-element opacity (the original's `.91` on the player bar).
    pub opacity: f32,
}

impl Default for SceneFrame {
    fn default() -> Self {
        Self {
            mode: SceneMode::Splash,
            time: 0.0,
            camera: OrbitCamera::default(),
            audio: AudioLevels::default(),
            fx: SceneFx::default(),
            cover: None,
            lyrics: None,
            star_opacity: 0.34,
            preset: 0,
            window_radius: 0.0,
            particle_rot: [0.0, 0.0],
            pointer_ndc: None,
            glass: Vec::new(),
            shelf: None,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct FrameUniform {
    resolution: [f32; 2],
    time: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct BgUniform {
    resolution: [f32; 2],
    time: f32,
    bass: f32,
    treble: f32,
    beat: f32,
    opacity: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct BlitUniform {
    params: [f32; 4],
}

/// Mirror of the `Globals` uniform block in `particles.wgsl`.
///
/// Layout is std140-style: a `mat4x4` followed by 4-float (16-byte) groups so
/// the WGSL and Rust layouts match byte for byte. Offsets (bytes):
///   0    view_proj
///   64   resolution | time | pixel
///   80   bass | mid | treble | beat
///   96   energy | intensity | depth | point_scale
///   112  speed | twist | color_boost | scatter
///   128  cover_res | bg_fade | color_mix | has_cover
///   144  has_depth | edge_enabled | particle_dim | alpha
///   160  backdrop_adapt | ripple_count | tint_strength | _pad0
///   176  tint
///   192  preset | burst | vinyl_spin | ai_boost
///   208  mouse_xy (vec2) | mouse_active | hand_active
///   224  hand_xy (vec2) | gesture_grip | _pad1
///   240  vec4 particle_spin (x, y radians; z/w reserved)
///   total 256 bytes (multiple of 16)
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct ParticleUniform {
    view_proj: [[f32; 4]; 4], // 0
    resolution: [f32; 2],     // 64
    time: f32,                // 72
    pixel: f32,               // 76
    bass: f32,                // 80
    mid: f32,                 // 84
    treble: f32,              // 88
    beat: f32,                // 92
    energy: f32,              // 96
    intensity: f32,           // 100
    depth: f32,               // 104
    point_scale: f32,         // 108
    speed: f32,               // 112
    twist: f32,               // 116
    color_boost: f32,         // 120
    scatter: f32,             // 124
    cover_res: f32,           // 128
    bg_fade: f32,             // 132
    color_mix: f32,           // 136
    has_cover: f32,           // 140
    has_depth: f32,           // 144
    edge_enabled: f32,        // 148
    particle_dim: f32,        // 152
    alpha: f32,               // 156
    backdrop_adapt: f32,      // 160
    ripple_count: f32,        // 164 (kept for layout, shader treats ripples as 0)
    tint_strength: f32,       // 168
    _pad0: f32,               // 172
    tint: [f32; 4],           // 176
    preset: f32,              // 192
    burst: f32,               // 196
    vinyl_spin: f32,          // 200
    ai_boost: f32,            // 204
    mouse_xy: [f32; 2],       // 208
    mouse_active: f32,        // 216
    hand_active: f32,         // 220
    hand_xy: [f32; 2],        // 224
    gesture_grip: f32,        // 232
    _pad1: f32,               // 236
    particle_spin: [f32; 4],  // 240 (group rotation x/y, original
                              //      `particles.rotation`, radians)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct ParticleInstance {
    pos: [f32; 3],
    uv: [f32; 2],
    rand: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct SkullVertex {
    pos: [f32; 3],
    kind: f32,
    seed: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct SkullUniform {
    view_proj: [[f32; 4]; 4],
    time: f32,
    bass: f32,
    beat: f32,
    intensity: f32,
    opacity: f32,
    point_scale: f32,
    pixel: f32,
    jaw_open: f32,
    resolution: [f32; 2],
    _pad0: f32,
    _pad1: f32,
    tint: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct GlassBlurUniform {
    dir: [f32; 2],
    texel: [f32; 2],
}

/// Mirrors `GlassUniform` in `glass.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct GlassUniform {
    rect: [f32; 4],
    params: [f32; 4],
    wash: [f32; 4],
    tone: [f32; 4],
    misc: [f32; 4],
}

impl GlassUniform {
    fn zeroed() -> Self {
        Self {
            rect: [0.0; 4],
            params: [1.0, 1.0, 12.0, 7.86],
            wash: [0.0, 0.0, 0.0, 0.10],
            tone: [1.8, 1.16, 1.0, 0.0],
            misc: [1.0, 0.0, 0.0, 0.0],
        }
    }
}

pub struct SceneResources {
    size: [u32; 2],
    scene_tex: wgpu::Texture,
    scene_view: wgpu::TextureView,
    /// Multisampled colour target; the scene passes render here and resolve
    /// into `scene_tex`, which the blit/glass passes sample.
    scene_msaa_view: wgpu::TextureView,
    depth_tex: wgpu::Texture,
    depth_view: wgpu::TextureView,

    sampler: wgpu::Sampler,
    blit_bgl: wgpu::BindGroupLayout,
    blit_pipeline: wgpu::RenderPipeline,
    blit_bg: wgpu::BindGroup,
    /// Window corner radius (physical px); 0 disables the rounded mask.
    window_radius: f32,
    blit_uniform: wgpu::Buffer,

    splash_pipeline: wgpu::RenderPipeline,
    splash_bg: wgpu::BindGroup,
    splash_uniform: wgpu::Buffer,

    bg_pipeline: wgpu::RenderPipeline,
    bg_bg: wgpu::BindGroup,
    bg_uniform: wgpu::Buffer,

    particle_pipeline: wgpu::RenderPipeline,
    particle_bgl: wgpu::BindGroupLayout,
    particle_bg: wgpu::BindGroup,
    particle_uniform: wgpu::Buffer,
    particle_buffer: wgpu::Buffer,
    particle_count: u32,

    skull_pipeline: wgpu::RenderPipeline,
    skull_bg: wgpu::BindGroup,
    skull_uniform: wgpu::Buffer,
    skull_buffer: wgpu::Buffer,
    skull_count: u32,

    cover_tex: wgpu::Texture,
    cover_view: wgpu::TextureView,
    prev_tex: wgpu::Texture,
    prev_view: wgpu::TextureView,
    edge_tex: wgpu::Texture,
    edge_view: wgpu::TextureView,
    dot_tex: wgpu::Texture,
    dot_view: wgpu::TextureView,
    cover_rev: u64,
    last_cover: Vec<u8>,

    /// MSAA count chosen at startup (`RUST_RADIO_SCENE_MSAA`).
    pub(crate) samples: u32,
    /// Full surface size (physical pixels) and the scene target scale when the
    /// pixel budget caps the offscreen resolution.
    surface: [u32; 2],
    pub(crate) scene_scale: f32,

    /// 3D lyric stage, fed through `SceneFrame::lyrics`.
    pub(crate) lyric_stage: lyrics::LyricStage,
    pub(crate) shelf_stage: shelf::ShelfStage,

    // --- liquid glass ------------------------------------------------------
    /// Half-resolution ping-pong pair holding the blurred backdrop.
    glass_a_tex: wgpu::Texture,
    glass_a_view: wgpu::TextureView,
    glass_b_tex: wgpu::Texture,
    glass_b_view: wgpu::TextureView,
    glass_size: [u32; 2],
    blur_bgl: wgpu::BindGroupLayout,
    blur_pipeline: wgpu::RenderPipeline,
    blur_uniform_h: wgpu::Buffer,
    blur_uniform_v: wgpu::Buffer,
    blur_bg_a: wgpu::BindGroup,
    blur_bg_b: wgpu::BindGroup,
    glass_bgl: wgpu::BindGroupLayout,
    glass_pipeline: wgpu::RenderPipeline,
    glass_uniform: wgpu::Buffer,
    glass_bg: wgpu::BindGroup,
}

pub fn install(
    renderer: &mut egui_wgpu::Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target_format: wgpu::TextureFormat,
) {
    renderer
        .callback_resources
        .insert(SceneResources::new(device, queue, target_format));
}

/// Reads the installed [`LyricStage`] back out (diagnostics in `mr-shot`).
pub fn with_lyric_stage<R>(
    renderer: &mut egui_wgpu::Renderer,
    f: impl FnOnce(&mut lyrics::LyricStage) -> R,
) -> Option<R> {
    renderer
        .callback_resources
        .get_mut::<SceneResources>()
        .map(|resources| f(&mut resources.lyric_stage))
}

pub fn install_in_render_state(rs: &RenderState) {
    let mut renderer = rs.renderer.write();
    install(&mut renderer, &rs.device, &rs.queue, rs.target_format);
}

impl SceneResources {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, target_format: wgpu::TextureFormat) -> Self {
        let samples = scene_samples();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mr.linear.clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            // The glass shader samples the backdrop well outside the panel
            // (blur radius + refraction offsets), so clamp instead of the
            // default (which is ClampToEdge already, kept explicit here).
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        // --- blit pipeline (scene texture -> egui pass) ---
        let blit_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.blit.bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.blit"),
            source: wgpu::ShaderSource::Wgsl(include_str!("blit.wgsl").into()),
        });
        let blit_layout = pipeline_layout(device, "mr.blit.layout", &[Some(&blit_bgl)]);
        let blit_targets = [Some(wgpu::ColorTargetState {
            format: target_format,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.blit.pipeline"),
            layout: Some(&blit_layout),
            vertex: vertex_state(&blit_shader, "vs_main", &[]),
            fragment: Some(fragment_state(&blit_shader, "fs_main", &blit_targets)),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let (scene_tex, scene_view, scene_msaa_view) =
            create_scene_target(device, 16, 16, samples);
        let (depth_tex, depth_view) = create_depth_target(device, 16, 16, samples);
        let blit_uniform = create_uniform_buffer(
            device,
            "mr.blit.uniform",
            &BlitUniform {
                params: [0.0, 0.0, 0.0, 0.0],
            },
        );
        let blit_bg = make_blit_bg(device, &blit_bgl, &scene_view, &sampler, &blit_uniform);

        // --- splash pipeline ---
        let splash_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.splash"),
            source: wgpu::ShaderSource::Wgsl(include_str!("splash.wgsl").into()),
        });
        let splash_bgl = uniform_bgl(device, "mr.splash.bgl");
        let splash_layout = pipeline_layout(device, "mr.splash.layout", &[Some(&splash_bgl)]);
        let splash_targets = [Some(wgpu::ColorTargetState {
            format: SCENE_FORMAT,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let splash_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.splash.pipeline"),
            layout: Some(&splash_layout),
            vertex: vertex_state(&splash_shader, "vs_main", &[]),
            fragment: Some(fragment_state(&splash_shader, "fs_main", &splash_targets)),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let splash_uniform = create_uniform_buffer(
            device,
            "mr.splash.uniform",
            &FrameUniform {
                resolution: [0.0; 2],
                time: 0.0,
                _pad: 0.0,
            },
        );
        let splash_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mr.splash.bg"),
            layout: &splash_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: splash_uniform.as_entire_binding(),
            }],
        });

        // --- background pipeline ---
        let bg_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.background"),
            source: wgpu::ShaderSource::Wgsl(include_str!("background.wgsl").into()),
        });
        let bg_bgl = uniform_bgl(device, "mr.background.bgl");
        let bg_layout = pipeline_layout(device, "mr.background.layout", &[Some(&bg_bgl)]);
        let bg_targets = [Some(wgpu::ColorTargetState {
            format: SCENE_FORMAT,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let bg_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.background.pipeline"),
            layout: Some(&bg_layout),
            vertex: vertex_state(&bg_shader, "vs_main", &[]),
            fragment: Some(fragment_state(&bg_shader, "fs_main", &bg_targets)),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(always_depth()),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let bg_uniform = create_uniform_buffer(
            device,
            "mr.background.uniform",
            &BgUniform {
                resolution: [0.0; 2],
                time: 0.0,
                bass: 0.0,
                treble: 0.0,
                beat: 0.0,
                opacity: 0.34,
                _pad0: 0.0,
                _pad1: 0.0,
                _pad2: 0.0,
            },
        );
        let bg_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mr.background.bg"),
            layout: &bg_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: bg_uniform.as_entire_binding(),
            }],
        });

        // --- cover-particle pipeline ---
        let particle_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.particles"),
            source: wgpu::ShaderSource::Wgsl(include_str!("particles.wgsl").into()),
        });
        let particle_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.particles.bgl"),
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
                texture_bgl_entry(1),
                texture_bgl_entry(2),
                texture_bgl_entry(3),
                texture_bgl_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let particle_layout =
            pipeline_layout(device, "mr.particles.layout", &[Some(&particle_bgl)]);
        let particle_attrs = [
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
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 20,
                shader_location: 2,
            },
        ];
        let particle_vb = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ParticleInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &particle_attrs,
        };
        let particle_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.particles.pipeline"),
            layout: Some(&particle_layout),
            vertex: vertex_state(&particle_shader, "vs_main", &[Some(particle_vb)]),
            fragment: Some(wgpu::FragmentState {
                module: &particle_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(always_depth()),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });

        let instances = build_particle_instances(DEFAULT_GRID);
        let particle_count = instances.len() as u32;
        let particle_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mr.particles.instances"),
            contents: bytemuck::cast_slice(&instances),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });
        let zero_particle: ParticleUniform = bytemuck::Zeroable::zeroed();
        let particle_uniform =
            create_uniform_buffer(device, "mr.particles.uniform", &zero_particle);

        let skull_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.skull"),
            source: wgpu::ShaderSource::Wgsl(include_str!("skull.wgsl").into()),
        });
        let skull_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.skull.bgl"),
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
                texture_bgl_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let skull_layout = pipeline_layout(device, "mr.skull.layout", &[Some(&skull_bgl)]);
        let skull_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 16,
                shader_location: 2,
            },
        ];
        let skull_vb = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SkullVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &skull_attrs,
        };
        let skull_targets = [Some(wgpu::ColorTargetState {
            format: SCENE_FORMAT,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let skull_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.skull.pipeline"),
            layout: Some(&skull_layout),
            vertex: vertex_state(&skull_shader, "vs_main", &[Some(skull_vb)]),
            fragment: Some(fragment_state(&skull_shader, "fs_main", &skull_targets)),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let zero_skull: SkullUniform = bytemuck::Zeroable::zeroed();
        let skull_uniform = create_uniform_buffer(device, "mr.skull.uniform", &zero_skull);
        let skull_vertices = build_skull_vertices();
        let skull_count = skull_vertices.len() as u32;
        let skull_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mr.skull.points"),
            contents: bytemuck::cast_slice(&skull_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });

        // --- textures ---
        let (cover_tex, cover_view) = create_rgba_texture(device, "mr.cover", COVER_SIZE, COVER_SIZE);
        let (prev_tex, prev_view) = create_rgba_texture(device, "mr.cover.prev", COVER_SIZE, COVER_SIZE);
        let (edge_tex, edge_view) = create_rgba_texture(device, "mr.cover.edge", EDGE_SIZE, EDGE_SIZE);
        let (dot_tex, dot_view) = create_rgba_texture(device, "mr.dot", DOT_SIZE, DOT_SIZE);
        let dot = cover::dot_texture(DOT_SIZE);
        write_rgba(queue, &dot_tex, DOT_SIZE, DOT_SIZE, &dot);
        let zeros = vec![0u8; (COVER_SIZE * COVER_SIZE * 4) as usize];
        write_rgba(queue, &cover_tex, COVER_SIZE, COVER_SIZE, &zeros);
        write_rgba(queue, &prev_tex, COVER_SIZE, COVER_SIZE, &zeros);
        let edge_zeros = vec![0u8; (EDGE_SIZE * EDGE_SIZE * 4) as usize];
        write_rgba(queue, &edge_tex, EDGE_SIZE, EDGE_SIZE, &edge_zeros);

        let particle_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mr.particles.bg"),
            layout: &particle_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: particle_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&cover_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&prev_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&edge_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&dot_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let skull_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mr.skull.bg"),
            layout: &skull_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: skull_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&dot_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        // --- liquid glass: blur chain + refraction pass --------------------
        let blur_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.glass.blur"),
            source: wgpu::ShaderSource::Wgsl(include_str!("glass_blur.wgsl").into()),
        });
        let glass_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.glass"),
            source: wgpu::ShaderSource::Wgsl(include_str!("glass.wgsl").into()),
        });
        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.glass.blur.bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_bgl_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let blur_layout = pipeline_layout(device, "mr.glass.blur.layout", &[Some(&blur_bgl)]);
        let blur_targets = [Some(wgpu::ColorTargetState {
            format: GLASS_FORMAT,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let blur_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.glass.blur.pipeline"),
            layout: Some(&blur_layout),
            vertex: vertex_state(&blur_shader, "vs_main", &[]),
            fragment: Some(fragment_state(&blur_shader, "fs_main", &blur_targets)),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let blur_uniform_h = create_uniform_buffer(
            device,
            "mr.glass.blur.uniform.h",
            &GlassBlurUniform {
                dir: [1.0, 0.0],
                texel: [0.0, 0.0],
            },
        );
        let blur_uniform_v = create_uniform_buffer(
            device,
            "mr.glass.blur.uniform.v",
            &GlassBlurUniform {
                dir: [0.0, 1.0],
                texel: [0.0, 0.0],
            },
        );
        let (glass_a_tex, glass_a_view) = create_glass_target(device, 16, 16);
        let (glass_b_tex, glass_b_view) = create_glass_target(device, 16, 16);
        let blur_bg_a = make_blur_bg(device, &blur_bgl, &scene_view, &blur_uniform_h, &sampler);
        let blur_bg_b = make_blur_bg(device, &blur_bgl, &glass_a_view, &blur_uniform_v, &sampler);

        let glass_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.glass.bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<GlassUniform>() as u64,
                        ),
                    },
                    count: None,
                },
                texture_bgl_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let glass_layout = pipeline_layout(device, "mr.glass.layout", &[Some(&glass_bgl)]);
        let glass_targets = [Some(wgpu::ColorTargetState {
            format: SCENE_FORMAT,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let glass_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.glass.pipeline"),
            layout: Some(&glass_layout),
            vertex: vertex_state(&glass_shader, "vs_main", &[]),
            fragment: Some(fragment_state(&glass_shader, "fs_main", &glass_targets)),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        // One 256-byte slot per panel, addressed with dynamic offsets: the
        // slots are padded, so a `[GlassUniform; N]` array (80 bytes apart)
        // cannot be uploaded as-is.
        let mut slots = vec![0u8; GLASS_SLOTS * GLASS_SLOT];
        let zero = GlassUniform::zeroed();
        let bytes = bytemuck::bytes_of(&zero);
        for i in 0..GLASS_SLOTS {
            slots[i * GLASS_SLOT..i * GLASS_SLOT + bytes.len()].copy_from_slice(bytes);
        }
        let glass_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mr.glass.uniform"),
            contents: &slots,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let glass_bg = make_glass_bg(device, &glass_bgl, &glass_b_view, &glass_uniform, &sampler);

        Self {
            size: [16, 16],
            scene_tex,
            scene_view,
            scene_msaa_view,
            depth_tex,
            depth_view,
            sampler,
            blit_bgl,
            blit_pipeline,
            blit_bg,
            window_radius: 0.0,
            samples,
            surface: [0, 0],
            scene_scale: 1.0,
            blit_uniform,
            splash_pipeline,
            splash_bg,
            splash_uniform,
            bg_pipeline,
            bg_bg,
            bg_uniform,
            particle_pipeline,
            particle_bgl,
            particle_bg,
            particle_uniform,
            particle_buffer,
            particle_count,
            skull_pipeline,
            skull_bg,
            skull_uniform,
            skull_buffer,
            skull_count,
            cover_tex,
            cover_view,
            prev_tex,
            prev_view,
            edge_tex,
            edge_view,
            dot_tex,
            dot_view,
            cover_rev: 0,
            last_cover: vec![0u8; (COVER_SIZE * COVER_SIZE * 4) as usize],
            lyric_stage: lyrics::LyricStage::new(device, target_format, samples),
            shelf_stage: shelf::ShelfStage::new(device, target_format, samples),
            glass_a_tex,
            glass_a_view,
            glass_b_tex,
            glass_b_view,
            glass_size: [16, 16],
            blur_bgl,
            blur_pipeline,
            blur_uniform_h,
            blur_uniform_v,
            blur_bg_a,
            blur_bg_b,
            glass_bgl,
            glass_pipeline,
            glass_uniform,
            glass_bg,
        }
    }

    fn ensure_size(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let surface = [width.max(1), height.max(1)];
        if self.surface == surface {
            return;
        }
        // Pixel budget: the 4× HDR scene attachments are the app's largest
        // GPU allocations. Cap the offscreen resolution on huge displays and
        // retry smaller when the driver reports Out of Memory instead of
        // letting wgpu's default error handler panic the process.
        let max_pixels: u64 = std::env::var("RUST_RADIO_SCENE_MAX_PIXELS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|v| *v >= 200_000)
            .unwrap_or(3_686_400);
        let pixels = surface[0] as u64 * surface[1] as u64;
        let mut scale = if pixels > max_pixels {
            (max_pixels as f64 / pixels as f64).sqrt()
        } else {
            1.0
        };
        let scaled = |scale: f64| -> [u32; 2] {
            [
                ((surface[0] as f64 * scale).round() as u32).max(1),
                ((surface[1] as f64 * scale).round() as u32).max(1),
            ]
        };
        let mut size = scaled(scale);
        let mut allocated = None;
        for attempt in 0..4 {
            let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let target = create_scene_target(device, size[0], size[1], self.samples);
            let depth = create_depth_target(device, size[0], size[1], self.samples);
            let pending = scope.pop();
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            let error = pollster::block_on(pending);
            if error.is_none() {
                allocated = Some((target, depth));
                break;
            }
            tracing::warn!(
                ?error,
                attempt,
                width = size[0],
                height = size[1],
                "scene target allocation failed; shrinking"
            );
            scale *= 0.66;
            size = scaled(scale);
        }
        let ((tex, view, msaa_view), (dtex, dview)) = if let Some(v) = allocated {
            v
        } else {
            // Absolute last resort: keep the shell usable at a tiny target.
            scale = 320.0 / surface[0] as f64;
            size = scaled(scale);
            let target = create_scene_target(device, size[0], size[1], self.samples);
            let depth = create_depth_target(device, size[0], size[1], self.samples);
            (target, depth)
        };
        tracing::info!(
            surface = ?surface,
            target = ?size,
            scale,
            samples = self.samples,
            "scene target sized"
        );
        self.scene_tex = tex;
        self.scene_view = view;
        self.scene_msaa_view = msaa_view;
        self.depth_tex = dtex;
        self.depth_view = dview;
        self.size = size;
        self.surface = surface;
        self.scene_scale = (size[0] as f32 / surface[0] as f32).clamp(0.01, 1.0);
        self.blit_bg = make_blit_bg(
            device,
            &self.blit_bgl,
            &self.scene_view,
            &self.sampler,
            &self.blit_uniform,
        );
        // Half resolution: the glass only ever samples a blurred backdrop, and
        // two full-size Rgba16Float targets would cost ~90 MB at 2× DPI.
        let gw = (size[0] / 2).max(1);
        let gh = (size[1] / 2).max(1);
        let (a_tex, a_view) = create_glass_target(device, gw, gh);
        let (b_tex, b_view) = create_glass_target(device, gw, gh);
        self.glass_a_tex = a_tex;
        self.glass_a_view = a_view;
        self.glass_b_tex = b_tex;
        self.glass_b_view = b_view;
        self.glass_size = [gw, gh];
        self.blur_bg_a = make_blur_bg(device, &self.blur_bgl, &self.scene_view, &self.blur_uniform_h, &self.sampler);
        self.blur_bg_b = make_blur_bg(device, &self.blur_bgl, &self.glass_a_view, &self.blur_uniform_v, &self.sampler);
        self.glass_bg = make_glass_bg(device, &self.glass_bgl, &self.glass_b_view, &self.glass_uniform, &self.sampler);
    }

    fn upload_cover(&mut self, queue: &wgpu::Queue, cover: &CoverPixels) {
        if cover.rev == self.cover_rev || cover.width != COVER_SIZE || cover.height != COVER_SIZE {
            return;
        }
        let first = self.cover_rev == 0;
        if !first && self.last_cover.len() == cover.rgba.len() {
            write_rgba(queue, &self.prev_tex, COVER_SIZE, COVER_SIZE, &self.last_cover);
        }
        write_rgba(queue, &self.cover_tex, COVER_SIZE, COVER_SIZE, &cover.rgba);
        if first {
            write_rgba(queue, &self.prev_tex, COVER_SIZE, COVER_SIZE, &cover.rgba);
        }
        self.last_cover.clear();
        self.last_cover.extend_from_slice(&cover.rgba);
        let edge = cover::edge_texture(cover, EDGE_SIZE);
        write_rgba(queue, &self.edge_tex, EDGE_SIZE, EDGE_SIZE, &edge);
        self.cover_rev = cover.rev;
    }
}

pub struct SceneCallback {
    pub frame: Arc<SceneFrame>,
}

impl SceneCallback {
    pub fn new(frame: SceneFrame) -> Self {
        Self {
            frame: Arc::new(frame),
        }
    }
}

impl CallbackTrait for SceneCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let res = resources
            .get_mut::<SceneResources>()
            .expect("mr_scene::install not called");
        res.ensure_size(device, screen.size_in_pixels[0], screen.size_in_pixels[1]);
        // Window corner mask: the radius arrives in logical points.
        let px_per_point = screen.pixels_per_point;
        // Glass rects are logical points → scene-target pixels (the offscreen
        // target may be capped below the surface resolution).
        let scale = px_per_point * res.scene_scale;
        res.window_radius = (self.frame.window_radius * px_per_point).max(0.0);
        queue.write_buffer(
            &res.blit_uniform,
            0,
            bytemuck::bytes_of(&BlitUniform {
                params: [
                    screen.size_in_pixels[0] as f32,
                    screen.size_in_pixels[1] as f32,
                    res.window_radius,
                    0.0,
                ],
            }),
        );
        if let Some(cover) = &self.frame.cover {
            res.upload_cover(queue, cover);
        }

        let width = res.size[0] as f32;
        let height = res.size[1] as f32;
        let aspect = width / height.max(1.0);

        match self.frame.mode {
            SceneMode::Splash => {
                queue.write_buffer(
                    &res.splash_uniform,
                    0,
                    bytemuck::bytes_of(&FrameUniform {
                        resolution: [width, height],
                        time: self.frame.time,
                        _pad: 0.0,
                    }),
                );
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("mr.splash.pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &res.scene_msaa_view,
                        depth_slice: None,
                        resolve_target: Some(&res.scene_view),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&res.splash_pipeline);
                pass.set_bind_group(0, &res.splash_bg, &[]);
                pass.draw(0..3, 0..1);
            }
            SceneMode::Main => {
                let audio = self.frame.audio;
                let fx = self.frame.fx;
                queue.write_buffer(
                    &res.bg_uniform,
                    0,
                    bytemuck::bytes_of(&BgUniform {
                        resolution: [width, height],
                        time: self.frame.time,
                        bass: audio.bass,
                        treble: audio.treble,
                        beat: audio.beat,
                        opacity: self.frame.star_opacity,
                        _pad0: 0.0,
                        _pad1: 0.0,
                        _pad2: 0.0,
                    }),
                );
                let vp = self.frame.camera.view_proj(aspect);
                // Original main loop integrates `uVinylSpin += dt * (0.40 +
                // smoothBass * 0.09) * max(0.05, speed)` and wraps at TAU. We
                // have no per-frame accumulator here, so derive it from the
                // scene clock with the instant bass value (good enough for the
                // record's slow rotation).
                let pointer_hit = self.frame.pointer_ndc.and_then(|ndc| {
                    crate::camera::particle_pointer_local(
                        &self.frame.camera,
                        aspect,
                        self.frame.particle_rot,
                        ndc,
                    )
                });
                let spin_speed = (0.40 + audio.bass * 0.09) * fx.speed.max(0.05);
                let vinyl_spin = (self.frame.time * spin_speed) % std::f32::consts::TAU;
                queue.write_buffer(
                    &res.particle_uniform,
                    0,
                    bytemuck::bytes_of(&ParticleUniform {
                        view_proj: vp.to_cols_array_2d(),
                        resolution: [width, height],
                        time: self.frame.time,
                        pixel: 1.0,
                        bass: audio.bass,
                        mid: audio.mid,
                        treble: audio.treble,
                        beat: audio.beat,
                        energy: audio.energy,
                        intensity: fx.intensity,
                        depth: fx.depth,
                        point_scale: fx.point_scale,
                        speed: fx.speed,
                        twist: fx.twist,
                        color_boost: fx.color_boost,
                        scatter: fx.scatter,
                        cover_res: fx.cover_resolution,
                        bg_fade: fx.bg_fade,
                        color_mix: fx.color_mix,
                        has_cover: fx.has_cover,
                        has_depth: 1.0,
                        edge_enabled: 1.0,
                        particle_dim: fx.particle_dim,
                        alpha: 0.96,
                        backdrop_adapt: fx.backdrop_adapt,
                        ripple_count: 0.0,
                        tint_strength: fx.tint_strength,
                        _pad0: 0.0,
                        tint: [fx.tint[0], fx.tint[1], fx.tint[2], 0.0],
                        preset: self.frame.preset.min(12) as f32,
                        burst: fx.burst,
                        vinyl_spin,
                        ai_boost: fx.ai_boost,
                        // Pointer dent: the original ray-casts the cursor
                        // onto the particle plane and pushes points within
                        // 1.0 unit toward the viewer (see the shader).
                        mouse_xy: pointer_hit.unwrap_or([-999.0, -999.0]),
                        mouse_active: if pointer_hit.is_some() { 1.0 } else { 0.0 },
                        hand_active: 0.0,
                        hand_xy: [-999.0, -999.0],
                        gesture_grip: 0.0,
                        _pad1: 0.0,
                        particle_spin: [
                            self.frame.particle_rot[0],
                            self.frame.particle_rot[1],
                            0.0,
                            0.0,
                        ],
                    }),
                );
                let skull_active = self.frame.preset == 6;
                if skull_active {
                    let jaw = (0.60
                        + (self.frame.time * 0.5).sin() * 0.05
                        + audio.bass * 0.06)
                        .clamp(0.52, 0.88);
                    let skull_vp = skull_view_proj(aspect);
                    queue.write_buffer(
                        &res.skull_uniform,
                        0,
                        bytemuck::bytes_of(&SkullUniform {
                            view_proj: skull_vp.to_cols_array_2d(),
                            time: self.frame.time,
                            bass: audio.bass,
                            beat: audio.beat,
                            intensity: fx.intensity,
                            opacity: 1.0,
                            point_scale: fx.point_scale,
                            pixel: 1.0,
                            jaw_open: jaw,
                            resolution: [width, height],
                            _pad0: 0.0,
                            _pad1: 0.0,
                            tint: [
                                fx.tint[0],
                                fx.tint[1],
                                fx.tint[2],
                                fx.tint_strength,
                            ],
                        }),
                    );
                }

                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("mr.scene.pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &res.scene_msaa_view,
                        depth_slice: None,
                        resolve_target: Some(&res.scene_view),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &res.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&res.bg_pipeline);
                pass.set_bind_group(0, &res.bg_bg, &[]);
                pass.draw(0..3, 0..1);
                if skull_active {
                    pass.set_pipeline(&res.skull_pipeline);
                    pass.set_bind_group(0, &res.skull_bg, &[]);
                    pass.set_vertex_buffer(0, res.skull_buffer.slice(..));
                    pass.draw(0..6, 0..res.skull_count);
                } else {
                    pass.set_pipeline(&res.particle_pipeline);
                    pass.set_bind_group(0, &res.particle_bg, &[]);
                    pass.set_vertex_buffer(0, res.particle_buffer.slice(..));
                    pass.draw(0..6, 0..res.particle_count);
                }
                // 3D lyric stage (original renderOrder 38-45): after the cover
                // particles, additive, no depth writes.
                if let Some(payload) = &self.frame.lyrics {
                    res.lyric_stage.set_payload(device, queue, payload);
                    res.lyric_stage.update(queue, payload, vp);
                    res.lyric_stage.render(&mut pass);
                }
                // 3D playlist shelf (original renderOrder 60+): textured
                // cards composited inside the same scene as the particles.
                if let Some(frame) = &self.frame.shelf {
                    res.shelf_stage.update(device, queue, frame, vp);
                    res.shelf_stage.render(&mut pass);
                }
            }
        }

        // --- liquid glass -------------------------------------------------
        // Blur the finished scene into the half-resolution ping-pong pair; the
        // per-panel refraction runs as `GlassCallback`s inserted into egui's
        // paint stream (so each panel sits at its own z-order), sampling the
        // texture prepared here. Always prepared in Main mode: it is two cheap
        // half-res passes and avoids a frame of latency.
        if self.frame.mode == SceneMode::Main {
            let gw = res.glass_size[0] as f32;
            let gh = res.glass_size[1] as f32;
            queue.write_buffer(
                &res.blur_uniform_h,
                0,
                bytemuck::bytes_of(&GlassBlurUniform {
                    dir: [1.0, 0.0],
                    // H samples the full-resolution scene target.
                    texel: [1.0 / width.max(1.0), 1.0 / height.max(1.0)],
                }),
            );
            queue.write_buffer(
                &res.blur_uniform_v,
                0,
                bytemuck::bytes_of(&GlassBlurUniform {
                    dir: [0.0, 1.0],
                    texel: [1.0 / gw.max(1.0), 1.0 / gh.max(1.0)],
                }),
            );
            // H: scene -> glass_a, V: glass_a -> glass_b.
            for (label, target, bg) in [
                ("mr.glass.blur.h", &res.glass_a_view, &res.blur_bg_a),
                ("mr.glass.blur.v", &res.glass_b_view, &res.blur_bg_b),
            ] {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&res.blur_pipeline);
                pass.set_bind_group(0, bg, &[]);
                pass.draw(0..3, 0..1);
            }

            // `GlassPanel` rects are in logical points; the scene target is in
            // physical pixels.
            let count = self.frame.glass.len().min(GLASS_SLOTS);
            for (i, panel) in self.frame.glass.iter().take(count).enumerate() {
                let offset = (i * GLASS_SLOT) as u64;
                let [x, y, w, h] = panel.rect;
                queue.write_buffer(
                    &res.glass_uniform,
                    offset,
                    bytemuck::bytes_of(&GlassUniform {
                        rect: [x * scale, y * scale, w * scale, h * scale],
                        params: [
                            width,
                            height,
                            panel.radius * scale,
                            panel.chroma * scale,
                        ],
                        wash: panel.wash,
                        tone: [panel.saturate, panel.brightness, panel.rim, panel.soft * scale],
                        misc: [panel.opacity, 0.0, 0.0, 0.0],
                    }),
                );
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mr.glass.pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &res.scene_msaa_view,
                    depth_slice: None,
                    resolve_target: Some(&res.scene_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&res.glass_pipeline);
            for i in 0..count {
                pass.set_bind_group(0, &res.glass_bg, &[(i * GLASS_SLOT) as u32]);
                pass.draw(0..6, 0..1);
            }
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        let res = resources
            .get::<SceneResources>()
            .expect("mr_scene::install not called");
        render_pass.set_pipeline(&res.blit_pipeline);
        render_pass.set_bind_group(0, &res.blit_bg, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

fn build_particle_instances(grid: u32) -> Vec<ParticleInstance> {
    let grid = grid.max(2);
    let mut out = Vec::with_capacity((grid * grid) as usize);
    for y in 0..grid {
        for x in 0..grid {
            let u = (x as f32 + 0.5) / grid as f32;
            // WebGPU texture row 0 is the image's TOP row, while instance row
            // y=0 sits at world-bottom; Three.js uploads covers with flipY=true,
            // so the v coordinate must be inverted to show the art upright.
            let v = 1.0 - (y as f32 + 0.5) / grid as f32;
            let px = (x as f32 / (grid - 1) as f32 - 0.5) * 4.8;
            let py = (y as f32 / (grid - 1) as f32 - 0.5) * 4.8;
            out.push(ParticleInstance {
                pos: [px, py, 0.0],
                uv: [u, v],
                rand: hash11(x, y),
            });
        }
    }
    out
}

fn hash11(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

fn create_glass_target(device: &wgpu::Device, width: u32, height: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mr.glass.blurred"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: GLASS_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn make_blur_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    source: &wgpu::TextureView,
    uniform: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mr.glass.blur.bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(source),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn make_glass_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    blurred: &wgpu::TextureView,
    uniform: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mr.glass.bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniform,
                    offset: 0,
                    size: wgpu::BufferSize::new(GLASS_SLOT as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(blurred),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn create_scene_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    samples: u32,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mr.scene.hdr"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SCENE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    // Multisampled companion; only the view is stored (it keeps the texture
    // alive).
    let msaa = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mr.scene.msaa"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: SCENE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let msaa_view = msaa.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view, msaa_view)
}

fn create_depth_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    samples: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mr.scene.depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_rgba_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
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
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn write_rgba(queue: &wgpu::Queue, tex: &wgpu::Texture, width: u32, height: u32, data: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

fn make_blit_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    uniform: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mr.blit.bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniform.as_entire_binding(),
            },
        ],
    })
}

fn uniform_bgl(device: &wgpu::Device, label: &str) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn texture_bgl_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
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

fn pipeline_layout<'a>(
    device: &wgpu::Device,
    label: &str,
    bind_group_layouts: &'a [Option<&'a wgpu::BindGroupLayout>],
) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts,
        immediate_size: 0,
    })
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

fn fragment_state<'a>(
    module: &'a wgpu::ShaderModule,
    entry: &'a str,
    targets: &'a [Option<wgpu::ColorTargetState>],
) -> wgpu::FragmentState<'a> {
    wgpu::FragmentState {
        module,
        entry_point: Some(entry),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        targets,
    }
}

fn always_depth() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

fn create_uniform_buffer<T: bytemuck::Pod>(device: &wgpu::Device, label: &str, value: &T) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(value),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}


fn build_skull_vertices() -> Vec<SkullVertex> {
    const RAW: &[u8] = include_bytes!("../../../assets/skull-decimation-points.bin");
    let mut out = Vec::with_capacity(RAW.len() / 20);
    for chunk in RAW.chunks_exact(20) {
        let f = |o: usize| {
            f32::from_le_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]])
        };
        out.push(SkullVertex {
            pos: [f(0), f(4), f(8)],
            kind: f(12),
            seed: f(16),
        });
    }
    out
}

fn skull_view_proj(aspect: f32) -> Mat4 {
    let eye = Vec3::new(0.0, -2.45, 5.95);
    let look_at = Vec3::new(0.0, -0.42, 0.02);
    let view = glam::camera::rh::view::look_at_mat4(eye, look_at, Vec3::Y);
    let proj = glam::camera::rh::proj::directx::perspective(
        45f32.to_radians(),
        aspect.max(0.01),
        0.1,
        100.0,
    );
    proj * view
}
