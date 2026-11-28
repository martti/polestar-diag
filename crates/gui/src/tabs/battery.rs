use eframe::egui;

use crate::theme;
use crate::worker::BatteryData;
use cma::decode::{CellLayout, CellStats, TEMP_BAND_CENTRES_C};

/// Draw the battery tab for `data`, or a prompt to read it when `None`.
pub fn show(ui: &mut egui::Ui, data: Option<&BatteryData>) {
    let Some(b) = data else {
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.label(theme::label("Press Read pack to load battery data"));
        });
        return;
    };

    egui::ScrollArea::vertical().show(ui, |ui| {
        // ── Top stats: 4 tiles in a row ──
        // Design: SoH is wider (~40%), the other 3 share the rest equally
        let avail = ui.available_width();
        let gap = 1.0;
        let hero_w = avail * 0.4;
        let stat_w = (avail - hero_w - gap * 3.0) / 3.0;
        let tile_h = 220.0;
        let px = 24.0_f32;
        let py = 22.0_f32;

        let widths = [hero_w, stat_w, stat_w, stat_w];

        // Allocate the full row
        let (row_rect, _) = ui.allocate_exact_size(
            egui::Vec2::new(avail, tile_h),
            egui::Sense::hover(),
        );

        // Compute tile rects
        let mut tile_rects = Vec::new();
        let mut x = row_rect.min.x;
        for (i, &w) in widths.iter().enumerate() {
            let r = egui::Rect::from_min_size(
                egui::Pos2::new(x, row_rect.min.y),
                egui::Vec2::new(w, tile_h),
            );
            ui.painter().rect_filled(r, 0.0, theme::SURFACE);
            ui.painter().rect_stroke(r, 0.0, egui::Stroke::new(1.0_f32, theme::LINE_SOFT), egui::StrokeKind::Inside);
            tile_rects.push(r);
            x += w + if i < 3 { gap } else { 0.0 };
        }

        // Helper: paint text at absolute position
        let p = ui.painter().clone();
        let font_label = egui::FontId::proportional(12.0);
        let font_hero = egui::FontId::proportional(88.0);
        let font_stat = egui::FontId::proportional(36.0);
        let font_unit_hero = egui::FontId::proportional(28.0);
        let font_unit = egui::FontId::proportional(16.0);
        let font_sub = egui::FontId::monospace(12.0);

        // Tile 0: SoH (hero)
        {
            let r = tile_rects[0];
            p.text(
                egui::Pos2::new(r.min.x + px, r.min.y + py),
                egui::Align2::LEFT_TOP,
                "STATE OF HEALTH",
                font_label.clone(), theme::TEXT_2,
            );
            if let Some(soh) = b.soh {
                let bar_area = 40.0;
                let val_baseline = r.max.y - py - bar_area;
                let val_galley = p.layout_no_wrap(
                    format!("{:.1}", soh), font_hero.clone(), theme::ORANGE,
                );
                let unit_galley = p.layout_no_wrap(
                    "%".to_string(), font_unit_hero.clone(), theme::TEXT_2,
                );
                let val_w = val_galley.size().x;
                let val_h = val_galley.size().y;
                // Align baselines: the unit's bottom should sit ~15% of val font size
                // above val_baseline (matching the digit descender line)
                let descent_offset = val_h * 0.12;
                let unit_bottom = val_baseline - descent_offset;
                p.galley(egui::Pos2::new(r.min.x + px, val_baseline - val_h), val_galley, theme::ORANGE);
                p.galley(
                    egui::Pos2::new(r.min.x + px + val_w + 8.0, unit_bottom - unit_galley.size().y),
                    unit_galley, theme::TEXT_2,
                );
                // Progress bar
                let bar_y = val_baseline + 14.0;
                let bar_w = r.width() - px * 2.0;
                let bar_rect = egui::Rect::from_min_size(
                    egui::Pos2::new(r.min.x + px, bar_y),
                    egui::Vec2::new(bar_w, 3.0),
                );
                p.rect_filled(bar_rect, 1.5, theme::SURFACE_3);
                p.rect_filled(
                    egui::Rect::from_min_size(bar_rect.min, egui::Vec2::new(bar_w * soh / 100.0, 3.0)),
                    1.5, theme::ORANGE,
                );
                p.text(
                    egui::Pos2::new(r.min.x + px, bar_y + 10.0),
                    egui::Align2::LEFT_TOP,
                    "Capacity vs. new · 78 kWh nom.",
                    font_sub.clone(), theme::TEXT_3,
                );
            }
        }

        // Tile 1: SoC
        {
            let r = tile_rects[1];
            p.text(
                egui::Pos2::new(r.min.x + px, r.min.y + py),
                egui::Align2::LEFT_TOP,
                "STATE OF CHARGE", font_label.clone(), theme::TEXT_2,
            );
            {
                let soc = b.soc.or_else(|| {
                    b.pack.as_ref().map(|pk| estimate_soc_from_ocv(pk.pack_avg_mv()))
                });
                if let Some(soc) = soc {
                    let val_baseline = r.max.y - py - 20.0;
                    let val_galley = p.layout_no_wrap(format!("{:.0}", soc), font_stat.clone(), theme::TEXT);
                    let unit_galley = p.layout_no_wrap("%".to_string(), font_unit.clone(), theme::TEXT_2);
                    let val_w = val_galley.size().x;
                    let val_h = val_galley.size().y;
                    let descent_offset = val_h * 0.12;
                    let unit_bottom = val_baseline - descent_offset;
                    p.galley(egui::Pos2::new(r.min.x + px, val_baseline - val_h), val_galley, theme::TEXT);
                    p.galley(egui::Pos2::new(r.min.x + px + val_w + 6.0, unit_bottom - unit_galley.size().y), unit_galley, theme::TEXT_2);
                    let sub_text = if let Some(rem) = b.capacity_remaining_kwh {
                        format!("{:.1} kWh remaining", rem)
                    } else {
                        let range_est = (soc / 100.0 * 440.0) as u32;
                        format!("≈ {} km range", range_est)
                    };
                    p.text(
                        egui::Pos2::new(r.min.x + px, val_baseline + 4.0),
                        egui::Align2::LEFT_TOP,
                        &sub_text, font_sub.clone(), theme::TEXT_3,
                    );
                }
            }
        }

        // Tile 2: Pack voltage
        {
            let r = tile_rects[2];
            p.text(
                egui::Pos2::new(r.min.x + px, r.min.y + py),
                egui::Align2::LEFT_TOP,
                "PACK VOLTAGE", font_label.clone(), theme::TEXT_2,
            );
            {
                let voltage = b.pack_voltage.or_else(|| {
                    b.pack.as_ref().map(|pk| pk.estimated_pack_voltage())
                });
                if let Some(v) = voltage {
                    let val_baseline = r.max.y - py - 20.0;
                    let val_galley = p.layout_no_wrap(format!("{:.1}", v), font_stat.clone(), theme::TEXT);
                    let unit_galley = p.layout_no_wrap("V".to_string(), font_unit.clone(), theme::TEXT_2);
                    let val_w = val_galley.size().x;
                    let val_h = val_galley.size().y;
                    let descent_offset = val_h * 0.12;
                    let unit_bottom = val_baseline - descent_offset;
                    p.galley(egui::Pos2::new(r.min.x + px, val_baseline - val_h), val_galley, theme::TEXT);
                    p.galley(egui::Pos2::new(r.min.x + px + val_w + 6.0, unit_bottom - unit_galley.size().y), unit_galley, theme::TEXT_2);
                    let sub = if let Some(a) = b.pack_current {
                        format!("{:.1} A · {:.1} kW", a, v * a / 1000.0)
                    } else {
                        "HV bus".to_string()
                    };
                    p.text(
                        egui::Pos2::new(r.min.x + px, val_baseline + 4.0),
                        egui::Align2::LEFT_TOP,
                        &sub, font_sub.clone(), theme::TEXT_3,
                    );
                }
            }
        }

        // Tile 3: Pack temp
        {
            let r = tile_rects[3];
            p.text(
                egui::Pos2::new(r.min.x + px, r.min.y + py),
                egui::Align2::LEFT_TOP,
                "PACK TEMP", font_label.clone(), theme::TEXT_2,
            );
            {
                let temp = b.temp_avg_c.map(|t| t as f32).or(b.pack_temp_c);
                if let Some(t) = temp {
                    let val_baseline = r.max.y - py - 20.0;
                    let val_galley = p.layout_no_wrap(format!("{:.0}", t), font_stat.clone(), theme::TEXT);
                    let unit_galley = p.layout_no_wrap("°C".to_string(), font_unit.clone(), theme::TEXT_2);
                    let val_w = val_galley.size().x;
                    let val_h = val_galley.size().y;
                    let descent_offset = val_h * 0.12;
                    let unit_bottom = val_baseline - descent_offset;
                    p.galley(egui::Pos2::new(r.min.x + px, val_baseline - val_h), val_galley, theme::TEXT);
                    p.galley(egui::Pos2::new(r.min.x + px + val_w + 6.0, unit_bottom - unit_galley.size().y), unit_galley, theme::TEXT_2);
                    let sub = match (b.temp_min_c, b.temp_max_c) {
                        (Some(mn), Some(mx)) => format!("{} / {} min·max", mn, mx),
                        _ => String::new(),
                    };
                    if !sub.is_empty() {
                        p.text(
                            egui::Pos2::new(r.min.x + px, val_baseline + 4.0),
                            egui::Align2::LEFT_TOP,
                            &sub, font_sub.clone(), theme::TEXT_3,
                        );
                    }
                }
            }
        }

        ui.add_space(24.0);

        // ── First row: pack details | 12V system | temperature history ──
        ui.columns(3, |cols| {
            {
                let ui = &mut cols[0];
                theme::section_header(ui, "PACK DETAILS");

                // Cell stats from community DIDs (0x4505-0x4508)
                if let Some(avg) = b.cell_avg_mv {
                    theme::kv_row(ui, "Cell average", &format!("{} mV", avg));
                } else if let Some(ref pack) = b.pack {
                    theme::kv_row(ui, "Cell average", &format!("{} mV", pack.pack_avg_mv()));
                }
                if let (Some(mn), Some(mx)) = (b.cell_min_mv, b.cell_max_mv) {
                    theme::kv_row(ui, "Cell min / max", &format!("{} / {} mV", mn, mx));
                } else if let Some(ref pack) = b.pack {
                    theme::kv_row(ui, "Cell min / max", &format!("{} / {} mV", pack.pack_min_mv(), pack.pack_max_mv()));
                }
                if let Some(delta) = b.cell_delta_mv {
                    theme::kv_row(ui, "Pack delta", &format!("{} mV", delta));
                } else if let Some(ref pack) = b.pack {
                    theme::kv_row(ui, "Pack delta", &format!("{} mV", pack.pack_delta_mv()));
                }
                if let (Some(rem), Some(total)) = (b.capacity_remaining_kwh, b.capacity_total_kwh) {
                    theme::kv_row(ui, "Capacity", &format!("{:.1} / {:.1} kWh", rem, total));
                }
                if let (Some(mc), Some(cpm)) = (b.module_count, b.cells_per_module) {
                    theme::kv_row(ui, "Modules · cells", &format!("{} × {}", mc, cpm));
                } else if let Some(ref pack) = b.pack {
                    theme::kv_row(ui, "Modules · cells", &format!("{} × 4", pack.read_count()));
                }
                if let Some(ref c) = b.charge {
                    let or_dash = |v: Option<u16>| v.map_or("—".to_string(), |n| n.to_string());
                    theme::kv_row(
                        ui,
                        "Charge sessions",
                        &format!("{} AC · {} DC", or_dash(c.ac_sessions), or_dash(c.dc_sessions)),
                    );
                    if let Some(kwh) = c.ac_total_raw {
                        theme::kv_row(ui, "AC energy (unconfirmed)", &format!("{} kWh?", kwh));
                    }
                }
                if let (Some(cin), Some(cout)) = (b.coolant_in_c, b.coolant_out_c) {
                    theme::kv_row(ui, "Coolant in / out", &format!("{} / {} °C", cin, cout));
                }

            }
            {
                let ui = &mut cols[1];
                theme::section_header(ui, "12V SYSTEM");
                if let Some(pct) = b.aux_charge {
                    theme::kv_row(ui, "Aux battery charge", &format!("{:.1} %", pct));
                }
                if let Some(ma) = b.quiescent_ma {
                    theme::kv_row(ui, "Quiescent current", &format!("{:.1} mA", ma));
                }
                // Sleep-current history (CEM 0x40D7): how often the 12V
                // sleep current fell into each band.
                if let Some(ref h) = b.quiescent_hist {
                    let total: u32 = h.bins.iter().map(|&c| c as u32).sum();
                    if total > 0 {
                        ui.add_space(10.0);
                        ui.label(theme::section_label("SLEEP CURRENT HISTORY"));
                        ui.add_space(4.0);
                        let max_count = *h.bins.iter().max().unwrap_or(&1).max(&1);
                        for (i, &count) in h.bins.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let lo = cma::decode::QUIESCENT_BAND_LOWS_MA[i];
                                let band = if i + 1 == h.bins.len() {
                                    format!("{lo}+ mA")
                                } else {
                                    format!("{}–{} mA", lo, cma::decode::QUIESCENT_BAND_HIGHS_MA[i])
                                };
                                ui.label(
                                    egui::RichText::new(format!("{band:>9}"))
                                        .font(egui::FontId::monospace(12.0))
                                        .color(theme::TEXT_3),
                                );
                                let frac = count as f32 / max_count as f32;
                                let bar_width = frac * (ui.available_width() - 60.0).max(0.0);
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::Vec2::new(bar_width, 12.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(rect, 0.0, theme::ORANGE);
                                ui.label(theme::mono_dim(&format!("{:.0} %", 100.0 * count as f32 / total as f32)));
                            });
                        }
                        ui.add_space(4.0);
                        ui.label(theme::mono_dim("Share of recorded sleep-current samples per band."));
                    }
                }

            }
            {
                let ui = &mut cols[2];
                // Temperature histogram
                if let Some(ref h) = b.temp_hist {
                    theme::section_header(ui, "TEMPERATURE HISTORY");
                    let max_count = *h.bins.iter().max().unwrap_or(&1).max(&1);
                    for (i, &count) in h.bins.iter().enumerate() {
                        if count == 0 && !(2..=9).contains(&i) {
                            continue;
                        }
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{:>4}°C", TEMP_BAND_CENTRES_C[i]))
                                    .font(egui::FontId::monospace(12.0))
                                    .color(theme::TEXT_3),
                            );
                            let frac = count as f32 / max_count as f32;
                            let bar_width = frac * (ui.available_width() - 60.0).max(0.0);
                            let (rect, _) = ui.allocate_exact_size(
                                egui::Vec2::new(bar_width, 12.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(rect, 0.0, theme::ORANGE);
                            ui.label(theme::mono_dim(&format!("{}", count)));
                        });
                    }
                    ui.add_space(4.0);
                    ui.label(theme::mono_dim(&format!("Total: {} hours", h.total)));
                }
            }
        });

        // ── Full width: cell data ──
        // Pack layout warnings: data from a layout we haven't verified.
        match &b.cell_layout {
            CellLayout::Mismatch(why) => {
                ui.add_space(20.0);
                theme::section_header(ui, "CELL DATA");
                ui.label(theme::value("Per-cell data hidden: the sources disagree"));
                ui.label(theme::mono_dim(&format!("{why}. This pack layout isn't recognised.")));
            }
            CellLayout::Cells(n) if !b.cell_layout.is_verified_108() => {
                ui.add_space(20.0);
                ui.label(theme::mono_dim(&format!(
                    "Pack with {n} cell groups: read consistently, but only the 108-group pack is verified."
                )));
            }
            _ => {}
        }

        ui.add_space(20.0);
        theme::section_header(
            ui,
            if temps_in_voltage_table(b) { "CELL VOLTAGES & MODULE TEMPERATURES" } else { "CELL VOLTAGES" },
        );
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(theme::mono_dim("max"));
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 0.0, theme::GREEN);
                ui.add_space(10.0);
                ui.label(theme::mono_dim("min"));
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 0.0, theme::RED);
            });
        });
        ui.add_space(6.0);

        if let Some(ref pack) = b.pack {
            let pack_min = pack.pack_min_mv();
            let pack_max = pack.pack_max_mv();
            let num_rows = pack.modules.len();
            // On the verified pack, each row also shows its module's
            // two temperature sensors.
            let temps = b.module_temps.as_ref().filter(|_| temps_in_voltage_table(b));
            let t_range = temps.and_then(|t| Some((t.min()?, t.max()?)));
            let mut headers = vec!["Mod", "Cell 1", "Cell 2", "Cell 3", "Cell 4", "Δ mV"];
            if temps.is_some() {
                headers.extend(["T1 °C", "T2 °C"]);
            }
            let row_h = 32.0;
            let header_h = 36.0;
            let col_pad = 14.0;
            let table_w = ui.available_width();
            let mod_col_w = 56.0;
            let delta_col_w = 64.0;
            let temp_col_w = if temps.is_some() { 64.0 } else { 0.0 };
            let cell_col_w = (table_w - mod_col_w - delta_col_w - 2.0 * temp_col_w) / 4.0;
            let col_widths =
                [mod_col_w, cell_col_w, cell_col_w, cell_col_w, cell_col_w, delta_col_w, temp_col_w, temp_col_w];
            let total_h = header_h + row_h * num_rows as f32;

            let (table_rect, _) = ui.allocate_exact_size(
                egui::Vec2::new(table_w, total_h),
                egui::Sense::hover(),
            );

            let tp = ui.painter();
            // Table background
            tp.rect_filled(table_rect, 0.0, theme::SURFACE);
            tp.rect_stroke(table_rect, 0.0, egui::Stroke::new(1.0_f32, theme::LINE_SOFT), egui::StrokeKind::Inside);

            let font_hdr = egui::FontId::proportional(11.0);
            let font_cell = egui::FontId::monospace(13.0);

            // Header row
            let mut cx = table_rect.min.x;
            for (i, &h) in headers.iter().enumerate() {
                let align = if i == 0 { egui::Align2::LEFT_CENTER } else { egui::Align2::RIGHT_CENTER };
                let tx = if i == 0 { cx + col_pad } else { cx + col_widths[i] - col_pad };
                tp.text(
                    egui::Pos2::new(tx, table_rect.min.y + header_h / 2.0),
                    align, h, font_hdr.clone(), theme::TEXT_3,
                );
                cx += col_widths[i];
            }
            // Header bottom line
            let header_bottom = table_rect.min.y + header_h;
            tp.line_segment(
                [
                    egui::Pos2::new(table_rect.min.x, header_bottom),
                    egui::Pos2::new(table_rect.max.x, header_bottom),
                ],
                egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
            );

            // Data rows
            for (row_idx, m) in pack.modules.iter().enumerate() {
                let row_top = header_bottom + row_idx as f32 * row_h;
                let row_cy = row_top + row_h / 2.0;

                // Row separator
                if row_idx > 0 {
                    tp.line_segment(
                        [
                            egui::Pos2::new(table_rect.min.x, row_top),
                            egui::Pos2::new(table_rect.max.x, row_top),
                        ],
                        egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                    );
                }

                let mut cx = table_rect.min.x;

                // Module number
                tp.text(
                    egui::Pos2::new(cx + col_pad, row_cy),
                    egui::Align2::LEFT_CENTER,
                    format!("{:02}", row_idx + 1),
                    font_cell.clone(), theme::TEXT_2,
                );
                cx += col_widths[0];

                // Temperatures first (they don't depend on the voltages).
                if let Some(t) = temps {
                    let tx0: f32 = table_rect.min.x + col_widths[..6].iter().sum::<f32>();
                    let pair = t.pairs.get(row_idx).copied().unwrap_or([None, None]);
                    for (k, v) in pair.iter().enumerate() {
                        let (text, color) = match (v, t_range) {
                            (Some(v), Some((lo, hi))) => (format!("{:.1}", v), temp_color(*v, lo, hi)),
                            _ => ("—".to_string(), theme::TEXT_3),
                        };
                        tp.text(
                            egui::Pos2::new(tx0 + temp_col_w * (k as f32 + 1.0) - col_pad, row_cy),
                            egui::Align2::RIGHT_CENTER,
                            &text,
                            font_cell.clone(), color,
                        );
                    }
                }

                // 4 cell voltages; a module that couldn't be read keeps
                // its row (so numbering stays right) and shows dashes.
                let Some(m) = m else {
                    for ci in 0..5 {
                        tp.text(
                            egui::Pos2::new(cx + col_widths[ci + 1] - col_pad, row_cy),
                            egui::Align2::RIGHT_CENTER,
                            "—",
                            font_cell.clone(), theme::TEXT_3,
                        );
                        cx += col_widths[ci + 1];
                    }
                    continue;
                };
                for (ci, &v) in m.cells_mv.iter().enumerate() {
                    let color = cell_color(v, pack_min, pack_max);
                    tp.text(
                        egui::Pos2::new(cx + col_widths[ci + 1] - col_pad, row_cy),
                        egui::Align2::RIGHT_CENTER,
                        format!("{}", v),
                        font_cell.clone(), color,
                    );
                    cx += col_widths[ci + 1];
                }

                // Delta
                let delta = m.delta_mv();
                let dc = if delta <= 5 { theme::GREEN } else if delta <= 15 { theme::WARN } else { theme::RED };
                tp.text(
                    egui::Pos2::new(cx + col_widths[5] - col_pad, row_cy),
                    egui::Align2::RIGHT_CENTER,
                    format!("{}", delta),
                    font_cell.clone(), dc,
                );
            }
            if let (Some(t), Some((lo, hi))) = (temps, t_range) {
                ui.add_space(4.0);
                ui.label(theme::mono_dim(&format!(
                    "T1/T2: module temperature sensors · {} sensors · mean {:.1} °C · range {:.1} – {:.1} °C",
                    t.count(),
                    t.mean().unwrap_or(0.0),
                    lo,
                    hi,
                )));
            }
        }
        // Balance status note
        if let Some(ref pack) = b.pack {
            ui.add_space(16.0);
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                .inner_margin(16.0)
                .show(ui, |ui| {
                    // Orange left accent
                    let rect = ui.cursor();
                    ui.painter().line_segment(
                        [
                            egui::Pos2::new(rect.min.x - 16.0, rect.min.y - 4.0),
                            egui::Pos2::new(rect.min.x - 16.0, rect.min.y + 40.0),
                        ],
                        egui::Stroke::new(2.0_f32, theme::ORANGE),
                    );
                    let delta = pack.pack_delta_mv();
                    if delta <= 15 {
                        ui.label(theme::value("Pack is within balance window"));
                        ui.add_space(4.0);
                        ui.label(theme::label(&format!(
                            "Δ {} mV across {} modules. No balancing intervention needed.",
                            delta, pack.read_count(),
                        )));
                    } else {
                        ui.label(theme::value("Pack delta is elevated"));
                        ui.add_space(4.0);
                        ui.label(theme::label(&format!(
                            "Δ {} mV across {} modules. Consider a full charge cycle.",
                            delta, pack.read_count(),
                        )));
                    }
                });
        }


        // ── Full width: cell health, (unmerged) module temperatures, history ──
        // Cell health: per-cell SoH (0x480E) and capacity (0x4982).
        if let Some(soh) = b.cells.soh_pct.as_deref().and_then(CellStats::of) {
            ui.add_space(20.0);
            theme::section_header(ui, "CELL HEALTH");
            theme::kv_row(ui, "Weakest cell SoH", &format!("{:.2} %  (cell {})", soh.min, soh.min_cell));
            theme::kv_row(ui, "Strongest cell SoH", &format!("{:.2} %  (cell {})", soh.max, soh.max_cell));
            theme::kv_row(ui, "Mean · spread", &format!("{:.2} % · {:.2} %", soh.mean, soh.spread()));
            if let Some(cap) = b.cells.capacity_ah.as_deref().and_then(CellStats::of) {
                theme::kv_row(
                    ui,
                    "Capacity min / mean / max",
                    &format!("{:.1} / {:.1} / {:.1} Ah", cap.min, cap.mean, cap.max),
                );
            }
            ui.add_space(4.0);
            let nominal = b
                .cells
                .nominal_capacity_ah()
                .map_or(String::new(), |n| format!(" Capacity = SoH × {n:.1} Ah nominal."));
            ui.label(theme::mono_dim(&format!("Pack SoH is the weakest cell's SoH.{nominal}")));
        }

        // Per-cell charts (one bar per cell group, weakest highlighted).
        if let Some(ref v) = b.cells.soh_pct {
            cell_bars(ui, "Cell SoH", v, "%", 2, b.cell_layout.is_verified_108());
        }
        if let Some(ref v) = b.cells.capacity_ah {
            cell_bars(ui, "Cell capacity", v, "Ah", 2, b.cell_layout.is_verified_108());
        }
        if let Some(ref v) = b.cells.voltages_mv {
            cell_bars(ui, "Cell voltage", v, "mV", 1, b.cell_layout.is_verified_108());
        }

        // Module temperatures: 27 DIDs x 2 sensors, numbered like the
        // cell-voltage modules (confirmed per group of 3 by the
        // monitoring nodes 0xDBB1..=0xDBB9).
        if let Some(mt) = b.module_temps.as_ref().filter(|_| !temps_in_voltage_table(b)) {
            if let (Some(t_min), Some(t_max), Some(t_mean)) = (mt.min(), mt.max(), mt.mean()) {
                ui.add_space(20.0);
                theme::section_header(ui, "MODULE TEMPERATURES");

                // Painter-based table
                let table_w = ui.available_width();
                let row_h = 24.0;
                let header_h = 28.0;
                let col_pad = 8.0;
                let pair_w = 56.0;
                let temp_w = (table_w - pair_w) / 2.0;
                let total_h = header_h + row_h * mt.pairs.len() as f32;

                let (table_rect, _) = ui.allocate_exact_size(
                    egui::Vec2::new(table_w, total_h),
                    egui::Sense::hover(),
                );
                let tp = ui.painter();
                tp.rect_filled(table_rect, 0.0, theme::SURFACE);
                tp.rect_stroke(table_rect, 0.0, egui::Stroke::new(1.0_f32, theme::LINE_SOFT), egui::StrokeKind::Inside);

                // Header
                // Module numbering is verified only on the 108-group pack.
                let by_module = b.cell_layout.is_verified_108();
                let headers = [if by_module { "Module" } else { "Pair" }, "Sensor A", "Sensor B"];
                let col_ws = [pair_w, temp_w, temp_w];
                let mut cx = table_rect.min.x;
                for (i, h) in headers.iter().enumerate() {
                    let align = if i == 0 { egui::Align2::LEFT_CENTER } else { egui::Align2::RIGHT_CENTER };
                    let tx = if i == 0 { cx + col_pad } else { cx + col_ws[i] - col_pad };
                    tp.text(egui::Pos2::new(tx, table_rect.min.y + header_h / 2.0), align, *h,
                        egui::FontId::proportional(10.0), theme::TEXT_3);
                    cx += col_ws[i];
                }
                let header_bottom = table_rect.min.y + header_h;
                tp.line_segment(
                    [egui::Pos2::new(table_rect.min.x, header_bottom),
                     egui::Pos2::new(table_rect.max.x, header_bottom)],
                    egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                );

                // Rows
                for (m, pair) in mt.pairs.iter().enumerate() {
                    let row_top = header_bottom + m as f32 * row_h;
                    let row_cy = row_top + row_h / 2.0;
                    if m > 0 {
                        tp.line_segment(
                            [egui::Pos2::new(table_rect.min.x, row_top),
                             egui::Pos2::new(table_rect.max.x, row_top)],
                            egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                        );
                    }
                    let mut cx = table_rect.min.x;
                    tp.text(
                        egui::Pos2::new(cx + col_pad, row_cy),
                        egui::Align2::LEFT_CENTER,
                        format!("{:02}", m + 1),
                        egui::FontId::monospace(11.0), theme::TEXT_2,
                    );
                    cx += pair_w;
                    for t in pair {
                        // A missing reading is shown as a dash, never as 0.
                        let (text, color) = match t {
                            Some(t) => (format!("{:.1}", t), temp_color(*t, t_min, t_max)),
                            None => ("—".to_string(), theme::TEXT_3),
                        };
                        tp.text(
                            egui::Pos2::new(cx + temp_w - col_pad, row_cy),
                            egui::Align2::RIGHT_CENTER,
                            &text,
                            egui::FontId::monospace(11.0), color,
                        );
                        cx += temp_w;
                    }
                }

                ui.add_space(4.0);
                ui.label(theme::mono_dim(&format!(
                    "{} sensors · mean {:.1} °C · range {:.1} — {:.1} °C  (Δ {:.1})",
                    mt.count(), t_mean, t_min, t_max, t_max - t_min,
                )));
                ui.label(theme::mono_dim(if by_module {
                    "Modules numbered as the cell voltages; confirmed per group of 3 \
                     (monitoring nodes), order within a group assumed."
                } else {
                    "Sensor pairs in DID order; mapping to modules not verified for this pack."
                }));
            }
        }

    });
}

/// Estimate SoC from open-circuit cell voltage using a piecewise-linear
/// NMC lookup table. Only accurate when the pack is at rest (no load).
fn estimate_soc_from_ocv(cell_mv: u16) -> f32 {
    let v = cell_mv as f32 / 1000.0;
    // OCV-to-SoC table for typical Li-NMC (Polestar 2 / LG cells)
    let table: &[(f32, f32)] = &[
        (4.20, 100.0),
        (4.15, 97.0),
        (4.10, 93.0),
        (4.05, 88.0),
        (4.00, 83.0),
        (3.95, 78.0),
        (3.90, 72.0),
        (3.85, 65.0),
        (3.80, 58.0),
        (3.75, 50.0),
        (3.70, 42.0),
        (3.65, 34.0),
        (3.60, 26.0),
        (3.55, 19.0),
        (3.50, 14.0),
        (3.45, 10.0),
        (3.40, 7.0),
        (3.35, 4.0),
        (3.30, 2.0),
        (3.20, 1.0),
        (3.00, 0.0),
    ];
    if v >= table[0].0 {
        return 100.0;
    }
    if v <= table[table.len() - 1].0 {
        return 0.0;
    }
    for w in table.windows(2) {
        let (v_hi, soc_hi) = w[0];
        let (v_lo, soc_lo) = w[1];
        if v >= v_lo {
            let frac = (v - v_lo) / (v_hi - v_lo);
            return soc_lo + frac * (soc_hi - soc_lo);
        }
    }
    0.0
}

fn temp_color(t: f32, min: f32, max: f32) -> egui::Color32 {
    if max - min < 0.5 {
        return theme::TEXT;
    }
    if t <= min + (max - min) * 0.2 {
        theme::RED.linear_multiply(0.8)
    } else if t >= max - (max - min) * 0.2 {
        theme::ORANGE
    } else {
        theme::TEXT
    }
}

fn cell_color(v: u16, min: u16, max: u16) -> egui::Color32 {
    if max == min {
        return theme::TEXT;
    }
    if v <= min + 1 {
        theme::RED
    } else if v >= max - 1 {
        theme::GREEN
    } else {
        theme::TEXT
    }
}

/// Plain-text battery report for copying or saving, with VIN and odometer
/// from `vehicle` when given.
pub fn format_report(b: &BatteryData, vehicle: Option<&crate::worker::VehicleData>) -> String {
    let mut out = String::new();
    out.push_str("=== Polestar Diagnostics — Battery Report ===\n\n");

    if let Some(v) = vehicle {
        if let Some(ref vin) = v.vin {
            out.push_str(&format!("VIN: {}\n", vin));
        }
        if let Some(km) = v.odometer_km {
            out.push_str(&format!("Odometer: {} km\n", km));
        }
        out.push('\n');
    }

    out.push_str("--- Pack Summary ---\n");
    if let Some(soh) = b.soh {
        out.push_str(&format!("SoH: {:.2} %\n", soh));
    }
    if let Some(soc) = b.soc {
        out.push_str(&format!("SoC: {:.1} %\n", soc));
    }
    let voltage = b
        .pack_voltage
        .or_else(|| b.pack.as_ref().map(|p| p.estimated_pack_voltage()));
    if let Some(v) = voltage {
        out.push_str(&format!("Pack voltage: {:.1} V\n", v));
    }
    if let Some(a) = b.pack_current {
        out.push_str(&format!("Pack current: {:.1} A\n", a));
    }
    if let Some(t) = b.pack_temp_c {
        out.push_str(&format!("Pack temperature: {:.1} °C\n", t));
    }
    if let (Some(cin), Some(cout)) = (b.coolant_in_c, b.coolant_out_c) {
        out.push_str(&format!("Coolant in/out: {} / {} °C\n", cin, cout));
    }
    out.push('\n');

    out.push_str("--- Cell Voltages ---\n");
    if let Some(ref pack) = b.pack {
        out.push_str(&format!(
            "Modules: {} of {}\n",
            pack.read_count(),
            pack.modules.len()
        ));
        out.push_str(&format!(
            "Avg: {} mV  Min: {} mV  Max: {} mV  Delta: {} mV\n",
            pack.pack_avg_mv(),
            pack.pack_min_mv(),
            pack.pack_max_mv(),
            pack.pack_delta_mv()
        ));
        for (i, m) in pack.modules.iter().enumerate() {
            match m {
                Some(m) => out.push_str(&format!(
                    "  M{:02}: {:>5} {:>5} {:>5} {:>5} mV\n",
                    i + 1,
                    m.cells_mv[0],
                    m.cells_mv[1],
                    m.cells_mv[2],
                    m.cells_mv[3]
                )),
                None => out.push_str(&format!("  M{:02}: not read\n", i + 1)),
            }
        }
    } else {
        if let Some(avg) = b.cell_avg_mv {
            out.push_str(&format!("Avg: {} mV\n", avg));
        }
        if let Some(mx) = b.cell_max_mv {
            out.push_str(&format!("Max: {} mV\n", mx));
        }
    }
    out.push('\n');

    out.push_str("--- 12V System ---\n");
    if let Some(pct) = b.aux_charge {
        out.push_str(&format!("Aux battery: {:.1} %\n", pct));
    }
    if let Some(ma) = b.quiescent_ma {
        out.push_str(&format!("Quiescent current: {:.1} mA\n", ma));
    }
    out.push('\n');

    if let Some(ref h) = b.temp_hist {
        out.push_str("--- Temperature Histogram ---\n");
        out.push_str(&format!("Total hours: {}\n", h.total));
        for (i, &count) in h.bins.iter().enumerate() {
            if count > 0 {
                out.push_str(&format!("  {} °C: {} h\n", TEMP_BAND_CENTRES_C[i], count));
            }
        }
        out.push('\n');
    }

    out
}

/// One bar per cell group. The scale starts a little below the lowest value
/// so small differences show; the lowest cell is highlighted. Hover shows
/// the cell (and, on the verified 108-group pack, its module) and value.
fn cell_bars(
    ui: &mut egui::Ui,
    title: &str,
    values: &[f32],
    unit: &str,
    decimals: usize,
    by_module: bool,
) {
    let Some(stats) = CellStats::of(values) else {
        return;
    };
    ui.add_space(10.0);
    ui.label(theme::mono_dim(&format!(
        "{title}: {:.*} – {:.*} {unit} (lowest: cell {})",
        decimals, stats.min, decimals, stats.max, stats.min_cell
    )));
    let width = ui.available_width();
    let h = 60.0;
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::new(width, h), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, theme::SURFACE);
    let span = (stats.max - stats.min).max(f32::EPSILON);
    let base = stats.min - span * 0.25;
    let slot = width / values.len() as f32;
    let mut hovered = None;
    for (i, &v) in values.iter().enumerate() {
        let bh = ((v - base) / (stats.max - base)) * (h - 4.0);
        let x0 = rect.min.x + i as f32 * slot;
        let bar = egui::Rect::from_min_max(
            egui::Pos2::new(x0 + slot * 0.1, rect.max.y - bh),
            egui::Pos2::new(x0 + slot * 0.9, rect.max.y),
        );
        let color = if i + 1 == stats.min_cell {
            theme::RED
        } else {
            theme::ORANGE.linear_multiply(0.75)
        };
        p.rect_filled(bar, 0.0, color);
        if let Some(pos) = resp.hover_pos() {
            if pos.x >= x0 && pos.x < x0 + slot {
                hovered = Some((i, v));
            }
        }
    }
    if let Some((i, v)) = hovered {
        let module = if by_module {
            format!(" (module {})", i / 4 + 1)
        } else {
            String::new()
        };
        p.text(
            egui::Pos2::new(rect.min.x + 4.0, rect.min.y + 2.0),
            egui::Align2::LEFT_TOP,
            format!("cell {}{module}: {:.*} {unit}", i + 1, decimals, v),
            egui::FontId::monospace(11.0),
            theme::TEXT,
        );
    }
}

/// Whether module temperatures go into the cell-voltage table: only on the
/// verified 108-group pack, where temperature pair *k* is known to belong
/// to module *k*, and only when both have one row per module.
fn temps_in_voltage_table(b: &BatteryData) -> bool {
    match (&b.pack, &b.module_temps) {
        (Some(pack), Some(t)) => {
            b.cell_layout.is_verified_108() && t.pairs.len() == pack.modules.len() && t.count() > 0
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_pack_merges_temperatures_into_the_voltage_table() {
        let b = crate::worker::demo_state()
            .battery
            .expect("demo has battery data");
        assert!(temps_in_voltage_table(&b));
        let mut unverified = b;
        unverified.cell_layout = CellLayout::Cells(96);
        assert!(
            !temps_in_voltage_table(&unverified),
            "unverified layouts keep the separate table"
        );
    }

    #[test]
    fn format_report_lists_pack_summary_from_demo_data() {
        let state = crate::worker::demo_state();
        let b = state.battery.as_ref().expect("demo has battery data");
        let report = format_report(b, None);
        assert!(report.starts_with("=== Polestar Diagnostics — Battery Report ==="));
        assert!(report.contains("SoH: 91.14 %"));
        assert!(report.contains("SoC: 37.0 %"));
        assert!(report.contains("Pack voltage: 392.5 V"));
        assert!(!report.contains("VIN:"), "no vehicle, no VIN line");
    }

    #[test]
    fn format_report_includes_vin_and_odometer_when_vehicle_given() {
        let state = crate::worker::demo_state();
        let b = state.battery.as_ref().unwrap();
        let v = state.vehicle.as_ref().unwrap();
        let report = format_report(b, Some(v));
        assert!(report.contains("VIN: LPSVSEDEXXXXXXXXX"));
        assert!(report.contains("Odometer: 54244 km"));
    }
}
