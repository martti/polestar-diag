//! Polestar Diagnostics desktop GUI (egui).
//!
//! Connects to the car over DoIP and shows battery, vehicle, DTC, ECU-map,
//! DID-scan and live-data tabs. Run with `--demo` to browse synthetic sample
//! data without a car.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Top-level app: window layout, tab bar and command dispatch.
pub mod app;
/// Link-local address setup for the diagnostic cable on Linux.
pub mod linklocal;
/// The individual UI tabs.
pub mod tabs;
/// Colours, fonts and shared widget helpers.
pub mod theme;
/// Background worker that talks to the car, and the shared state it fills.
pub mod worker;

fn main() -> eframe::Result<()> {
    let demo = std::env::args().any(|a| a == "--demo");

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([800.0, 900.0])
            // Keep in step with `app::MIN_WINDOW`; the app shrinks the window
            // on the first frames if the screen is shorter than this.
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
