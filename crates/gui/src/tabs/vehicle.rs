use eframe::egui;

use crate::theme;
use crate::worker::VehicleData;

pub fn show(ui: &mut egui::Ui, data: Option<&VehicleData>) {
    let Some(v) = data else {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(theme::label("Press Read to load vehicle info"));
        });
        return;
    };

    let avail = ui.available_width();

    egui::ScrollArea::vertical().show(ui, |ui| {
        // ── Two-column layout like the design ──
        let left_w = avail * 0.58;
        let right_w = avail - left_w - 24.0;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::new(24.0, 0.0);

            // Left column: Identity
            ui.vertical(|ui| {
                ui.set_width(left_w);
                theme::section_header(ui, "IDENTITY");

                if let Some(ref vin) = v.vin {
                    theme::kv_row(ui, "VIN", vin);
                }
                if !v.factory_lines.is_empty() {
                    ui.add_space(6.0);
                    ui.label(theme::label("Build record"));
                    ui.add_space(4.0);
                    for line in &v.factory_lines {
                        if !line.is_empty() {
                            ui.label(
                                egui::RichText::new(line)
                                    .font(egui::FontId::monospace(13.0))
                                    .color(theme::TEXT),
                            );
                        }
                    }
                    ui.add_space(6.0);
                    // Bottom separator
                    let rect = ui.cursor();
                    let w = ui.available_width();
                    ui.painter().line_segment(
                        [egui::Pos2::new(rect.min.x, rect.min.y), egui::Pos2::new(rect.min.x + w, rect.min.y)],
                        egui::Stroke::new(1.0, theme::LINE_SOFT),
                    );
                    ui.add_space(2.0);
                }
                if let Some(pos) = v.key_pos {
                    let label = match pos {
                        0x00 => "Off",
                        0x01 => "Accessory",
                        0x02 => "Active",
                        0x0B => "Convenience",
                        _ => "Unknown",
                    };
                    theme::kv_row(ui, "Key position", &format!("{} (0x{:02X})", label, pos));
                }
                if let Some(secs) = v.uptime_secs {
                    let days = (secs / 86400.0) as u32;
                    let hours = ((secs % 86400.0) / 3600.0) as u32;
                    let mins = ((secs % 3600.0) / 60.0) as u32;
                    theme::kv_row(ui, "CEM uptime", &format!("{}d {}h {}m", days, hours, mins));
                }
            });

            // Right column: Odometer + Service
            ui.vertical(|ui| {
                ui.set_width(right_w);
                theme::section_header(ui, "ODOMETER");

                if let Some(km) = v.odometer_km {
                    let tile_w = ui.available_width();
                    let tile_h = 80.0;
                    let (tile_rect, _) = ui.allocate_exact_size(
                        egui::Vec2::new(tile_w, tile_h),
                        egui::Sense::hover(),
                    );
                    let p = ui.painter();
                    p.rect_filled(tile_rect, 0.0, theme::SURFACE);
                    p.rect_stroke(tile_rect, 0.0, egui::Stroke::new(1.0, theme::LINE_SOFT), egui::StrokeKind::Inside);

                    let px = 24.0;
                    let val_baseline = tile_rect.max.y - 20.0;
                    let font_val = egui::FontId::proportional(42.0);
                    let font_unit = egui::FontId::proportional(16.0);
                    let val_galley = p.layout_no_wrap(format!("{}", km), font_val.clone(), theme::ORANGE);
                    let unit_galley = p.layout_no_wrap("km".to_string(), font_unit.clone(), theme::TEXT_3);
                    let val_w = val_galley.size().x;
                    let val_h = val_galley.size().y;
                    let descent_offset = val_h * 0.12;
                    let unit_bottom = val_baseline - descent_offset;
                    p.galley(egui::Pos2::new(tile_rect.min.x + px, val_baseline - val_h), val_galley, theme::ORANGE);
                    p.galley(egui::Pos2::new(tile_rect.min.x + px + val_w + 8.0, unit_bottom - unit_galley.size().y), unit_galley, theme::TEXT_3);
                }

                // Tamper cross-check
                if !v.tamper.is_empty() {
                    ui.add_space(12.0);
                    let max_km = v.tamper.iter().map(|(_, k)| *k).max().unwrap_or(0);
                    let min_km = v.tamper.iter().map(|(_, k)| *k).min().unwrap_or(0);
                    let spread = max_km - min_km;

                    for (name, km) in &v.tamper {
                        theme::kv_row(ui, name, &format!("{} km", km));
                    }
                    ui.add_space(8.0);
                    let (spread_text, color) = if spread <= 20 {
                        (format!("Spread: {} km — OK", spread), theme::GREEN)
                    } else if spread <= 100 {
                        (format!("Spread: {} km — Minor", spread), theme::WARN)
                    } else {
                        (format!("Spread: {} km — WARNING", spread), theme::RED)
                    };
                    ui.label(
                        egui::RichText::new(spread_text)
                            .font(egui::FontId::proportional(12.0))
                            .color(color),
                    );
                }

                // Service intervals
                ui.add_space(24.0);
                theme::section_header(ui, "SERVICE INTERVALS");

                if let Some(km) = v.service_interval_km {
                    theme::kv_row(ui, "Interval (km)", &format!("{} km", km));
                }
                if let Some(d) = v.service_interval_days {
                    theme::kv_row(ui, "Interval (time)", &format!("{} days", d));
                }
                if let Some(h) = v.service_interval_hours {
                    theme::kv_row(ui, "Interval (motor)", &format!("{} hours", h));
                }

                if v.service_since_km.is_some() {
                    ui.add_space(16.0);
                    ui.label(theme::section_label("SINCE LAST SERVICE"));
                    ui.add_space(6.0);
                    if let Some(km) = v.service_since_km {
                        theme::kv_row(ui, "Distance", &format!("{} km", km));
                    }
                    if let Some(d) = v.service_since_days {
                        theme::kv_row(ui, "Time", &format!("{} days", d));
                    }
                    if let Some(h) = v.service_since_hours {
                        theme::kv_row(ui, "Motor hours", &format!("{}", h));
                    }
                }

                if v.service_used_km.is_some() {
                    ui.add_space(16.0);
                    ui.label(theme::section_label("USED TOWARD NEXT"));
                    ui.add_space(6.0);
                    if let Some(km) = v.service_used_km {
                        theme::kv_row(ui, "Distance", &format!("{} km", km));
                    }
                    if let Some(d) = v.service_used_days {
                        theme::kv_row(ui, "Time", &format!("{} days", d));
                    }
                    if let Some(h) = v.service_used_hours {
                        theme::kv_row(ui, "Motor hours", &format!("{}", h));
                    }
                }
            });
        });
    });
}
