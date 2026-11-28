use eframe::egui;
use std::sync::mpsc::Sender;

use crate::theme;
use crate::worker::{Command, DidScanData};

/// UI state of the DID-scan tab.
pub struct DidScanState {
    /// Index of the selected ECU in `cma::ecu::ECUS`.
    pub ecu_idx: usize,
    /// First DID of the range, as typed (hex, no prefix).
    pub start_hex: String,
    /// Last DID of the range, as typed (hex, no prefix).
    pub end_hex: String,
    /// True while the ECU picker is open.
    pub ecu_dropdown_open: bool,
    dropdown_frame: u64,
}

impl Default for DidScanState {
    fn default() -> Self {
        Self {
            ecu_idx: 0,
            start_hex: "4900".to_string(),
            end_hex: "49FF".to_string(),
            ecu_dropdown_open: false,
            dropdown_frame: 0,
        }
    }
}

/// Draw the DID-scan tab: ECU and range controls that send a sweep on `tx`,
/// the sweep `progress` as `(done, total)`, and the hits in `data`.
pub fn show(
    ui: &mut egui::Ui,
    tx: &Sender<Command>,
    scan_state: &mut DidScanState,
    data: Option<&DidScanData>,
    progress: Option<(u32, u32)>,
) {
    let ecus = cma::ecu::ECUS;
    let avail = ui.available_width();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // ── Controls panel ──
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                .inner_margin(egui::Margin::symmetric(28, 24))
                .show(ui, |ui| {
                    ui.set_width(avail - 56.0);

                    // ECU selector — custom dropdown
                    ui.label(
                        egui::RichText::new("TARGET ECU")
                            .font(egui::FontId::proportional(12.0))
                            .color(theme::TEXT_2),
                    );
                    ui.add_space(4.0);
                    let selected_text = format!(
                        "{} — {} (0x{:04X})",
                        ecus[scan_state.ecu_idx].short_name,
                        ecus[scan_state.ecu_idx].long_name,
                        ecus[scan_state.ecu_idx].address,
                    );
                    let btn_width = ui.available_width();
                    let btn_h = 44.0;
                    let (btn_rect, btn_response) = ui.allocate_exact_size(
                        egui::Vec2::new(btn_width, btn_h),
                        egui::Sense::click(),
                    );
                    let btn_hovered = btn_response.hovered();
                    let btn_border = if btn_hovered || scan_state.ecu_dropdown_open { theme::ORANGE } else { theme::LINE };
                    ui.painter().rect_filled(btn_rect, 2.0, theme::SURFACE_2);
                    ui.painter().rect_stroke(btn_rect, 2.0, egui::Stroke::new(1.0_f32, btn_border), egui::StrokeKind::Inside);
                    ui.painter().text(
                        egui::Pos2::new(btn_rect.min.x + 14.0, btn_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        &selected_text,
                        egui::FontId::monospace(14.0),
                        theme::TEXT,
                    );
                    // Down arrow indicator
                    ui.painter().text(
                        egui::Pos2::new(btn_rect.max.x - 14.0, btn_rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        "▼",
                        egui::FontId::proportional(10.0),
                        theme::TEXT_3,
                    );
                    let current_frame = ui.ctx().cumulative_pass_nr();
                    if btn_response.clicked() {
                        scan_state.ecu_dropdown_open = !scan_state.ecu_dropdown_open;
                        scan_state.dropdown_frame = current_frame;
                    }
                    if scan_state.ecu_dropdown_open {
                        let dropdown_w = btn_rect.width();
                        let popup_id = egui::Id::unique("ecu_dropdown_area");
                        let area_resp = egui::Area::new(popup_id)
                            .order(egui::Order::Foreground)
                            .fixed_pos(btn_rect.left_bottom())
                            .show(ui.ctx(), |ui| {
                                egui::Frame::new()
                                    .fill(theme::SURFACE_2)
                                    .stroke(egui::Stroke::new(1.0_f32, theme::LINE))
                                    .inner_margin(4.0)
                                    .show(ui, |ui| {
                                        ui.set_width(dropdown_w - 10.0);
                                        egui::ScrollArea::vertical()
                                            .max_height(400.0)
                                            .auto_shrink([false, true])
                                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                                            .show(ui, |ui| {
                                                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                                                ui.set_width(dropdown_w - 24.0);
                                                for (i, ecu) in ecus.iter().enumerate() {
                                                    let text = format!(
                                                        "{} — {} (0x{:04X})",
                                                        ecu.short_name, ecu.long_name, ecu.address,
                                                    );
                                                    let is_selected = scan_state.ecu_idx == i;
                                                    let row_h = 30.0;
                                                    let (rect, response) = ui.allocate_exact_size(
                                                        egui::Vec2::new(dropdown_w - 24.0, row_h),
                                                        egui::Sense::click(),
                                                    );
                                                    let bg = if is_selected {
                                                        theme::ORANGE
                                                    } else if response.hovered() {
                                                        theme::SURFACE_3
                                                    } else {
                                                        egui::Color32::TRANSPARENT
                                                    };
                                                    ui.painter().rect_filled(rect, 0.0, bg);
                                                    let text_color = if is_selected {
                                                        theme::ACCENT_DARK
                                                    } else if response.hovered() {
                                                        theme::TEXT
                                                    } else {
                                                        theme::TEXT_2
                                                    };
                                                    ui.painter().text(
                                                        egui::Pos2::new(rect.min.x + 10.0, rect.center().y),
                                                        egui::Align2::LEFT_CENTER,
                                                        &text,
                                                        egui::FontId::monospace(13.0),
                                                        text_color,
                                                    );
                                                    if response.clicked() {
                                                        scan_state.ecu_idx = i;
                                                        scan_state.ecu_dropdown_open = false;
                                                    }
                                                }
                                            });
                                    });
                            });

                        if current_frame > scan_state.dropdown_frame + 1
                            && ui.input(|i| i.pointer.any_pressed()) {
                                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                                    if !area_resp.response.rect.contains(pos)
                                        && !btn_rect.contains(pos)
                                    {
                                        scan_state.ecu_dropdown_open = false;
                                    }
                                }
                            }
                    }

                    ui.add_space(16.0);

                    // DID range inputs — underline style
                    ui.label(
                        egui::RichText::new("DID RANGE")
                            .font(egui::FontId::proportional(12.0))
                            .color(theme::TEXT_2),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("0x")
                                .font(egui::FontId::monospace(20.0))
                                .color(theme::TEXT_3),
                        );
                        theme::underline_input(ui, &mut scan_state.start_hex, "4900", 100.0);
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new("—")
                                .font(egui::FontId::proportional(20.0))
                                .color(theme::TEXT_3),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new("0x")
                                .font(egui::FontId::monospace(20.0))
                                .color(theme::TEXT_3),
                        );
                        theme::underline_input(ui, &mut scan_state.end_hex, "49FF", 100.0);
                    });

                    ui.add_space(20.0);

                    // Scan button + progress
                    ui.horizontal(|ui| {
                        let scanning = progress.is_some();
                        ui.add_enabled_ui(!scanning, |ui| {
                            if theme::accent_button_with_icon(ui, "Run sweep", Some(theme::icon_search))
                                .clicked()
                            {
                                let start =
                                    u16::from_str_radix(&scan_state.start_hex, 16).unwrap_or(0);
                                let end =
                                    u16::from_str_radix(&scan_state.end_hex, 16).unwrap_or(0);
                                if start <= end {
                                    let _ = tx.send(Command::SweepDids {
                                        ecu: ecus[scan_state.ecu_idx].address,
                                        start,
                                        end,
                                    });
                                }
                            }
                        });

                        if let Some((done, total)) = progress {
                            ui.add_space(16.0);
                            ui.label(theme::mono_dim(&format!("{} / {}", done, total)));
                            ui.add_space(8.0);
                            let bar_w = 200.0_f32.min(ui.available_width() - 20.0);
                            let frac = done as f32 / total.max(1) as f32;
                            let (bar_rect, _) = ui.allocate_exact_size(
                                egui::Vec2::new(bar_w, 4.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(bar_rect, 2.0, theme::SURFACE_3);
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(
                                    bar_rect.min,
                                    egui::Vec2::new(bar_w * frac, 4.0),
                                ),
                                2.0,
                                theme::ORANGE,
                            );
                        }
                    });
                });

            ui.add_space(16.0);

            // ── Results table ──
            if let Some(d) = data {
                if d.hits.is_empty() {
                    ui.label(theme::label("No DIDs responded in this range."));
                } else {
                    egui::Frame::new()
                        .fill(theme::SURFACE)
                        .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                        .show(ui, |ui| {
                            ui.set_width(avail);
                            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;

                            // Header row
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(16, 12))
                                .show(ui, |ui| {
                                    ui.set_width(avail - 32.0);
                                    let copy_btns_w = 100.0;
                                    let col_widths = [80.0, 140.0];
                                    let val_w = avail - 32.0 - col_widths[0] - col_widths[1] - 60.0 - copy_btns_w;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 0.0;
                                        for (w, h) in [(col_widths[0], "DID"), (col_widths[1], "NAME"), (60.0, "SIZE"), (val_w, "VALUE"), (copy_btns_w, "")] {
                                            let (rect, _) = ui.allocate_exact_size(
                                                egui::Vec2::new(w, 16.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().text(
                                                egui::Pos2::new(rect.min.x, rect.center().y),
                                                egui::Align2::LEFT_CENTER,
                                                h,
                                                egui::FontId::proportional(11.0),
                                                theme::TEXT_3,
                                            );
                                        }
                                    });
                                });

                            // Header separator
                            let sep_rect = ui.cursor();
                            ui.painter().line_segment(
                                [
                                    egui::Pos2::new(sep_rect.min.x, sep_rect.min.y),
                                    egui::Pos2::new(sep_rect.min.x + avail, sep_rect.min.y),
                                ],
                                egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                            );

                            // Data rows
                            for (row_idx, (did, bytes)) in d.hits.iter().enumerate() {
                                if row_idx > 0 {
                                    let sep_rect = ui.cursor();
                                    ui.painter().line_segment(
                                        [
                                            egui::Pos2::new(sep_rect.min.x, sep_rect.min.y),
                                            egui::Pos2::new(sep_rect.min.x + avail, sep_rect.min.y),
                                        ],
                                        egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                                    );
                                }

                                egui::Frame::new()
                                    .inner_margin(egui::Margin::symmetric(16, 10))
                                    .show(ui, |ui| {
                                        ui.set_width(avail - 32.0);
                                        let copy_btns_w = 100.0;
                                        let col_widths = [80.0, 140.0];
                                        let val_w = avail - 32.0 - col_widths[0] - col_widths[1] - 60.0 - copy_btns_w;

                                        let hex_full: String = bytes
                                            .iter()
                                            .map(|b| format!("{:02X}", b))
                                            .collect::<Vec<_>>()
                                            .join(" ");
                                        let hex_preview: String = bytes
                                            .iter()
                                            .take(24)
                                            .map(|b| format!("{:02X}", b))
                                            .collect::<Vec<_>>()
                                            .join(" ");
                                        let suffix = if bytes.len() > 24 { " …" } else { "" };

                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 0.0;

                                            let known = cma::did::lookup(*did);
                                            let name = known.map_or_else(
                                                String::new,
                                                |d| d.symbol.to_string(),
                                            );

                                            let cells: &[(f32, egui::RichText, bool)] = &[
                                                (col_widths[0], egui::RichText::new(format!("0x{:04X}", did))
                                                    .font(egui::FontId::monospace(13.0)).color(theme::ORANGE), true),
                                                (col_widths[1], egui::RichText::new(&name)
                                                    .font(egui::FontId::proportional(13.0)).color(theme::TEXT), true),
                                                (60.0, egui::RichText::new(format!("{}", bytes.len()))
                                                    .font(egui::FontId::monospace(13.0)).color(theme::TEXT_2), true),
                                                (val_w, egui::RichText::new(format!("{}{}", hex_preview, suffix))
                                                    .font(egui::FontId::monospace(11.0)).color(theme::TEXT_3), true),
                                            ];
                                            for (w, text, selectable) in cells {
                                                let (rect, _) = ui.allocate_exact_size(
                                                    egui::Vec2::new(*w, 18.0),
                                                    egui::Sense::hover(),
                                                );
                                                let mut child = ui.new_child(
                                                    egui::UiBuilder::new()
                                                        .max_rect(rect)
                                                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                                                );
                                                child.add(egui::Label::new(text.clone())
                                                    .selectable(*selectable)
                                                    .wrap_mode(egui::TextWrapMode::Truncate));
                                            }

                                            // Copy buttons
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            let btn_font = egui::FontId::proportional(10.0);
                                            let btn_h = 18.0;
                                            if ui.add_sized([46.0, btn_h], egui::Button::new(
                                                egui::RichText::new("HEX").font(btn_font.clone()).color(theme::TEXT_2),
                                            ).fill(theme::SURFACE_3).stroke(egui::Stroke::NONE)).clicked() {
                                                ui.ctx().copy_text(hex_full.clone());
                                            }
                                            if ui.add_sized([46.0, btn_h], egui::Button::new(
                                                egui::RichText::new("BIN").font(btn_font).color(theme::TEXT_2),
                                            ).fill(theme::SURFACE_3).stroke(egui::Stroke::NONE)).clicked() {
                                                let bin: String = bytes
                                                    .iter()
                                                    .map(|b| format!("{:08b}", b))
                                                    .collect::<Vec<_>>()
                                                    .join(" ");
                                                ui.ctx().copy_text(bin);
                                            }
                                        });
                                    });
                            }
                        });

                    ui.add_space(8.0);
                    ui.label(theme::mono_dim(&format!(
                        "{} DID(s) responded on {}",
                        d.hits.len(),
                        d.ecu_name,
                    )));
                }
            }
        });
}
