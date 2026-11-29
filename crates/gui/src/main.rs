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

/// The icon eframe gives the window and the running app.
///
/// Without one, eframe uses the egui logo. Inside a macOS app bundle the
/// bundle's icon is already right, and setting one at runtime would replace
/// it in the Dock, so an empty icon is given there. Run outside a bundle
/// (`cargo run`), macOS gets the same icon drawn on Apple's icon grid.
fn window_icon() -> eframe::egui::IconData {
    let png: &[u8] = if cfg!(target_os = "macos") {
        if in_app_bundle() {
            return eframe::egui::IconData::default();
        }
        include_bytes!("../icons/AppIcon.iconset/icon_256x256-2x.png")
    } else {
        include_bytes!("../icons/icon_256.png")
    };
    eframe::icon_data::from_png_bytes(png).expect("bundled icon is a valid PNG")
}

/// Whether this executable runs from inside a macOS `.app` bundle.
fn in_app_bundle() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"))
}

fn main() -> eframe::Result<()> {
    let demo = std::env::args().any(|a| a == "--demo");

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([800.0, 900.0])
            // Keep in step with `app::MIN_WINDOW`; the app shrinks the window
            // on the first frames if the screen is shorter than this.
            .with_min_inner_size([600.0, 500.0])
            .with_title("Polestar Diagnostics")
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Polestar Diagnostics",
        options,
        Box::new(move |cc| Ok(Box::new(app::DiagApp::new(&cc.egui_ctx, demo)))),
    )
}

#[cfg(test)]
mod tests {
    use super::{in_app_bundle, window_icon};

    #[test]
    fn window_icon_is_decoded_outside_a_bundle() {
        // Tests run from `target/`, never from an app bundle.
        let icon = window_icon();
        let side = if cfg!(target_os = "macos") { 512 } else { 256 };
        assert_eq!((icon.width, icon.height), (side, side));
        assert_eq!(icon.rgba.len(), (side * side * 4) as usize);
    }

    #[test]
    fn tests_do_not_run_in_an_app_bundle() {
        assert!(!in_app_bundle());
    }
}
