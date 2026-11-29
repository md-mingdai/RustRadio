use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::Accessor;
use mr_scene::camera::OrbitCamera;
use mr_scene::{AudioLevels, CoverPixels, SceneCallback, SceneFrame, SceneFx, SceneMode};

mod anim;
mod lyrics;
pub mod shelf;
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
    local_paths: Vec<Option<PathBuf>>,
    last_active: usize,
    cam_punch: f32,
    enter_time: Option<f64>,
    cover_changed_at: Option<f64>,
    preset_burst: f32,
    listen_frame_secs: f32,
    last_frame_dt: f32,
    last_preset: u32,
    preset_target: Option<(f32, f32, f32)>,
    pub(crate) desktop_lyrics: Arc<AtomicBool>,
    hotkeys: Option<GlobalHotKeyManager>,
    hotkey_ids: HotkeyIds,
    pub ui: UiState,
}

impl Default for AppCore {
    fn default() -> Self {
        Self::new()
    }
}

impl AppCore {
    pub fn new() -> Self {
        let hotkeys = install_hotkeys();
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
            local_paths: vec![None; 5],
            last_active: 0,
            cam_punch: 0.0,
            enter_time: None,
            cover_changed_at: None,
            preset_burst: 0.0,
            listen_frame_secs: 0.0,
            last_frame_dt: 0.0,
            last_preset: 0,
            preset_target: None,
            desktop_lyrics: Arc::new(AtomicBool::new(false)),
            hotkeys: hotkeys.0,
            hotkey_ids: hotkeys.1,
            ui: UiState::new(),
        }
    }

    /// Used by the headless screenshot tool to skip the splash.
    pub fn force_main(&mut self) {
        self.forced_main = true;
        self.entered = true;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.last_frame_dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.25);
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

        if ui.input(|i| i.key_pressed(egui::Key::L) && i.modifiers.alt) {
            let on = !self.desktop_lyrics.load(Ordering::Relaxed);
            self.desktop_lyrics.store(on, Ordering::Relaxed);
            self.ui.desktop_lyrics = on;
            self.ui.toast(if on { "桌面歌词已开启" } else { "桌面歌词已关闭" });
        }
        self.draw_desktop_lyrics(ui.ctx());
    }

    fn draw_desktop_lyrics(&self, ctx: &egui::Context) {
        if !self.desktop_lyrics.load(Ordering::Relaxed) {
            return;
        }
        let mut lines = self.ui.lyrics.clone();
        if lines.is_empty() {
            if let Some(l) = &self.lyrics {
                lines = l.lines.iter().map(|line| line.text.clone()).collect();
            }
        }
        if lines.is_empty() {
            lines.push("Mineradio · 桌面歌词".to_string());
        }
        let mut idx = self.ui.lyric_index.min(lines.len() - 1);
        let mut progress = 0.35f32;
        if let (Some(engine), Some(lyrics)) = (self.audio.as_ref(), self.lyrics.as_ref()) {
            if engine.has_track() && !lyrics.is_empty() {
                let pos = engine.position();
                idx = lyrics.index_at(pos).min(lines.len() - 1);
                let t0 = lyrics.lines[idx].time;
                let t1 = lyrics
                    .lines
                    .get(idx + 1)
                    .map(|l| l.time)
                    .unwrap_or(t0 + 4.0);
                progress = (((pos - t0) / (t1 - t0).max(0.2)) as f32).clamp(0.0, 1.0);
            }
        }
        let current = lines.get(idx).cloned().unwrap_or_default();
        let next = lines.get(idx + 1).cloned();
        let flag = self.desktop_lyrics.clone();
        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of("mineradio-desktop-lyrics"),
            egui::ViewportBuilder::default()
                .with_title("Mineradio 桌面歌词")
                .with_decorations(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_resizable(true)
                .with_inner_size([900.0, 190.0])
                .with_min_inner_size([420.0, 90.0]),
            move |ui, _class| {
                if ui.input(|i| i.viewport().close_requested()) {
                    flag.store(false, Ordering::Relaxed);
                }
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::default()
                            .fill(Color32::from_rgba_unmultiplied(4, 6, 9, 40))
                            .inner_margin(egui::Margin::ZERO),
                    )
                    .show(ui, |ui| {
                        let full = ui.max_rect();
                        let painter = ui.painter();
                        let center = full.center();
                        let font = FontId::proportional(44.0);
                        let pos = Pos2::new(center.x, center.y - 6.0);
                        // shadow / glow
                        for (dx, dy, a) in [(-1.2, 1.6, 140), (1.2, 1.6, 120), (0.0, 2.4, 150)] {
                            painter.text(
                                pos + egui::vec2(dx, dy),
                                Align2::CENTER_CENTER,
                                &current,
                                font.clone(),
                                Color32::from_rgba_unmultiplied(0, 0, 0, a),
                            );
                        }
                        painter.text(
                            pos,
                            Align2::CENTER_CENTER,
                            &current,
                            font.clone(),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 245),
                        );
                        // karaoke sweep, clipped to the text width
                        let text_rect = painter.text(
                            pos,
                            Align2::CENTER_CENTER,
                            &current,
                            font.clone(),
                            Color32::TRANSPARENT,
                        );
                        if progress > 0.001 {
                            let clip = Rect::from_min_max(
                                text_rect.min,
                                Pos2::new(
                                    text_rect.left() + text_rect.width() * progress,
                                    text_rect.bottom() + 8.0,
                                ),
                            );
                            let clipped = painter.with_clip_rect(clip);
                            clipped.text(
                                pos,
                                Align2::CENTER_CENTER,
                                &current,
                                font.clone(),
                                Color32::from_rgb(255, 240, 184),
                            );
                        }
                        if let Some(next) = &next {
                            painter.text(
                                Pos2::new(center.x, center.y + 40.0),
                                Align2::CENTER_CENTER,
                                next,
                                FontId::proportional(18.0),
                                Color32::from_rgba_unmultiplied(255, 255, 255, 90),
                            );
                        }
                        let drag = ui.interact(
                            full,
                            egui::Id::new("mineradio-desktop-lyrics-drag"),
                            Sense::drag(),
                        );
                        if drag.drag_started() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                    });
            },
        );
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
                self.preset_target = None;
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

            let preset = self.ui.selected_preset.min(12);
            if preset != self.last_preset {
                self.last_preset = preset;
                self.preset_burst = 1.0;
                self.preset_target = mr_scene::camera::preset_orbit_baseline(preset);
            }
            self.preset_burst *= 0.90;
            if let Some((theta, phi, radius)) = self.preset_target {
                let ease = 0.075;
                self.user_theta += (theta - self.user_theta) * ease;
                self.user_phi += (phi - self.user_phi) * ease;
                self.user_radius += (radius - self.user_radius) * ease;
                if (theta - self.user_theta).abs() < 0.002
                    && (phi - self.user_phi).abs() < 0.002
                    && (radius - self.user_radius).abs() < 0.01
                {
                    self.preset_target = None;
                }
            }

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

            if audio_levels.beat > 0.10 {
                self.cam_punch = self.cam_punch.max(audio_levels.beat.min(1.0) * 0.9);
            }
            self.cam_punch *= 0.90;

            let frame = SceneFrame {
                mode: SceneMode::Main,
                time: t,
                camera: self.animated_camera(t),
                audio: audio_levels,
                fx: SceneFx {
                    has_cover: if self.cover.is_some() { 1.0 } else { 0.0 },
                    burst: self.preset_burst,
                    color_mix: self
                        .cover_changed_at
                        .map(|t| (((now - t) / 0.6) as f32).clamp(0.0, 1.0))
                        .unwrap_or(1.0),
                    ..Default::default()
                },
                cover: self.cover.clone(),
                star_opacity: 0.34,
                preset: self.ui.selected_preset.min(12),
            };
            ui.painter()
                .add(egui_wgpu::Callback::new_paint_callback(
                    full,
                    SceneCallback::new(frame),
                ));
            crate::ui::draw(ui, &mut self.ui);
            self.desktop_lyrics
                .store(self.ui.desktop_lyrics, Ordering::Relaxed);
            self.apply_ui_to_audio();
            self.handle_ui_actions();
            self.poll_hotkeys();
            if let Some(enter_at) = self.enter_time {
                let k = ((now - enter_at) / 0.62).clamp(0.0, 1.0) as f32;
                if k < 1.0 {
                    ui.painter().rect_filled(
                        full,
                        egui::CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(2, 4, 6, ((1.0 - k) * 255.0) as u8),
                    );
                } else {
                    self.enter_time = None;
                }
            }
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

    pub(crate) fn poll_provider(&mut self, ctx: &egui::Context) {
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
                            source: t.source.tag(),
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
                                source: track.source.tag(),
                            };
                            self.ui.playing = true;
                            self.ui.home = false;
                            self.ui.progress = 0.0;
                            self.ui.lyrics_active = false;
                            self.lyrics = None;
                            self.current_provider = Some(track.clone());
                            self.ui.listen_today_count += 1;
                            if let Some(p) = &self.provider {
                                p.lyric_track(&track);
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

    fn poll_hotkeys(&mut self) {
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            if event.state != HotKeyState::Pressed {
                continue;
            }
            if event.id == self.hotkey_ids.play {
                self.ui.playing = !self.ui.playing;
                if self.ui.playing {
                    self.ui.home = false;
                }
            } else if event.id == self.hotkey_ids.prev {
                self.ui.prev_track();
            } else if event.id == self.hotkey_ids.next {
                self.ui.next_track();
            } else if event.id == self.hotkey_ids.volume_up {
                self.ui.volume = (self.ui.volume + 0.05).clamp(0.0, 1.0);
            } else if event.id == self.hotkey_ids.volume_down {
                self.ui.volume = (self.ui.volume - 0.05).clamp(0.0, 1.0);
            } else if event.id == self.hotkey_ids.lyrics {
                let on = !self.desktop_lyrics.load(Ordering::Relaxed);
                self.desktop_lyrics.store(on, Ordering::Relaxed);
                self.ui.desktop_lyrics = on;
                self.ui.toast(if on { "桌面歌词已开启" } else { "桌面歌词已关闭" });
            }
            if let Some(engine) = self.audio.as_ref() {
                if engine.has_track() {
                    if self.ui.playing {
                        engine.play();
                    } else {
                        engine.pause();
                    }
                    engine.set_volume(self.ui.volume);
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
        self.cover_changed_at = Some(ctx.input(|i| i.time));
    }

    fn handle_ui_actions(&mut self) {
        if self.ui.search_submit {
            self.ui.search_submit = false;
            let q = self.ui.search.trim().to_string();
            if !q.is_empty() {
                let source = match self.ui.search_mode {
                    2 => Some(mr_providers::Source::Qq),
                    3 => Some(mr_providers::Source::Kugou),
                    4 => Some(mr_providers::Source::Qishui),
                    _ => Some(mr_providers::Source::Netease),
                };
                if let (Some(source), Some(p)) = (source, &self.provider) {
                    self.ui.search_loading = true;
                    self.ui.search_tracks.clear();
                    self.provider_tracks.clear();
                    p.search(source, &q, 18);
                } else if source.is_some() {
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
        let mut audio: Vec<PathBuf> = Vec::new();
        for path in dropped {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus") {
                audio.push(path);
            } else if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
                self.ui.toast("自定义封面将在后续版本接入");
            } else {
                self.ui.toast("不支持的文件类型");
            }
        }
        if audio.is_empty() {
            return;
        }
        if audio.len() == 1 {
            let idx = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
            if self.local_paths.len() <= idx {
                self.local_paths.resize(idx + 1, None);
            }
            self.local_paths[idx] = Some(audio[0].clone());
            self.load_local_audio(&audio[0]);
            return;
        }
        // Multiple files: replace the queue with the dropped local playlist.
        let mut queue = Vec::with_capacity(audio.len());
        let mut paths = Vec::with_capacity(audio.len());
        for (i, path) in audio.iter().enumerate() {
            let title = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("本地音乐 {}", i + 1));
            let hue = (path.to_string_lossy().bytes().fold(0u32, |a, b| {
                a.wrapping_mul(31).wrapping_add(b as u32)
            }) % 360) as f32
                / 360.0;
            queue.push(ui::DemoTrack {
                title,
                artist: "本地音乐".to_string(),
                duration: 0,
                hue,
                source: "LOCAL",
            });
            paths.push(Some(path.clone()));
        }
        self.ui.queue = queue;
        self.local_paths = paths;
        self.ui.active = 0;
        self.last_active = 0;
        let first = audio[0].clone();
        self.load_local_audio(&first);
        self.ui.toast(format!("已导入 {} 首本地音乐", audio.len()));
    }

    fn load_local_audio(&mut self, path: &Path) {
        let Some(engine) = self.audio.as_mut() else {
            self.ui.toast("没有可用的音频输出设备");
            return;
        };
        match engine.load_file(path) {
            Ok(duration) => {
                let mut title = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "本地音乐".to_string());
                let mut artist = "本地音乐".to_string();
                if let Ok(tagged) = Probe::open(path).and_then(|probe| probe.read()) {
                    if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                        if let Some(t) = tag.title() {
                            if !t.trim().is_empty() {
                                title = t.to_string();
                            }
                        }
                        if let Some(a) = tag.artist() {
                            if !a.trim().is_empty() {
                                artist = a.to_string();
                            }
                        }
                    }
                }
                let hue = (path.to_string_lossy().bytes().fold(0u32, |a, b| {
                    a.wrapping_mul(31).wrapping_add(b as u32)
                }) % 360) as f32
                    / 360.0;
                let idx = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
                self.ui.queue[idx] = ui::DemoTrack {
                    title: title.clone(),
                    artist,
                    duration: duration.max(1.0) as u32,
                    hue,
                    source: "LOCAL",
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
        // Listening stats: accumulate played seconds each frame while audio
        // is actually rendering (matches the original "listened >= max(5s,
        // 80%/50%)" eligibility spirit in-session).
        if engine.is_playing() {
            self.listen_frame_secs += self.last_frame_dt;
            if self.listen_frame_secs >= 1.0 {
                self.ui.listen_today_secs += self.listen_frame_secs as u32;
                self.listen_frame_secs = 0.0;
            }
            let idx = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
            let artist = self.ui.queue[idx].artist.clone();
            self.ui.listen_last_artist = Some(artist);
        }
        if let Some(l) = &self.lyrics {
            self.ui.lyrics = l.lines.iter().map(|line| line.text.clone()).collect();
            let adjusted = engine.position() + self.ui.lyric_timing_offset as f64;
            self.ui.lyric_index = l.index_at(adjusted);
            self.ui.lyrics_active = !l.is_empty();
        } else {
            self.ui.lyrics_active = false;
        }
    }

    fn apply_ui_to_audio(&mut self) {
        if self.ui.active != self.last_active {
            self.last_active = self.ui.active;
            if let Some(Some(path)) = self.local_paths.get(self.ui.active) {
                let path = path.clone();
                self.load_local_audio(&path);
            }
        }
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
            self.enter_time = Some(now);
            self.ui.play_entrance();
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
        cam.theta += (t * 0.08).sin() * 0.012 + (t * 2.7).sin() * self.cam_punch * 0.012;
        cam.phi = (cam.phi
            + (t * 0.06 + 1.0).sin() * 0.010
            + (t * 2.2).cos() * self.cam_punch * 0.004)
            .clamp(-1.41, 1.41);
        cam.radius += (t * 0.04 + 2.0).sin() * 0.080 + self.cam_punch * 0.12;
        cam.fov_deg = (45.0 - self.cam_punch * 2.35).clamp(26.0, 72.0);
        cam.roll = (t * 9.0).sin() * self.cam_punch * 0.008;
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
    tray: Option<tray_tray::TrayUi>,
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
        let mut core = AppCore::new();
        core.poll_provider(&cc.egui_ctx);
        let tray = tray_tray::TrayUi::new();
        Ok(Self { core, tray })
    }
}

impl eframe::App for EframeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.core.ui(ui);
        if let Some(tray) = &self.tray {
            tray.handle_events();
        }
        // Keep the context repainting while the desktop-lyrics window exists.
        if self
            .core
            .desktop_lyrics
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [1.0 / 255.0, 3.0 / 255.0, 4.0 / 255.0, 1.0]
    }
}

mod tray_tray {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

    pub struct TrayUi {
        _tray: TrayIcon,
        show: Arc<AtomicBool>,
        quit: Arc<AtomicBool>,
    }

    impl TrayUi {
        pub fn new() -> Option<Self> {
            let img = image::load_from_memory(ICON_PNG).ok()?;
            let rgba = img.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            let icon = Icon::from_rgba(rgba.into_raw(), w, h).ok()?;

            let menu = Menu::new();
            let show = MenuItem::new("显示 Mineradio", true, None);
            let sep = PredefinedMenuItem::separator();
            let lyrics = MenuItem::new("桌面歌词", true, None);
            let quit = MenuItem::new("退出", true, None);
            let _ = menu.append(&show);
            let _ = menu.append(&sep);
            let _ = menu.append(&lyrics);
            let _ = menu.append(&sep);
            let _ = menu.append(&quit);

            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Mineradio")
                .with_icon(icon)
                .build()
                .ok()?;

            let show_flag = Arc::new(AtomicBool::new(false));
            let quit_flag = Arc::new(AtomicBool::new(false));
            let lyrics_flag = Arc::new(AtomicBool::new(false));
            let show_thread = Arc::clone(&show_flag);
            let quit_thread = Arc::clone(&quit_flag);
            let lyrics_thread = Arc::clone(&lyrics_flag);
            std::thread::spawn(move || {
                loop {
                    for event in MenuEvent::receiver().try_iter() {
                        let text = event.id.0.clone();
                        match text.as_str() {
                            "显示 Mineradio" => show_thread.store(true, Ordering::Relaxed),
                            "桌面歌词" => lyrics_thread.store(true, Ordering::Relaxed),
                            "退出" => quit_thread.store(true, Ordering::Relaxed),
                            _ => {}
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
            });

            Some(Self {
                _tray: tray,
                show: show_flag,
                quit: quit_flag,
            })
        }

        pub fn handle_events(&self) {
            if self.quit.swap(false, Ordering::Relaxed) {
                std::process::exit(0);
            }
            let _ = self.show.swap(false, Ordering::Relaxed);
        }
    }
}


struct HotkeyIds {
    play: u32,
    prev: u32,
    next: u32,
    volume_up: u32,
    volume_down: u32,
    lyrics: u32,
}

fn install_hotkeys() -> (Option<GlobalHotKeyManager>, HotkeyIds) {
    let mods = Some(Modifiers::CONTROL | Modifiers::ALT);
    let play = HotKey::new(mods, Code::Space);
    let prev = HotKey::new(mods, Code::ArrowLeft);
    let next = HotKey::new(mods, Code::ArrowRight);
    let volume_up = HotKey::new(mods, Code::ArrowUp);
    let volume_down = HotKey::new(mods, Code::ArrowDown);
    let lyrics = HotKey::new(mods, Code::KeyL);
    let ids = HotkeyIds {
        play: play.id(),
        prev: prev.id(),
        next: next.id(),
        volume_up: volume_up.id(),
        volume_down: volume_down.id(),
        lyrics: lyrics.id(),
    };
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(err) => {
            tracing::warn!(?err, "global hotkey manager unavailable");
            return (None, ids);
        }
    };
    for hotkey in [play, prev, next, volume_up, volume_down, lyrics] {
        if let Err(err) = manager.register(hotkey) {
            tracing::warn!(?err, "register global hotkey");
        }
    }
    (Some(manager), ids)
}
