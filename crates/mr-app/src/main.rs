#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let instance = match single_instance::SingleInstance::new("com.mineradio.rustradio") {
        Ok(instance) => instance,
        Err(err) => {
            tracing::warn!(?err, "single-instance unavailable");
            return Ok(());
        }
    };
    if !instance.is_single() {
        tracing::info!("another Mineradio instance is already running");
        return Ok(());
    }

    let icon = image::load_from_memory(include_bytes!("../../../assets/icon.png"))
        .ok()
        .map(|img| {
            let rgba = img.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            egui::IconData {
                rgba: rgba.into_raw(),
                width: w,
                height: h,
            }
        });
    let mut viewport = egui::ViewportBuilder::default()
            .with_title("Mineradio")
            .with_app_id("mineradio")
            .with_decorations(false)
            .with_inner_size(egui::vec2(1600.0, 900.0))
        .with_min_inner_size(egui::vec2(960.0, 540.0))
        .with_drag_and_drop(true);
    // Restore the last window geometry recorded in `settings.json`.
    if let Some(rect) = mr_app::persist::load().window {
        viewport = viewport
            .with_position(egui::pos2(rect.x, rect.y))
            .with_inner_size(egui::vec2(rect.w.max(960.0), rect.h.max(540.0)));
    }
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };

    let result = eframe::run_native(
        "Mineradio",
        options,
        Box::new(|cc| Ok(Box::new(mr_app::EframeApp::new(cc)?))),
    );
    drop(instance);
    result
}
