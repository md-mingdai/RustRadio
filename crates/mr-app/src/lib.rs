use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Align2, Color32, FontId, Pos2, Sense};
use mr_scene::camera::OrbitCamera;
use mr_scene::{AudioLevels, CoverPixels, SceneCallback, SceneFrame, SceneFx, SceneMode};

mod lyrics;
mod ui;
pub use ui::UiState;
use lyrics::Lyrics;

/// Small helper for the CI smoke example (counts parsed LRC lines).
pub fn parse_lrc_public(text: &str) -> usize {
    lyrics::parse_lrc(text).lines.len()
}

/// UI/state root shared by the windowed app and the headless screenshot tool.
pub struct AppCore {
    start_time: Option<f64>,
    main_start: Option<f64>,
    entered: bool,
    forced_main: bool,
    cover: Option<Arc<CoverPixels>>,
    camera: OrbitCamera,
    user_theta: f32,
    user_phi: f32,
    user_radius: f32,
    audio: Option<mr_audio::AudioEngine>,
    lyrics: Option<Lyrics>,
    provider: Option<mr_providers::ProviderHandle>,
    provider_tracks: Vec<mr_providers::Track>,
    current_provider: Option<mr_providers::Track>,
    cover_rev: u64,
    pub ui: UiState,
}

impl Default for AppCore {
    fn default() -> Self {
        Self::new()
    }
}

impl AppCore {
    pub fn new() -> Self {
        Self {
            start_time: None,
            main_start: None,
            entered: false,
            forced_main: false,
            cover: Some(Arc::new(mr_scene::cover::demo_cover(512))),
            camera: OrbitCamera::default(),
            user_theta: 0.0,
            user_phi: 0.08,
            user_radius: 6.6,
            audio: mr_audio::AudioEngine::new().ok(),
            lyrics: None,
            provider: Some(mr_providers::ProviderHandle::spawn(None)),
            provider_tracks: Vec::new(),
            current_provider: None,
            cover_rev: 1,
            ui: UiState::new(),
        }
    }

    /// Used by the headless screenshot tool to skip the splash.
    pub fn force_main(&mut self) {
        self.forced_main = true;
        self.entered = true;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        // eframe 0.37 hands `App::ui` a root Ui; the app must open its own
        // panel. A transparent, margin-less CentralPanel gives both the
        // windowed app and the headless screenshot the full-window Ui.
        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| self.draw(ui));
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        let start = *self.start_time.get_or_insert(now);
        let elapsed = (now - start) as f32;
        let full = ui.max_rect();

        self.poll_provider(ui.ctx());

        if self.entered {
            let main_start = *self.main_start.get_or_insert(now);
            let t = (now - main_start) as f32;

            let drag = ui.interact(
                full,
                egui::Id::new("mineradio-scene-drag"),
                Sense::drag(),
            );
            if drag.dragged() {
                let d = drag.drag_delta();
                self.user_theta -= d.x * 0.0032;
                self.user_phi = (self.user_phi + d.y * 0.0034)
                    .clamp(-std::f32::consts::PI * 0.45, std::f32::consts::PI * 0.45);
            }
            if drag.double_clicked() {
                self.user_theta = 0.0;
                self.user_phi = 0.08;
                self.user_radius = 6.6;
            }
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.01 {
                self.user_radius = (self.user_radius + scroll * 0.005).clamp(2.4, 14.0);
            }

            self.handle_dropped_files(ui);
            self.sync_ui_from_audio();

            let audio_levels = if let Some(engine) = self.audio.as_mut() {
                if engine.has_track() {
                    let b = engine.levels();
                    mr_scene::AudioLevels {
                        bass: b.bass,
                        mid: b.mid,
                        treble: b.treble,
                        beat: b.beat,
                        energy: b.energy,
                    }
                } else {
                    simulated_audio(t)
                }
            } else {
                simulated_audio(t)
            };

            let frame = SceneFrame {
                mode: SceneMode::Main,
                time: t,
                camera: self.animated_camera(t),
                audio: audio_levels,
                fx: SceneFx {
                    has_cover: if self.cover.is_some() { 1.0 } else { 0.0 },
                    ..Default::default()
                },
                cover: self.cover.clone(),
                star_opacity: 0.34,
                preset: 0,
            };
            ui.painter()
                .add(egui_wgpu::Callback::new_paint_callback(
                    full,
                    SceneCallback::new(frame),
                ));
            crate::ui::draw(ui, &mut self.ui);
            self.apply_ui_to_audio();
            self.handle_ui_actions();
        } else {
            let frame = SceneFrame {
                mode: SceneMode::Splash,
                time: elapsed,
                ..Default::default()
            };
            ui.painter()
                .add(egui_wgpu::Callback::new_paint_callback(
                    full,
                    SceneCallback::new(frame),
                ));
            self.draw_splash(ui, full, elapsed);
            let response = ui.interact(full, egui::Id::new("mineradio-splash-enter"), Sense::click());
            if response.clicked() || self.forced_main {
                self.enter_main(now);
            }
        }

        ui.ctx().request_repaint();
    }

    fn poll_provider(&mut self, ctx: &egui::Context) {
        let events = self
            .provider
            .as_ref()
            .map(|p| p.poll())
            .unwrap_or_default();
        for ev in events {
            match ev {
                mr_providers::ProviderEvent::Search(tracks) => {
                    self.ui.search_loading = false;
                    self.provider_tracks = tracks.clone();
                    self.ui.search_tracks = tracks
                        .iter()
                        .map(|t| ui::DemoTrack {
                            title: t.title.clone(),
                            artist: if t.artist.is_empty() {
                                "未知艺人".to_string()
                            } else {
                                t.artist.clone()
                            },
                            duration: t.duration_secs.max(1),
                            hue: (t.id.bytes().fold(0u32, |a, b| {
                                a.wrapping_mul(31).wrapping_add(b as u32)
                            }) % 360) as f32
                                / 360.0,
                        })
                        .collect();
                    self.ui.search_results = true;
                    if tracks.is_empty() {
                        self.ui.toast("没有找到相关歌曲");
                    } else {
                        self.ui.toast(format!("找到 {} 首歌曲", tracks.len()));
                    }
                }
                mr_providers::ProviderEvent::Audio {
                    track,
                    bytes,
                    cover,
                    ..
                } => {
                    let Some(engine) = self.audio.as_mut() else {
                        self.ui.toast("没有可用的音频输出设备");
                        continue;
                    };
                    let loaded = engine.load_bytes(bytes);
                    match loaded {
                        Ok(duration) => {
                            let idx = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
                            self.ui.queue[idx] = ui::DemoTrack {
                                title: track.title.clone(),
                                artist: if track.artist.is_empty() {
                                    "网易云音乐".to_string()
                                } else {
                                    track.artist.clone()
                                },
                                duration: duration.max(1.0) as u32,
                                hue: (track.id.bytes().fold(0u32, |a, b| {
                                    a.wrapping_mul(31).wrapping_add(b as u32)
                                }) % 360) as f32
                                    / 360.0,
                            };
                            self.ui.playing = true;
                            self.ui.home = false;
                            self.ui.progress = 0.0;
                            self.ui.lyrics_active = false;
                            self.lyrics = None;
                            self.current_provider = Some(track.clone());
                            if let Some(p) = &self.provider {
                                p.lyric(&track.id);
                            }
                            self.ui.toast(format!("正在播放：{}", track.title));
                            if let Some(cover) = cover {
                                self.apply_cover(ctx, &cover);
                            }
                        }
                        Err(err) => {
                            self.ui.toast(format!("无法解码音频：{err}"));
                        }
                    }
                }
                mr_providers::ProviderEvent::Lyric(text) => {
                    let parsed = lyrics::parse_lrc(&text);
                    if !parsed.is_empty() {
                        self.lyrics = Some(parsed);
                        self.ui.toast("歌词已加载");
                    }
                }
                mr_providers::ProviderEvent::QrCode(png) => {
                    if let Ok(img) = image::load_from_memory(&png) {
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let color = egui::ColorImage::from_rgba_unmultiplied(
                            size,
                            rgba.as_raw(),
                        );
                        self.ui.qr_texture = Some(ctx.load_texture(
                            "mineradio-netease-qr",
                            color,
                            egui::TextureOptions::LINEAR,
                        ));
                        self.ui.login_status =
                            "打开网易云音乐 App，扫描二维码登录".to_string();
                    }
                }
                mr_providers::ProviderEvent::QrStatus(status) => {
                    self.ui.login_status = status;
                }
                mr_providers::ProviderEvent::LoginOk => {
                    self.ui.login_open = false;
                    self.ui.qr_texture = None;
                    self.ui.login_status.clear();
                    self.ui.toast("网易云音乐登录成功");
                }
                mr_providers::ProviderEvent::Error(msg) => {
                    self.ui.search_loading = false;
                    self.ui.login_status = msg.clone();
                    self.ui.toast(msg);
                }
            }
        }
    }

    fn apply_cover(&mut self, ctx: &egui::Context, bytes: &[u8]) {
        let Ok(img) = image::load_from_memory(bytes) else {
            return;
        };
        let scene = img
            .resize_to_fill(512, 512, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        self.cover_rev = self.cover_rev.wrapping_add(1);
        self.cover = Some(Arc::new(CoverPixels::new(
            512,
            512,
            scene.as_raw().clone(),
            self.cover_rev,
        )));
        let thumb = img
            .resize_to_fill(256, 256, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [thumb.width() as usize, thumb.height() as usize],
            thumb.as_raw(),
        );
        self.ui.cover_texture = Some(ctx.load_texture(
            "mineradio-current-cover",
            color,
            egui::TextureOptions::LINEAR,
        ));
    }

    fn handle_ui_actions(&mut self) {
        if self.ui.search_submit {
            self.ui.search_submit = false;
            let q = self.ui.search.trim().to_string();
            if !q.is_empty() {
                if let Some(p) = &self.provider {
                    self.ui.search_loading = true;
                    self.ui.search_tracks.clear();
                    self.provider_tracks.clear();
                    p.search(&q, 18);
                } else {
                    self.ui.toast("音源服务未启动");
                }
            }
        }
        if let Some(idx) = self.ui.play_request.take() {
            if let Some(track) = self.provider_tracks.get(idx).cloned() {
                if let Some(p) = &self.provider {
                    self.ui.toast("正在解析音源…");
                    p.play(track, "exhigh");
                }
            }
        }
        if self.ui.login_requested {
            self.ui.login_requested = false;
            if let Some(p) = &self.provider {
                self.ui.login_status = "正在获取二维码…".to_string();
                p.start_login_qr();
            } else {
                self.ui.toast("音源服务未启动");
            }
        }
        if self.ui.cookie_submit {
            self.ui.cookie_submit = false;
            let cookie = self.ui.cookie_input.trim().to_string();
            if !cookie.is_empty() {
                if let Some(p) = &self.provider {
                    p.set_cookie(cookie);
                    self.ui.login_status = "Cookie 已保存".to_string();
                }
            }
        }
    }

    fn handle_dropped_files(&mut self, ui: &egui::Ui) {
        let dropped: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        for path in dropped {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus") {
                self.load_local_audio(&path);
            } else if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
                self.ui.toast("自定义封面将在后续版本接入");
            } else {
                self.ui.toast("不支持的文件类型");
            }
        }
    }

    fn load_local_audio(&mut self, path: &Path) {
        let Some(engine) = self.audio.as_mut() else {
            self.ui.toast("没有可用的音频输出设备");
            return;
        };
        match engine.load_file(path) {
            Ok(duration) => {
                let title = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "本地音乐".to_string());
                let hue = (path.to_string_lossy().bytes().fold(0u32, |a, b| {
                    a.wrapping_mul(31).wrapping_add(b as u32)
                }) % 360) as f32
                    / 360.0;
                let idx = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
                self.ui.queue[idx] = ui::DemoTrack {
                    title: title.clone(),
                    artist: "本地音乐".to_string(),
                    duration: duration.max(1.0) as u32,
                    hue,
                };
                self.ui.playing = true;
                self.ui.home = false;
                self.ui.progress = 0.0;
                self.lyrics = lyrics::load_sidecar(path);
                self.ui.toast(format!("正在播放：{title}"));
            }
            Err(err) => {
                self.ui.toast(format!("无法播放：{err}"));
            }
        }
    }

    fn sync_ui_from_audio(&mut self) {
        let Some(engine) = self.audio.as_ref() else {
            return;
        };
        if !engine.has_track() {
            self.ui.lyrics_active = false;
            return;
        }
        let duration = engine.duration();
        if duration > 0.0 {
            self.ui.progress = (engine.position() / duration).clamp(0.0, 1.0) as f32;
            let idx = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
            self.ui.queue[idx].duration = duration.max(1.0) as u32;
        }
        self.ui.playing = engine.is_playing();
        self.ui.volume = engine.volume();
        if let Some(l) = &self.lyrics {
            self.ui.lyrics = l.lines.iter().map(|line| line.text.clone()).collect();
            self.ui.lyric_index = l.index_at(engine.position());
            self.ui.lyrics_active = !l.is_empty();
        } else {
            self.ui.lyrics_active = false;
        }
    }

    fn apply_ui_to_audio(&mut self) {
        let Some(engine) = self.audio.as_ref() else {
            return;
        };
        if !engine.has_track() {
            return;
        }
        engine.set_volume(self.ui.volume);
        if self.ui.seek_active {
            engine.set_position_fraction(self.ui.progress);
            self.ui.seek_active = false;
        }
        if self.ui.playing && !engine.is_playing() {
            engine.play();
        } else if !self.ui.playing && engine.is_playing() {
            engine.pause();
        }
    }

    fn enter_main(&mut self, now: f64) {
        if !self.entered {
            self.entered = true;
            self.main_start = Some(now);
        }
    }

    fn draw_splash(&self, ui: &mut egui::Ui, full: egui::Rect, elapsed: f32) {
        let center = full.center();
        // The original wordmark fades/settles with the shader.
        let intro = ((elapsed - 0.35) / 0.9).clamp(0.0, 1.0);
        let alpha = (intro * 255.0) as u8;
        ui.painter().text(
            Pos2::new(center.x, center.y - 12.0),
            Align2::CENTER_CENTER,
            "Mineradio",
            FontId::proportional(96.0),
            Color32::from_rgba_unmultiplied(242, 243, 239, alpha),
        );
        if elapsed > 1.35 {
            let enter_alpha = (((elapsed - 1.35) / 0.4).clamp(0.0, 1.0) * 150.0) as u8;
            ui.painter().text(
                Pos2::new(center.x, center.y + 58.0),
                Align2::CENTER_CENTER,
                "PRIVATE VISUAL RADIO",
                FontId::proportional(11.0),
                Color32::from_rgba_unmultiplied(255, 255, 255, enter_alpha),
            );
        }
    }

    fn animated_camera(&self, t: f32) -> OrbitCamera {
        let mut cam = self.camera;
        cam.theta = self.user_theta;
        cam.phi = self.user_phi;
        cam.radius = self.user_radius;
        cam.theta += (t * 0.08).sin() * 0.012;
        cam.phi = (cam.phi + (t * 0.06 + 1.0).sin() * 0.010).clamp(-1.41, 1.41);
        cam.radius += (t * 0.04 + 2.0).sin() * 0.080;
        cam
    }
}

fn simulated_audio(t: f32) -> AudioLevels {
    // Until the real analyser is wired in M2, keep the stage alive with a
    // deterministic, music-like envelope (also gives stable CI screenshots).
    let pulse = ((t * 2.2).sin().max(0.0)).powf(8.0);
    AudioLevels {
        bass: 0.26 + 0.08 * (t * 1.7).sin().abs() + pulse * 0.20,
        mid: 0.18 + 0.05 * (t * 1.1 + 1.0).sin().abs(),
        treble: 0.10 + 0.03 * (t * 2.3).sin().abs(),
        beat: pulse * 0.35,
        energy: 0.35 + 0.10 * (t * 0.9).sin().abs(),
    }
}

pub fn install_theme(ctx: &egui::Context) {
    // The original loads Noto Sans SC from Google Fonts. Embed it so CJK text
    // is identical on every platform (and in headless CI screenshots).
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "noto_sans_cjk_sc".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/fonts/NotoSansCJKsc-Regular.otf"
        ))),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "noto_sans_cjk_sc".to_owned());
    }
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(1, 3, 4);
    visuals.window_fill = Color32::from_rgb(12, 16, 20);
    ctx.set_visuals(visuals);
}

pub struct EframeApp {
    pub core: AppCore,
}

impl EframeApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc.wgpu_render_state.as_ref().ok_or_else(|| {
            std::io::Error::other("eframe was not started with the wgpu renderer")
        })?;
        install_theme(&cc.egui_ctx);
        mr_scene::install_in_render_state(rs);
        Ok(Self {
            core: AppCore::new(),
        })
    }
}

impl eframe::App for EframeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.core.ui(ui);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [1.0 / 255.0, 3.0 / 255.0, 4.0 / 255.0, 1.0]
    }
}
