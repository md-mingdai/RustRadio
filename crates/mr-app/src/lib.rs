use std::sync::Arc;

use egui::{Align2, Color32, FontId, Pos2, Sense};
use mr_scene::camera::OrbitCamera;
use mr_scene::{AudioLevels, CoverPixels, SceneCallback, SceneFrame, SceneFx, SceneMode};

mod ui;
pub use ui::UiState;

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

            let frame = SceneFrame {
                mode: SceneMode::Main,
                time: t,
                camera: self.animated_camera(t),
                audio: simulated_audio(t),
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
