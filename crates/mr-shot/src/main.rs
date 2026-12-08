use std::path::Path;

use anyhow::{ensure, Context, Result};
use egui_wgpu::wgpu;

fn main() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
    pollster::block_on(run())
}

/// Fixed lyric sheet for the `lyrics3d` scenario (timings chosen so the
/// 9.6 s clock lands inside the fourth line).
const LYRICS3D_DEMO: &str = "[00:00.00]穿过城市的灯火
[00:03.20]夜色落在车窗上
[00:06.40]我们沿着风的方向
[00:09.20]把心跳交给这一段旋律
[00:12.40]让世界慢一点
[00:15.60]直到星光落满肩头
";

async fn run() -> Result<()> {
    let mut out = String::from("out/m0-splash.png");
    let mut width: u32 = 1600;
    let mut height: u32 = 900;
    let mut time: f64 = 3.2;
    let mut scenario = String::from("splash");

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                out = args
                    .get(i)
                    .context("--out requires a path")?
                    .to_string();
            }
            "--size" => {
                i += 1;
                let s = args.get(i).context("--size requires WxH")?;
                let (w, h) = s.split_once('x').context("--size must look like 1600x900")?;
                width = w.parse().context("bad width")?;
                height = h.parse().context("bad height")?;
            }
            "--time" => {
                i += 1;
                time = args
                    .get(i)
                    .context("--time requires seconds")?
                    .parse()
                    .context("bad time")?;
            }
            "--scenario" => {
                i += 1;
                scenario = args
                    .get(i)
                    .context("--scenario requires splash|main")?
                    .to_string();
            }
            other => anyhow::bail!("unknown argument: {other}"),
        }
        i += 1;
    }
    ensure!(width > 0 && height > 0, "size must be positive");

    let format = wgpu::TextureFormat::Rgba8Unorm;

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::from_env()
        .unwrap_or(wgpu::Backends::VULKAN | wgpu::Backends::GL);
    let instance = wgpu::Instance::new(desc);

    let adapters = instance.enumerate_adapters(wgpu::Backends::all()).await;
    ensure!(
        !adapters.is_empty(),
        "no wgpu adapters found; install mesa-vulkan-drivers/lavapipe (Vulkan) or Mesa GL, \
         and set VK_DRIVER_FILES/VK_ICD_FILENAMES if needed"
    );
    for adapter in &adapters {
        let info = adapter.get_info();
        tracing::info!(
            name = %info.name,
            backend = ?info.backend,
            device_type = ?info.device_type,
            "wgpu adapter"
        );
    }
    let pick = adapters
        .iter()
        .position(|a| {
            let info = a.get_info();
            let name = info.name.to_ascii_lowercase();
            info.device_type == wgpu::DeviceType::Cpu
                || name.contains("llvmpipe")
                || name.contains("lavapipe")
        })
        .unwrap_or(0);
    let adapter = adapters.into_iter().nth(pick).expect("adapter index");
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("mr-shot"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            ..Default::default()
        })
        .await
        .context("request_device")?;

    let mut renderer = egui_wgpu::Renderer::new(
        &device,
        format,
        egui_wgpu::RendererOptions::default(),
    );
    mr_scene::install(&mut renderer, &device, &queue, format);

    let ctx = egui::Context::default();
    mr_app::install_theme(&ctx);
    let mut app = mr_app::AppCore::new();
    match scenario.as_str() {
        "splash" => {}
        "main" | "home" => {
            app.seed_demo_queue();
            app.force_main();
        }
        "player" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
        }
        "search" => {
            // End-to-end search: the provider performs a real request while
            // the warm-up frames run, then the results panel is captured.
            app.seed_demo_queue();
            app.force_main();
            app.ui.search_peek_enter_at = 1.0;
            app.ui.search_peek_leave_at = 1.0e9;
            app.ui.home = true;
            app.ui.search = "gasolina".to_string();
            app.ui.search_focus = true;
            app.ui.search_results = true;
            app.ui.search_submit = true;
        }
        "fx" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.diy = true;
            app.ui.fx_open = true;
            app.ui.fx_pinned = true;
        }
        "playlist" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.playlist_open = true;
        }
        "upload" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.diy = true;
            app.ui.search_focus = true;
            app.ui.search_peek_enter_at = 1.0;
            app.ui.search_peek_leave_at = 1.0e9;
            app.ui.upload_open = true;
        }
        "user-modal" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.login_ok = true;
            app.ui.account_nickname = Some("Mineradio 用户".to_string());
            app.ui.account_vip = true;
            app.ui.login_connected_providers[0] = true;
            app.ui.user_modal_open = true;
        }
        "collect" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.collect_modal_open = true;
        }
        "local-beat" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.local_beat_modal_open = true;
        }
        "custom-lyric" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.custom_lyric_modal_open = true;
            app.ui.custom_lyric_input =
                "[00:12.00] 第一行歌词\n[00:16.50] 第二行歌词\n".to_string();
        }
        "update" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.update_available = Some("2.3.0".to_string());
            app.ui.update_modal_open = true;
        }
        "audio-output" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.audio_output_modal_open = true;
        }
        "quality" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.diy = true;
            app.ui.quality_open = true;
        }
        "track-detail" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.track_detail_open = true;
        }
        "fx-lyrics" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.diy = true;
            app.ui.fx_open = true;
            app.ui.fx_pinned = true;
            app.ui.fx_tab = 2;
        }
        "fx-system" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.diy = true;
            app.ui.fx_open = true;
            app.ui.fx_pinned = true;
            app.ui.fx_tab = 5;
        }
        "playlist-panel" => {
            // 我的歌单 tab with the first demo playlist expanded inline.
            app.seed_demo_queue();
            app.force_main();
            app.ui.playlist_open = true;
            app.ui.playlist_tab = 1;
            app.ui.shelf.detail = Some(0);
            app.ui.shelf.detail_id = Some("demo-0".to_string());
            app.ui.shelf.tracks = vec![
                mr_app::shelf::ShelfTrack {
                    id: "demo-0".to_string(),
                    liked: true,
                    title: "Infinity".to_string(),
                    artist: "Jaymes Young".to_string(),
                    duration: 231,
                    cover_url: None,
                },
                mr_app::shelf::ShelfTrack {
                    id: String::new(),
                    liked: false,
                    title: "Overlimit".to_string(),
                    artist: "RANGE / NENX".to_string(),
                    duration: 198,
                    cover_url: None,
                },
                mr_app::shelf::ShelfTrack {
                    id: String::new(),
                    liked: false,
                    title: "BRUTAL (hardtek)".to_string(),
                    artist: "EAST-LHL".to_string(),
                    duration: 225,
                    cover_url: None,
                },
                mr_app::shelf::ShelfTrack {
                    id: String::new(),
                    liked: false,
                    title: "Gasolina".to_string(),
                    artist: "Daddy Yankee".to_string(),
                    duration: 213,
                    cover_url: None,
                },
            ];
        }
        "login" => {
            // Node-graph login modal over the (visible, dimmed) home
            // dashboard — the card is translucent in MR and the blur behind
            // is what gives it the teal cast.
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = true;
            app.ui.login_open = true;
            app.ui.login_status = "拖动接口到 MR 接入口后开始登录。".to_string();
        }
        "login-connected" => {
            // Post-login resting card: NetEase wired, drawer closed.
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = true;
            app.ui.login_open = true;
            app.ui.login_connected_providers[0] = true;
            app.ui.login_connected = true;
            app.ui.login_provider = 0;
        }
        "login-drawer" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = true;
            app.ui.login_open = true;
            app.ui.login_drawer_open = true;
            app.ui.login_connected_providers[0] = true;
            app.ui.login_status = "等待扫码确认".to_string();
        }
        "login-cookie" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = true;
            app.ui.login_open = true;
            app.ui.login_drawer_open = true;
            app.ui.login_mode = 1;
            app.ui.provider_cookie_input = "MUSIC_U=...; __csrf=...".to_string();
            app.ui.login_status = "等待保存 Cookie".to_string();
        }
        "login-pending" => {
            // A just-dropped wire: gold pending dash + `.connecting` breathe.
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = true;
            app.ui.login_open = true;
            app.ui.login_drawer_open = true;
            app.ui.login_provider = 1;
            app.ui.login_pending = Some(1);
            app.ui.login_connecting_until = 999.0;
            app.ui.login_status = "正在打开官方登录窗口…".to_string();
        }
        "shelf" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.shelf.open = true;
            // Mid-stack so the screenshot shows cards receding both up and
            // down the cover-flow.
            app.ui.shelf.center = 2.0;
        }
        "settings" => {
            // RustRadio settings: 通用 tab.
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = true;
            app.ui.settings_open = true;
            app.ui.settings_tab = 0;
        }
        "settings-browser" => {
            // 浏览器 tab with a plausible detection result.
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = true;
            app.ui.settings_open = true;
            app.ui.settings_tab = 1;
            app.ui.browser_probe_state = 2;
            app.ui.browser_candidates = vec![
                (
                    "Google Chrome".to_string(),
                    "131.0.6778.204".to_string(),
                    "/usr/bin/google-chrome".to_string(),
                ),
                (
                    "Chromium".to_string(),
                    "130.0.6723.91".to_string(),
                    "/usr/bin/chromium".to_string(),
                ),
            ];
        }
        "shelf-detail" => {
            // Shelf with the second-level detail list open (scene panel).
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.shelf.open = true;
            app.ui.shelf.center = 2.0;
            app.ui.shelf.detail = Some(2);
            app.ui.shelf.detail_id = Some("demo-2".to_string());
            app.ui.shelf.tracks = [
                ("Infinity", "Jaymes Young", 231, true),
                ("Overlimit", "RANGE / NENX", 198, false),
                ("BRUTAL (hardtek)", "EAST-LHL", 225, false),
                ("Gasolina", "Daddy Yankee", 213, false),
                ("夜航星", "不才", 265, false),
                ("城外月光", "蓝心慈Cariny", 254, false),
                ("世纪末寂夜", "icyball 冰球乐团", 242, false),
                ("卸载", "杨默依Moi", 208, false),
            ]
            .iter()
            .enumerate()
            .map(|(i, (t, a, d, liked))| mr_app::shelf::ShelfTrack {
                id: format!("demo-{i}"),
                liked: *liked,
                title: (*t).to_string(),
                artist: (*a).to_string(),
                duration: *d,
                cover_url: None,
            })
            .collect();
        }
        "guide" => {
            // First-run spotlight tour over the player stage; the tour peeks
            // the search bar open on its step (`setPeek(search, true)`).
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.search_peek_enter_at = 1.0;
            app.ui.search_peek_leave_at = 1.0e9;
            app.ui.guide_step = Some(1);
        }
        "guide-shelf" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.guide_step = Some(4);
        }
        "skull" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.selected_preset = 6;
        }
        "lyrics" => {
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            app.ui.lyrics = vec![
                "穿过城市的灯火".to_string(),
                "夜色落在车窗上".to_string(),
                "我们沿着风的方向".to_string(),
                "把心跳交给这一段旋律".to_string(),
                "让世界慢一点".to_string(),
                "直到星光落满肩头".to_string(),
            ];
            app.ui.lyric_index = 3;
            app.ui.lyrics_active = true;
        }
        "lyrics3d" => {
            // Drives the real parse -> payload -> wgpu stage path with a fixed
            // LRC; the timing offset parks the karaoke clock mid-line so the
            // screenshot shows a partially swept active line plus context.
            app.seed_demo_queue();
            app.force_main();
            app.ui.home = false;
            app.ui.playing = true;
            if std::env::var("MR_SHOT_LYRIC2D").is_ok() {
                // 2D-only variant: feed the egui fallback directly so the
                // screenshot shows which path produced which pixels.
                app.ui.lyrics = LYRICS3D_DEMO
                    .lines()
                    .filter_map(|l| {
                        let rest = l.strip_prefix("[00:00.00]")?;
                        Some(rest.to_string())
                    })
                    .collect();
                app.ui.lyric_index = 3;
                app.ui.lyrics_active = true;
            } else {
                app.load_lyrics_text(LYRICS3D_DEMO);
                app.ui.lyric_timing_offset = 9.6;
            }
            // Diagnostic: rasterize the active line exactly like the stage
            // does and save the mask, so CI proves the CPU text pipeline has
            // ink even when the 3D stage looks blank.
            if let Some(dir) = Path::new(&out).parent() {
                let _ = std::fs::create_dir_all(dir);
                let raster = mr_scene::text::TextRaster::new();
                let mut canvas = mr_scene::text::AlphaCanvas::new(512, 176);
                raster.draw_centered(
                    &mut canvas,
                    "把心跳交给这一段旋律",
                    96.0,
                    0.0,
                    256.0,
                    133.0,
                    1.0,
                    750.0,
                );
                let ink = canvas.data.iter().filter(|v| **v > 0.25).count();
                tracing::info!(ink, "lyrics3d mask diagnostics");
                if let Ok(file) = std::fs::File::create(dir.join("lyrics3d-mask-debug.png")) {
                    let mut encoder =
                        png::Encoder::new(std::io::BufWriter::new(file), 512, 176);
                    encoder.set_color(png::ColorType::Grayscale);
                    encoder.set_depth(png::BitDepth::Eight);
                    if let Ok(mut writer) = encoder.write_header() {
                        let _ = writer.write_image_data(&canvas.to_u8());
                    }
                }            }
        }
        other => anyhow::bail!("unknown scenario: {other}"),
    }

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mr.shot.target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());

    // Warm up the font atlas / pipelines and let the UI's eased transitions
    // (home fade-ins, panel slides, hover settling) reach their targets before
    // the capture. AppCore derives its clock from the first frame time, so
    // stepping from 0 to `time` at 60 Hz keeps the final scene time exact.
    let mut frame_times: Vec<f64> = (0..((time * 60.0).ceil() as usize).min(600))
        .map(|i| i as f64 / 60.0)
        .collect();
    frame_times.push(time);
    for frame_time in frame_times {
        let mut raw = egui::RawInput::default();
        let rect = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width as f32, height as f32),
        );
        raw.screen_rect = Some(rect);
        raw.time = Some(frame_time);
        if let Some(vp) = raw.viewports.get_mut(&egui::ViewportId::ROOT) {
            vp.native_pixels_per_point = Some(1.0);
            vp.inner_rect = Some(rect);
            vp.focused = Some(true);
        }

        let full = ctx.run_ui(raw, |ui| app.ui(ui));
        let egui::FullOutput {
            shapes,
            textures_delta,
            pixels_per_point,
            ..
        } = full;

        for (id, deltas) in &textures_delta.set {
            for delta in deltas {
                renderer.update_texture(&device, &queue, *id, delta);
            }
        }
        let jobs = ctx.tessellate(shapes, pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point,
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mr.shot.frame"),
        });
        let user_cmds =
            renderer.update_buffers(&device, &queue, &mut encoder, &jobs, &screen);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mr.shot.egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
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
            renderer.render(&mut pass.forget_lifetime(), &jobs, &screen);
        }
        queue.submit(user_cmds.into_iter().chain(std::iter::once(encoder.finish())));

        for id in &textures_delta.free {
            renderer.free_texture(id);
        }
    }

    device
        .poll(wgpu::PollType::wait_indefinitely())
        .context("device poll")?;

    // lyrics3d diagnostics: dump what the GPU holds for the first row mask.
    if scenario == "lyrics3d" {
        let readback = mr_scene::with_lyric_stage(&mut renderer, |stage| {
            stage.first_row_mask_readback(&device, &queue)
        });
        if let Some((bytes, w, h)) = readback.flatten() {
            let ink = bytes.iter().filter(|v| **v > 64).count();
            tracing::info!(w, h, ink, "gpu mask readback");
            if let Some(dir) = Path::new(&out).parent() {
                let _ = std::fs::create_dir_all(dir);
                if let Ok(file) = std::fs::File::create(dir.join("lyrics3d-gpu-mask.png")) {
                    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
                    encoder.set_color(png::ColorType::Grayscale);
                    encoder.set_depth(png::BitDepth::Eight);
                    if let Ok(mut writer) = encoder.write_header() {
                        let _ = writer.write_image_data(&bytes);
                    }
                }
            }
        }
    }

    readback_png(&device, &queue, &target, width, height, &out)?;
    tracing::info!(path = %out, "wrote screenshot");
    Ok(())
}

fn readback_png(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &wgpu::Texture,
    width: u32,
    height: u32,
    path: &str,
) -> Result<()> {
    let unpadded = width * 4;
    let padded = unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("mr.shot.readback"),
        size: (padded as u64) * (height as u64),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("mr.shot.copy"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .context("poll for readback")?;
    rx.recv().context("map_async callback lost")??;

    let data = slice.get_mapped_range()?;
    let mut rgba = Vec::with_capacity((unpadded as u64 * height as u64) as usize);
    for row in data.chunks(padded as usize) {
        rgba.extend_from_slice(&row[..unpadded as usize]);
    }
    drop(data);
    buffer.unmap();

    let mut min = 255u8;
    let mut max = 0u8;
    for px in rgba.chunks_exact(4) {
        min = min.min(px[0]);
        max = max.max(px[0]);
    }
    ensure!(
        max.saturating_sub(min) > 8,
        "screenshot is uniform (min={min}, max={max}); the scene shader likely did not run"
    );

    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).context("create output dir")?;
        }
    }
    let file = std::fs::File::create(path).context("create png")?;
    let writer = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(writer, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut png_writer = enc.write_header().context("png header")?;
    png_writer
        .write_image_data(&rgba)
        .context("png image data")?;
    Ok(())
}
