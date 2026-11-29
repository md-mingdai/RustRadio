#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Mineradio")
            .with_app_id("mineradio")
            .with_inner_size(egui::vec2(1600.0, 900.0))
            .with_min_inner_size(egui::vec2(960.0, 540.0))
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };

    eframe::run_native(
        "Mineradio",
        options,
        Box::new(|cc| Ok(Box::new(mr_app::EframeApp::new(cc)?))),
    )
}
