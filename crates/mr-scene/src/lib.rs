//! GPU scene runtime for RustRadio.
//!
//! M0 renders the original Mineradio splash shader into an offscreen
//! `Rgba16Float` target and blits it into egui's render pass. Later milestones
//! extend this module with the ordered transparent scene (particles, skull,
//! lyrics, shelf) and the backdrop blur chain used by the glass panels.

use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt as _;
use egui_wgpu::{CallbackResources, CallbackTrait, RenderState, ScreenDescriptor};

pub const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FrameUniform {
    pub resolution: [f32; 2],
    pub time: f32,
    pub _pad: f32,
}

pub struct SceneResources {
    pub size: [u32; 2],
    pub scene_tex: wgpu::Texture,
    pub scene_view: wgpu::TextureView,
    pub blit_bg: wgpu::BindGroup,
    pub blit_bgl: wgpu::BindGroupLayout,
    pub blit_pipeline: wgpu::RenderPipeline,
    pub sampler: wgpu::Sampler,
    pub splash_pipeline: wgpu::RenderPipeline,
    pub splash_bg: wgpu::BindGroup,
    pub uniform_buf: wgpu::Buffer,
}

/// Register the scene resources inside an `egui_wgpu::Renderer`.
pub fn install(
    renderer: &mut egui_wgpu::Renderer,
    device: &wgpu::Device,
    target_format: wgpu::TextureFormat,
) {
    renderer
        .callback_resources
        .insert(SceneResources::new(device, target_format));
}

pub fn install_in_render_state(rs: &RenderState) {
    let mut renderer = rs.renderer.write();
    install(&mut renderer, &rs.device, rs.target_format);
}

impl SceneResources {
    fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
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
            ],
        });

        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.blit"),
            source: wgpu::ShaderSource::Wgsl(include_str!("blit.wgsl").into()),
        });
        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mr.blit.layout"),
            bind_group_layouts: &[Some(&blit_bgl)],
            immediate_size: 0,
        });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.blit.pipeline"),
            layout: Some(&blit_layout),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let splash_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mr.splash"),
            source: wgpu::ShaderSource::Wgsl(include_str!("splash.wgsl").into()),
        });
        let splash_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mr.splash.bgl"),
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
        });
        let splash_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mr.splash.layout"),
            bind_group_layouts: &[Some(&splash_bgl)],
            immediate_size: 0,
        });
        let splash_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mr.splash.pipeline"),
            layout: Some(&splash_layout),
            vertex: wgpu::VertexState {
                module: &splash_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &splash_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mr.frame.uniform"),
            contents: bytemuck::bytes_of(&FrameUniform {
                resolution: [0.0; 2],
                time: 0.0,
                _pad: 0.0,
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let splash_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mr.splash.bg"),
            layout: &splash_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mr.linear.clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let (scene_tex, scene_view) = create_target(device, 16, 16);
        let blit_bg = make_blit_bg(device, &blit_bgl, &scene_view, &sampler);

        Self {
            size: [16, 16],
            scene_tex,
            scene_view,
            blit_bg,
            blit_bgl,
            blit_pipeline,
            sampler,
            splash_pipeline,
            splash_bg,
            uniform_buf,
        }
    }

    fn ensure_size(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let size = [width.max(1), height.max(1)];
        if self.size == size {
            return;
        }
        let (tex, view) = create_target(device, size[0], size[1]);
        self.scene_tex = tex;
        self.scene_view = view;
        self.size = size;
        self.blit_bg = make_blit_bg(device, &self.blit_bgl, &self.scene_view, &self.sampler);
    }
}

fn create_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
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
    (tex, view)
}

fn make_blit_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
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
        ],
    })
}

pub struct SplashCallback {
    pub time: f32,
}

impl CallbackTrait for SplashCallback {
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
        queue.write_buffer(
            &res.uniform_buf,
            0,
            bytemuck::bytes_of(&FrameUniform {
                resolution: [res.size[0] as f32, res.size[1] as f32],
                time: self.time,
                _pad: 0.0,
            }),
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mr.scene.pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &res.scene_view,
                    depth_slice: None,
                    resolve_target: None,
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
