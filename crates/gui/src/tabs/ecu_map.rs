use eframe::egui;

use crate::theme;
use crate::worker::DtcData;
use cma::ecu::ECUS;

/// Draw the ECU map: one tile per known ECU, marked with probe results from
/// `data` when a scan has run.
pub fn show(ui: &mut egui::Ui, data: Option<&DtcData>) {
    ui.set_width(ui.available_width());

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = ui.available_width();
            let cols = 3;
            let gap = 1.0;
            let col_w = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
            let tile_h = 110.0;
            let px = 24.0_f32;
            let py = 18.0_f32;

            let ecus: Vec<_> = ECUS.iter().collect();
            let rows: Vec<_> = ecus.chunks(cols).collect();

            // ECU grid — painter-based tiles
            for row in rows.iter() {
                let _row_top_y = ui.cursor().min.y;
                let (row_rect, _) =
                    ui.allocate_exact_size(egui::Vec2::new(avail, tile_h), egui::Sense::hover());

                for (col_idx, ecu) in row.iter().enumerate() {
                    let x = row_rect.min.x + (col_w + gap) * col_idx as f32;
                    let tile = egui::Rect::from_min_size(
                        egui::Pos2::new(x, row_rect.min.y),
                        egui::Vec2::new(col_w, tile_h),
                    );

                    let status = data.and_then(|d| {
                        d.probe_results
                            .iter()
                            .find(|r| r.ecu.address == ecu.address)
                    });
                    let is_online = status.is_some_and(|r| r.present);
                    let dtc_count = data.map_or(0, |d| {
                        d.dtcs
                            .iter()
                            .filter(|dtc| dtc.resolved.ecu_short == Some(ecu.short_name))
                            .count()
                    });

                    let p = ui.painter();

                    // Tile background
                    p.rect_filled(tile, 0.0, theme::SURFACE);
                    p.rect_stroke(
                        tile,
                        0.0,
                        egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                        egui::StrokeKind::Inside,
                    );

                    // Address (top-left, mono, small)
                    p.text(
                        egui::Pos2::new(tile.min.x + px, tile.min.y + py),
                        egui::Align2::LEFT_TOP,
                        format!("0x{:04X}", ecu.address),
                        egui::FontId::monospace(11.0),
                        theme::TEXT_3,
                    );

                    // Status pip (top-right)
                    let pip_size = 8.0;
                    let pip_color = if !data.is_some() {
                        theme::TEXT_3
                    } else if is_online {
                        theme::GREEN
                    } else {
                        theme::TEXT_3
                    };
                    let pip_rect = egui::Rect::from_min_size(
                        egui::Pos2::new(tile.max.x - px - pip_size, tile.min.y + py + 1.0),
                        egui::Vec2::splat(pip_size),
                    );
                    p.rect_filled(pip_rect, 2.0, pip_color);

                    // Short name (large, bold)
                    p.text(
                        egui::Pos2::new(tile.min.x + px, tile.min.y + py + 16.0),
                        egui::Align2::LEFT_TOP,
                        ecu.short_name,
                        egui::FontId::proportional(18.0),
                        theme::TEXT,
                    );

                    // Long name (small, dim, clipped)
                    let desc_max_w = col_w - px * 2.0;
                    let desc_galley = p.layout(
                        ecu.long_name.to_string(),
                        egui::FontId::proportional(12.0),
                        theme::TEXT_2,
                        desc_max_w,
                    );
                    let desc_pos = egui::Pos2::new(tile.min.x + px, tile.min.y + py + 40.0);
                    let clip =
                        egui::Rect::from_min_size(desc_pos, egui::Vec2::new(desc_max_w, 16.0));
                    p.with_clip_rect(clip)
                        .galley(desc_pos, desc_galley, theme::TEXT_2);

                    // Bottom row: status label + DTC count
                    let bottom_y = tile.max.y - py;
                    let status_text = if data.is_none() {
                        ""
                    } else if is_online {
                        "OK"
                    } else {
                        "Offline"
                    };
                    let status_color = theme::TEXT_3;
                    if !status_text.is_empty() {
                        p.text(
                            egui::Pos2::new(tile.min.x + px, bottom_y),
                            egui::Align2::LEFT_BOTTOM,
                            status_text,
                            egui::FontId::proportional(12.0),
                            status_color,
                        );
                    }

                    if dtc_count > 0 {
                        let dtc_text =
                            format!("{} DTC{}", dtc_count, if dtc_count == 1 { "" } else { "s" });
                        p.text(
                            egui::Pos2::new(tile.max.x - px, bottom_y),
                            egui::Align2::RIGHT_BOTTOM,
                            &dtc_text,
                            egui::FontId::proportional(12.0),
                            theme::WARN,
                        );
                    }
                }
            }

            // Summary stats row
            if let Some(d) = data {
                ui.add_space(24.0);
                let present = d.probe_results.iter().filter(|r| r.present).count();
                let total = d.probe_results.len();
                let total_dtcs: usize = d.dtcs.len();

                let stat_cols = 3;
                let stat_w = (avail - gap * (stat_cols as f32 - 1.0)) / stat_cols as f32;
                let stat_h = 80.0;

                let (stat_row, _) =
                    ui.allocate_exact_size(egui::Vec2::new(avail, stat_h), egui::Sense::hover());

                let stats: &[(&str, String, Option<egui::Color32>)] = &[
                    (
                        "MODULES RESPONDING",
                        format!("{} / {}", present, total),
                        None,
                    ),
                    (
                        "TOTAL DTCS",
                        format!("{}", total_dtcs),
                        if total_dtcs > 0 {
                            Some(theme::WARN)
                        } else {
                            None
                        },
                    ),
                    ("ABSENT", format!("{}", total - present), None),
                ];

                let p = ui.painter();
                for (i, (label, value, color)) in stats.iter().enumerate() {
                    let x = stat_row.min.x + (stat_w + gap) * i as f32;
                    let r = egui::Rect::from_min_size(
                        egui::Pos2::new(x, stat_row.min.y),
                        egui::Vec2::new(stat_w, stat_h),
                    );
                    p.rect_filled(r, 0.0, theme::SURFACE);
                    p.rect_stroke(
                        r,
                        0.0,
                        egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                        egui::StrokeKind::Inside,
                    );

                    p.text(
                        egui::Pos2::new(r.min.x + px, r.min.y + 16.0),
                        egui::Align2::LEFT_TOP,
                        *label,
                        egui::FontId::proportional(11.0),
                        theme::TEXT_2,
                    );
                    p.text(
                        egui::Pos2::new(r.min.x + px, r.max.y - 16.0),
                        egui::Align2::LEFT_BOTTOM,
                        value,
                        egui::FontId::proportional(28.0),
                        color.unwrap_or(theme::TEXT),
                    );
                }
            }
        });
}
