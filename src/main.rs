#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod diary;
mod double_tap;
mod icon;
mod single_instance;

fn main() -> eframe::Result<()> {
    let Some(_instance) = single_instance::acquire() else {
        return Ok(());
    };
    let cfg = config::Config::load();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("速记")
        .with_icon(icon::window_icon())
        .with_inner_size([app::MIN_WINDOW_W, app::MIN_WINDOW_H])
        .with_position([-32000.0, -32000.0])
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_has_shadow(false)
        .with_taskbar(false);
    if cfg.always_on_top {
        viewport = viewport.with_always_on_top();
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "速记",
        options,
        Box::new(move |cc| {
            app::setup_fonts(&cc.egui_ctx);
            Ok(Box::new(app::DiaryApp::new(cfg, cc)))
        }),
    )
}
