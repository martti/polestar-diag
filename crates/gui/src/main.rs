#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod tabs;
mod theme;
mod worker;

fn main() -> eframe::Result<()> {
    let demo = std::env::args().any(|a| a == "--demo");

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([800.0, 900.0])
            .with_min_inner_size([600.0, 500.0])
            .with_title("Polestar Diagnostics"),
        ..Default::default()
    };
    eframe::run_native(
        "Polestar Diagnostics",
        options,
        Box::new(move |cc| Ok(Box::new(app::DiagApp::new(&cc.egui_ctx, demo)))),
    )
}
