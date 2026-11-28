use eframe::egui;
use std::sync::mpsc::Sender;

use crate::theme;
use crate::worker::Command;

/// Draw the connect screen: auto-discover or connect to the IP in `ip_input`,
/// sending the request on `tx`. `status` is the current status line.
pub fn show(ui: &mut egui::Ui, tx: &Sender<Command>, ip_input: &mut String, status: &str) {
    ui.add_space(56.0);

    let max_width = 700.0;
    let left_margin = ((ui.available_width() - max_width) / 2.0).max(40.0);

    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: left_margin as i8,
            right: 32,
            top: 0,
            bottom: 0,
        })
        .show(ui, |ui| {
            // Large editorial headline — "Connect to vehicle"
            // Design: 72px, weight 300, letter-spacing -.03em
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new("Connect to ")
                        .font(egui::FontId::proportional(64.0))
                        .color(theme::TEXT),
                );
                ui.label(
                    egui::RichText::new("vehicle")
                        .font(egui::FontId::proportional(64.0))
                        .color(theme::ORANGE),
                );
            });
            ui.add_space(18.0);

            // Subtitle — design: 16px, color text-2, line-height 1.6
            ui.label(
                egui::RichText::new(
                    "Plug the OBD interface, switch the car to accessory mode, then auto-\n\
                     discover on the diagnostic network — or enter the gateway address manually.",
                )
                .font(egui::FontId::proportional(16.0))
                .color(theme::TEXT_2),
            );
            ui.add_space(48.0);

            // Action cards stacked vertically
            let card_width = 560.0_f32.min(ui.available_width());

            // Auto-discover card
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                .inner_margin(egui::Margin::symmetric(32, 28))
                .show(ui, |ui| {
                    ui.set_width(card_width);
                    theme::section_header(ui, "AUTO-DISCOVER");
                    ui.horizontal(|ui| {
                        if theme::accent_button_with_icon(
                            ui,
                            "Scan network",
                            Some(theme::icon_search),
                        )
                        .clicked()
                        {
                            let _ = tx.send(Command::Connect { ip: None });
                        }
                        ui.add_space(16.0);
                        ui.label(theme::mono_dim("DoIP · 169.254/16"));
                    });
                });

            ui.add_space(1.0);

            // Manual address card
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                .inner_margin(egui::Margin::symmetric(32, 28))
                .show(ui, |ui| {
                    ui.set_width(card_width);
                    theme::section_header(ui, "MANUAL ADDRESS");

                    ui.label(
                        egui::RichText::new("GATEWAY IP")
                            .font(egui::FontId::proportional(12.0))
                            .color(theme::TEXT_2),
                    );
                    ui.add_space(4.0);
                    theme::underline_input(ui, ip_input, "169.254.4.10", card_width - 64.0);
                    ui.add_space(12.0);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 24.0;
                        meta_pair(ui, "Port", "13400");
                        meta_pair(ui, "Protocol", "DoIP / UDS");
                        meta_pair(ui, "Timeout", "2000 ms");
                    });
                    ui.add_space(20.0);

                    if theme::ghost_button_with_icon(ui, "Connect manually", Some(theme::icon_plug))
                        .clicked()
                        && !ip_input.is_empty()
                    {
                        let _ = tx.send(Command::Connect {
                            ip: Some(ip_input.clone()),
                        });
                    }
                });

            // Status line at the bottom
            if !status.is_empty() {
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("State ·")
                            .font(egui::FontId::proportional(12.0))
                            .color(theme::TEXT_3),
                    );
                    ui.label(
                        egui::RichText::new(status)
                            .font(egui::FontId::proportional(12.0))
                            .color(theme::TEXT_2),
                    );
                });
            }
        });
}

fn meta_pair(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            egui::RichText::new(label)
                .font(egui::FontId::proportional(12.0))
                .color(theme::TEXT_2),
        );
        ui.label(
            egui::RichText::new("·")
                .font(egui::FontId::proportional(12.0))
                .color(theme::TEXT_3),
        );
        ui.label(
            egui::RichText::new(value)
                .font(egui::FontId::monospace(12.0))
                .color(theme::TEXT_3),
        );
    });
}
