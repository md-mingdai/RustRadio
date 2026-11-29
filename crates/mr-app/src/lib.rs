use egui::{Align2, Color32, FontId, Pos2};

/// UI/state root shared by the windowed app and the headless screenshot tool.
pub struct AppCore {
    start_time: Option<f64>,
}

impl Default for AppCore {
    fn default() -> Self {
        Self::new()
    }
}

impl AppCore {
    pub fn new() -> Self {
        Self { start_time: None }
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
        let t = (now - start) as f32;

        let full = ui.max_rect();
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            full,
            mr_scene::SplashCallback { time: t },
        ));

        let center = full.center();
        ui.painter().text(
            Pos2::new(center.x, center.y - 12.0),
            Align2::CENTER_CENTER,
            "Mineradio",
            FontId::proportional(96.0),
            Color32::from_rgb(0xf2, 0xf3, 0xef),
        );
        ui.painter().text(
            Pos2::new(center.x, center.y + 58.0),
            Align2::CENTER_CENTER,
            "PRIVATE VISUAL RADIO",
            FontId::proportional(11.0),
            Color32::from_rgba_unmultiplied(255, 255, 255, 92),
        );

        ui.ctx().request_repaint();
    }
}

pub fn install_theme(ctx: &egui::Context) {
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
