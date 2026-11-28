use eframe::egui;

use crate::theme;
use crate::worker::{Command, VehicleData};

/// Whether the vehicle tab shows the per-ECU SOFTWARE section (part
/// numbers and versions, with the guarded "Read software versions" button).
/// Hidden for now; the CLI `software` command still reads them.
const SHOW_SOFTWARE: bool = false;

/// Draw the vehicle tab for `data`, or a prompt to read it when `None`.
/// `tx` sends the guarded software-version read from the SOFTWARE section
/// (when [`SHOW_SOFTWARE`] is on).
pub fn show(ui: &mut egui::Ui, data: Option<&VehicleData>, tx: &std::sync::mpsc::Sender<Command>) {
    let Some(v) = data else {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(theme::label("Press Read to load vehicle info"));
        });
        return;
    };

    let avail = ui.available_width();

    egui::ScrollArea::vertical().show(ui, |ui| {
        // ── First row: identity and odometer side by side ──
        let left_w = avail * 0.58;
        let right_w = avail - left_w - 24.0;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::new(24.0, 0.0);

            // Left column: Identity
            ui.vertical(|ui| {
                ui.set_width(left_w);
                theme::section_header(ui, "IDENTITY");

                // VIN and build-record numbers masked unless shown.
                let id_toggle = ui.scope_id().with("show_vin");
                let mut show_ids = ui.data_mut(|d| *d.get_temp_mut_or(id_toggle, false));
                let shown = |value: &str, identifying: bool| {
                    if !identifying || show_ids {
                        value.to_string()
                    } else if value.len() == 17 {
                        cma::report::mask_vin(value)
                    } else {
                        "•".repeat(value.chars().count())
                    }
                };
                if let Some(ref vin) = v.vin {
                    theme::kv_row(ui, "VIN", &shown(vin, true));
                }
                for f in v.factory_fields.iter().filter(|f| f.label != "VIN") {
                    theme::kv_row(ui, &f.label, &shown(&f.value, f.identifying));
                }
                if v.vin.is_some() || !v.factory_fields.is_empty() {
                    ui.add_space(4.0);
                    ui.checkbox(&mut show_ids, "Show VIN and build-record numbers");
                    ui.data_mut(|d| d.insert_temp(id_toggle, show_ids));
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

            // Right column: Odometer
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
                    p.rect_stroke(tile_rect, 0.0, egui::Stroke::new(1.0_f32, theme::LINE_SOFT), egui::StrokeKind::Inside);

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

                // Odometer copies from every ECU (falls back to the four
                // tamper copies when the full check isn't available).
                if let Some(ref oc) = v.odometer_check {
                    ui.add_space(12.0);
                    let n = oc.readings.len();
                    let agree = oc.agreeing();
                    let color = if agree == n { theme::GREEN } else { theme::WARN };
                    ui.label(
                        egui::RichText::new(format!(
                            "{} of {} ECUs agree (within {} km)",
                            agree,
                            n,
                            cma::odometer::TOLERANCE_KM
                        ))
                        .font(egui::FontId::proportional(12.0))
                        .color(color),
                    );
                    if let Some((min, max)) = oc.range() {
                        theme::kv_row(ui, "Range", &format!("{} – {} km", min, max));
                    }
                    for r in oc.outliers() {
                        theme::kv_row(ui, &r.name, &format!("{} km (differs)", r.km));
                    }
                    egui::CollapsingHeader::new("All ECU readings")
                        .id_salt("odometer_all")
                        .default_open(false)
                        .show(ui, |ui| {
                            for r in &oc.readings {
                                theme::kv_row(ui, &r.name, &format!("{} km", r.km));
                            }
                        });
                } else if !v.tamper.is_empty() {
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

            });
        });

        // ── Full-width sections below the identity / odometer row ──
        // Trip computer (DIM): car values, TM and TA in three columns.
        if v.trip.is_some() || v.clock.is_some() {
            ui.add_space(24.0);
            theme::section_header(ui, "TRIP COMPUTER");
            ui.columns(3, |cols| {
                let or_dash = |s: Option<String>| s.unwrap_or_else(|| "—".to_string());
                cols[0].label(theme::section_label("NOW"));
                cols[0].add_space(6.0);
                if let Some(c) = v.clock {
                    theme::kv_row(&mut cols[0], "Car clock", &c.to_string());
                }
                if let Some(ref t) = v.trip {
                    theme::kv_row(&mut cols[0], "Range shown", &or_dash(t.range_km.map(|r| format!("{} km", r))));
                    theme::kv_row(
                        &mut cols[0],
                        "Displayed SoC",
                        &or_dash(t.displayed_soc_pct.map(|s| format!("{:.1} %", s))),
                    );
                    for (ui, (label, trip)) in
                        cols[1..].iter_mut().zip([("TM · LONG-TERM", &t.tm), ("TA · AUTOMATIC", &t.ta)])
                    {
                        ui.label(theme::section_label(label));
                        ui.add_space(6.0);
                        theme::kv_row(ui, "Distance", &or_dash(trip.distance_km.map(|d| format!("{:.1} km", d))));
                        theme::kv_row(
                            ui,
                            "Consumption",
                            &or_dash(trip.consumption_kwh_per_100km.map(|c| format!("{:.1} kWh/100 km", c))),
                        );
                        theme::kv_row(ui, "Average speed", &or_dash(trip.avg_speed_kmh.map(|s| format!("{} km/h", s))));
                        theme::kv_row(ui, "Driving time", &or_dash(trip.duration_hhmm()));
                    }
                }
            });
        }

        // Learned consumption per speed band (VCU1).
        if let Some(ref lc) = v.learned {
            ui.add_space(24.0);
            theme::section_header(ui, "LEARNED CONSUMPTION");
            learned_chart(ui, lc);
        }

        // Recorded usage of the drive units (lifetime histograms).
        if !v.drive_usage.is_empty() {
            ui.add_space(24.0);
            theme::section_header(ui, "DRIVE UNITS · RECORDED USAGE");
            // One column per drive unit; within it, the bands and the
            // torque × speed map stacked.
            let map_id = ui.scope_id().with("drive_map_peak");
            let mut show_peak = ui.data_mut(|d| *d.get_temp_mut_or(map_id, false));
            ui.add_space(8.0);
            ui.columns(v.drive_usage.len(), |cols| {
                for (ui, u) in cols.iter_mut().zip(&v.drive_usage) {
                    ui.label(theme::section_label(&u.name.to_uppercase()));
                    ui.add_space(4.0);
                    if let Some(op) = u.operating_s() {
                        theme::kv_row(ui, "Operating time", &format!("{} h", op / 3600));
                    }
                    if let Some(p) = u.powered_s {
                        theme::kv_row(ui, "Powered time", &format!("{} h", p / 3600));
                    }
                    if let Some(r) = u.regen_share() {
                        theme::kv_row(ui, "Regenerating", &format!("{r:.1} % of operating time"));
                    }
                    if u.consistent() {
                        let n = u.torque_bands.len();
                        band_bars(
                            ui,
                            "Torque, 50 Nm bands (regen ← 0 → drive)",
                            &u.torque_bands,
                            true,
                            |i| {
                                let (from, _) = cma::drive_usage::torque_band_range(i);
                                // Tick at every other band edge to keep it readable.
                                if i % 2 == 1 { format!("{from}") } else { String::new() }
                            },
                            |i| cma::drive_usage::torque_band_label(i, n),
                        );
                        band_bars(
                            ui,
                            "Inverter temperature, estimated (cold → hot, ranges unknown)",
                            &u.thermal_bands,
                            false,
                            |i| i.to_string(),
                            |i| format!("band {i}"),
                        );
                    } else if !u.thermal_bands.is_empty() {
                        ui.label(theme::mono_dim("Band layout doesn't match the one seen so far; bands not shown."));
                    }
                    if u.grids_ok() {
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(theme::mono_dim("Torque × motor speed:"));
                            ui.selectable_value(&mut show_peak, false, "Time spent");
                            ui.selectable_value(&mut show_peak, true, "Peak temperature");
                        });
                        operating_map(ui, u, show_peak);
                    }
                }
            });
            ui.data_mut(|d| d.insert_temp(map_id, show_peak));
            ui.add_space(4.0);
            ui.label(theme::mono_dim(
                "Lifetime histograms of operating time. Torque ranges were matched against logged drives; the inverter-temperature bands' ranges aren't known yet.",
            ));
            ui.label(theme::mono_dim(
                "Map: 40 Nm rows (drive up, regen down) × 1000 rpm columns (leftmost: reverse); band edges matched against logged drives. Peak temperature: most likely the hottest the unit got in each cell (°C).",
            ));
        }

        // GNSS (TCAM). The status is shown; the position stays in a
        // collapsed section so it doesn't end up in screenshots.
        if v.gnss.is_some() || v.position.is_some() {
            ui.add_space(24.0);
            theme::section_header(ui, "GNSS");
        }
        if let Some(ref g) = v.gnss {
            theme::kv_row(ui, "Fix", g.fix_text());
            if let Some(n) = g.satellites_used {
                theme::kv_row(ui, "Satellites used", &n.to_string());
            }
            if !g.satellites_in_view.is_empty() {
                let systems: Vec<String> =
                    g.satellites_in_view.iter().map(|s| format!("{} {}", s.system, s.count)).collect();
                theme::kv_row(ui, "In view", &format!("{} ({})", g.total_in_view(), systems.join(", ")));
            }
            if let (Some(h), Some(p)) = (g.hdop, g.pdop) {
                theme::kv_row(ui, "HDOP · PDOP", &format!("{:.1} · {:.1}", h, p));
            }
            if let Some(ref t) = g.utc {
                theme::kv_row(ui, "GNSS time (UTC)", t);
            }
        }
        let has_position = v.position.is_some()
            || v.gnss.as_ref().is_some_and(|g| g.lat.is_some());
        if has_position {
            ui.add_space(6.0);
            egui::CollapsingHeader::new("Location (hidden by default)")
                .id_salt("vehicle_location")
                .default_open(false)
                .show(ui, |ui| {
                    if let Some(ref p) = v.position {
                        theme::kv_row(ui, "Position (0xFD45)", &format!("{:.6}, {:.6}", p.lat, p.lon));
                        theme::kv_row(ui, "Altitude", &format!("{:.0} m", p.asl_m));
                        theme::kv_row(ui, "Fix time", &p.timestamp);
                    }
                    if let Some(ref g) = v.gnss {
                        if let (Some(lat), Some(lon)) = (g.lat, g.lon) {
                            theme::kv_row(ui, "Position (NMEA)", &format!("{:.6}, {:.6}", lat, lon));
                        }
                        if let Some(a) = g.altitude_m {
                            theme::kv_row(ui, "Altitude (NMEA)", &format!("{:.0} m", a));
                        }
                    }
                });
        }

        // Software: part numbers and version strings per ECU. Read on demand
        // with a separate, guarded read (not part of the vehicle read).
        // Hidden for now (SHOW_SOFTWARE).
        if SHOW_SOFTWARE {
            ui.add_space(24.0);
            let id = ui.scope_id().with("show_serials");
            let mut show_serials = ui.data_mut(|d| *d.get_temp_mut_or(id, false));
            let mut read = false;
            // Button on the right of the title row (right-to-left layout).
            theme::section_header_with(ui, "SOFTWARE", |ui| {
                // One request at a time; stops and disconnects if the CEM or
                // VGM goes quiet.
                read = theme::ghost_button(ui, "Read software versions")
                    .on_hover_text(
                        "One request at a time; stops and disconnects at the first sign of trouble. \
                         Car parked, not in drive-ready.",
                    )
                    .clicked();
                if !v.software.is_empty() {
                    ui.add_space(12.0);
                    ui.checkbox(&mut show_serials, "Show serial numbers");
                }
            });
            ui.data_mut(|d| d.insert_temp(id, show_serials));
            if read {
                let _ = tx.send(Command::ReadSoftware);
            }
            ui.add_space(6.0);
            if v.software.is_empty() {
                ui.label(theme::mono_dim(
                    "Not read yet. The read takes about a minute, one request at a time; car parked, not in drive-ready.",
                ));
            } else {
                // Manual rows instead of a Grid: columns span the full width and
                // every cell is top-aligned.
                let total = ui.available_width();
                let gap = 16.0;
                let widths = [total * 0.22, total * 0.30, total * 0.48 - 2.0 * gap];
                let cell = |ui: &mut egui::Ui, w: f32, text: egui::RichText| {
                    ui.allocate_ui_with_layout(
                        egui::Vec2::new(w, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(w);
                            ui.add(egui::Label::new(text).wrap());
                        },
                    );
                };
                let row = |ui: &mut egui::Ui, texts: [egui::RichText; 3]| {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (w, t) in widths.into_iter().zip(texts) {
                            cell(ui, w, t);
                        }
                    });
                };
                row(ui, [theme::section_label("ECU"), theme::section_label("PART NUMBERS"), theme::section_label("VERSION")]);
                for e in &v.software {
                    ui.add_space(4.0);
                    let r = ui.cursor();
                    ui.painter().line_segment(
                        [r.min, egui::Pos2::new(r.min.x + total, r.min.y)],
                        egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                    );
                    ui.add_space(4.0);
                    let name = match &e.description {
                        Some(d) => format!("{}\n{}", e.name, d),
                        None => e.name.clone(),
                    };
                    // One part number per line.
                    let mut parts = Vec::new();
                    if let Some(ref d) = e.diag_part {
                        parts.push(format!("diag    {}", d));
                    }
                    for (i, p) in e.sw_parts.iter().enumerate() {
                        parts.push(format!("{}  {}", if i == 0 { "sw    " } else { "      " }, p));
                    }
                    if show_serials {
                        if let Some(ref s) = e.serial {
                            parts.push(format!("serial  {}", s));
                        }
                    }
                    let versions: Vec<&str> = e.versions.iter().map(|v| v.text.as_str()).collect();
                    row(ui, [theme::mono(&name), theme::mono_dim(&parts.join("\n")), theme::mono(&versions.join("\n"))]);
                }
            }
        }

        // Infotainment unit: identity and update history.
        if let Some(ref ihu) = v.ihu {
            ui.add_space(24.0);
            theme::section_header(ui, "INFOTAINMENT UNIT");
            ui.add_space(8.0);
            ui.columns(2, |cols| {
                let ui = &mut cols[0];
                ui.label(theme::section_label("SOFTWARE"));
                ui.add_space(4.0);
                if let Some(ref b) = ihu.build {
                    stacked_row(ui, "Software build", b);
                }
                if let Some(r) = ihu.android_release() {
                    theme::kv_row(ui, "Android", &r);
                }
                if let Some(ref p) = ihu.patch_level {
                    theme::kv_row(ui, "Security patch level", p);
                }
                if let Some(ref t) = ihu.build_type {
                    theme::kv_row(ui, "Build type", t);
                }
                if let Some(ref h) = ihu.hardware_type {
                    theme::kv_row(ui, "Hardware type", h);
                }
                if let Some(ref v5) = ihu.version_da05 {
                    theme::kv_row(ui, "Version (0xDA05)", v5);
                }
                if let Some(f) = ihu.finished_starting {
                    theme::kv_row(ui, "Finished starting", if f { "yes" } else { "no" });
                }
                if let Some(w) = ihu.storage_wear_a.and_then(cma::ihu::wear_text) {
                    stacked_row(ui, "Storage wear A (probable)", &w);
                }
                let ui = &mut cols[1];
                ui.label(theme::section_label("UPDATE ORDERS"));
                ui.add_space(4.0);
                update_history(ui, ihu);
            });
        }

        // Telematics unit: connection, then identifiers and raw network
        // details behind a toggle (off by default, for screenshots).
        if let Some(ref t) = v.tcam {
            ui.add_space(24.0);
            theme::section_header(ui, "TELEMATICS (TCAM)");
            ui.add_space(8.0);
            tcam_section(ui, t);
        }

        // Factory option list (CEM 0xC010).
        if let Some(ref o) = v.build_options {
            ui.add_space(24.0);
            theme::section_header(ui, "FACTORY OPTIONS");
            ui.add_space(8.0);
            build_options_map(ui, o);
        }

        // Service intervals
        ui.add_space(24.0);
        theme::section_header(ui, "SERVICE INTERVALS");

        // Interval, since last service, used toward next: three columns.
        ui.columns(3, |cols| {
            cols[0].label(theme::section_label("INTERVAL"));
            cols[0].add_space(6.0);
            if let Some(km) = v.service_interval_km {
                theme::kv_row(&mut cols[0], "Distance", &format!("{} km", km));
            }
            if let Some(d) = v.service_interval_days {
                theme::kv_row(&mut cols[0], "Time", &format!("{} days", d));
            }
            if let Some(h) = v.service_interval_hours {
                theme::kv_row(&mut cols[0], "Motor hours", &format!("{} h", h));
            }
            let groups = [
                (
                    "SINCE LAST SERVICE",
                    v.service_since_km,
                    v.service_since_days,
                    v.service_since_hours.map(u32::from),
                ),
                (
                    "USED TOWARD NEXT",
                    v.service_used_km.map(u32::from),
                    v.service_used_days.map(u32::from),
                    v.service_used_hours.map(u32::from),
                ),
            ];
            for (ui, (label, km, days, hours)) in cols[1..].iter_mut().zip(groups) {
                if km.is_none() && days.is_none() && hours.is_none() {
                    continue;
                }
                ui.label(theme::section_label(label));
                ui.add_space(6.0);
                if let Some(km) = km {
                    theme::kv_row(ui, "Distance", &format!("{} km", km));
                }
                if let Some(d) = days {
                    theme::kv_row(ui, "Time", &format!("{} days", d));
                }
                if let Some(h) = hours {
                    theme::kv_row(ui, "Motor hours", &format!("{} h", h));
                }
            }
        });
    });
}

/// Bar chart of the 32 learned speed bands. Bands with samples are drawn in
/// the accent colour (brighter with more samples); bands without samples
/// hold defaults and are dimmed. Hovering a bar shows its values.
fn learned_chart(ui: &mut egui::Ui, lc: &cma::consumption::LearnedConsumption) {
    let max_val = lc
        .bands
        .iter()
        .map(|b| b.kwh_per_100km)
        .fold(1.0f32, f32::max);
    let max_samples = lc.bands.iter().map(|b| b.samples).max().unwrap_or(1).max(1) as f32;
    let width = ui.available_width();
    let (chart_h, label_h) = (150.0, 18.0);
    let (rect, resp) = ui.allocate_exact_size(
        egui::Vec2::new(width, chart_h + label_h),
        egui::Sense::hover(),
    );
    let p = ui.painter();
    p.rect_filled(rect, 0.0, theme::SURFACE);
    let plot =
        egui::Rect::from_min_max(rect.min, egui::Pos2::new(rect.max.x, rect.min.y + chart_h));
    let slot = plot.width() / lc.bands.len() as f32;
    let mut hovered = None;
    for (i, b) in lc.bands.iter().enumerate() {
        let h = (b.kwh_per_100km / max_val) * (plot.height() - 10.0);
        let x0 = plot.min.x + i as f32 * slot + slot * 0.15;
        let bar = egui::Rect::from_min_max(
            egui::Pos2::new(x0, plot.max.y - h),
            egui::Pos2::new(x0 + slot * 0.7, plot.max.y),
        );
        let color = if b.samples > 0 {
            let strength = 0.35 + 0.65 * (b.samples as f32 / max_samples).sqrt();
            theme::ORANGE.linear_multiply(strength)
        } else {
            theme::TEXT_3.linear_multiply(0.35)
        };
        p.rect_filled(bar, 0.0, color);
        if let Some(pos) = resp.hover_pos() {
            if pos.x >= plot.min.x + i as f32 * slot && pos.x < plot.min.x + (i + 1) as f32 * slot {
                hovered = Some(b);
                p.rect_stroke(
                    bar,
                    0.0,
                    egui::Stroke::new(1.0_f32, theme::TEXT),
                    egui::StrokeKind::Outside,
                );
            }
        }
        if b.from_kmh % 20 == 0 {
            p.text(
                egui::Pos2::new(plot.min.x + i as f32 * slot, plot.max.y + 3.0),
                egui::Align2::LEFT_TOP,
                format!("{}", b.from_kmh),
                egui::FontId::monospace(10.0),
                theme::TEXT_3,
            );
        }
    }
    if let Some(b) = hovered {
        let text = if b.samples > 0 {
            format!(
                "{}–{} km/h: {:.1} kWh/100 km ({} samples)",
                b.from_kmh, b.to_kmh, b.kwh_per_100km, b.samples
            )
        } else {
            format!(
                "{}–{} km/h: {:.1} kWh/100 km (no samples: default)",
                b.from_kmh, b.to_kmh, b.kwh_per_100km
            )
        };
        p.text(
            egui::Pos2::new(plot.min.x + 6.0, plot.min.y + 4.0),
            egui::Align2::LEFT_TOP,
            text,
            egui::FontId::monospace(11.0),
            theme::TEXT,
        );
    }
    ui.add_space(4.0);
    let avg = lc.weighted_average().map_or(String::new(), |a| {
        format!(" · weighted average {:.1} kWh/100 km", a)
    });
    ui.label(theme::mono_dim(&format!(
        "km/h as displayed (speedometer, ~4 % above true speed) · recent driving (moving average, not lifetime) · {} samples{} · dimmed bands have no samples",
        lc.total_samples(),
        avg
    )));
}

/// One row of small bars, one per band, with its share of operating time.
/// `tick` gives the text under each bar (may be empty), drawn at the bar's
/// left edge when `ticks_at_edges` (for band boundaries) or else centred;
/// `hover` gives the band's name in the hover line.
fn band_bars(
    ui: &mut egui::Ui,
    title: &str,
    bands: &[u32],
    ticks_at_edges: bool,
    tick: impl Fn(usize) -> String,
    hover: impl Fn(usize) -> String,
) {
    let shares = cma::drive_usage::DriveUnitUsage::shares(bands);
    ui.add_space(6.0);
    ui.label(theme::mono_dim(title));
    let width = ui.available_width();
    let h = 46.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::Vec2::new(width, h + 14.0), egui::Sense::hover());
    let p = ui.painter();
    let slot = width / shares.len().max(1) as f32;
    let max = shares.iter().cloned().fold(1.0f32, f32::max);
    for (i, &s) in shares.iter().enumerate() {
        let bh = if s > 0.0 { (s / max * h).max(1.5) } else { 0.0 };
        let x0 = rect.min.x + i as f32 * slot + slot * 0.15;
        let bar = egui::Rect::from_min_max(
            egui::Pos2::new(x0, rect.min.y + h - bh),
            egui::Pos2::new(x0 + slot * 0.7, rect.min.y + h),
        );
        p.rect_filled(bar, 0.0, theme::ORANGE);
        let tick_x = if ticks_at_edges {
            rect.min.x + i as f32 * slot
        } else {
            x0 + slot * 0.35
        };
        p.text(
            egui::Pos2::new(tick_x, rect.min.y + h + 2.0),
            egui::Align2::CENTER_TOP,
            tick(i),
            egui::FontId::monospace(9.0),
            theme::TEXT_3,
        );
        if let Some(pos) = resp.hover_pos() {
            if pos.x >= rect.min.x + i as f32 * slot && pos.x < rect.min.x + (i + 1) as f32 * slot {
                p.text(
                    egui::Pos2::new(rect.min.x + 4.0, rect.min.y + 2.0),
                    egui::Align2::LEFT_TOP,
                    format!("{}: {:.1} % ({} h)", hover(i), s, bands[i] / 3600),
                    egui::FontId::monospace(11.0),
                    theme::TEXT,
                );
            }
        }
    }
}

/// Torque × motor-speed map of one drive unit: time spent per cell, or the
/// peak temperature per cell. Drive torque at the top, regen at the bottom.
fn operating_map(ui: &mut egui::Ui, u: &cma::drive_usage::DriveUnitUsage, peak: bool) {
    use cma::drive_usage::{grid_col_label, grid_row_range, GRID_COLS, GRID_ROWS};
    let width = ui.available_width();
    // Cells fill the width; only their height is capped.
    let cell_w = width / GRID_COLS as f32;
    let cell_h = cell_w.min(26.0);
    let (rect, resp) = ui.allocate_exact_size(
        egui::Vec2::new(width, cell_h * GRID_ROWS as f32 + 16.0),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    let total: u64 = u.time_grid.iter().map(|&s| s as u64).sum();
    let max_time = u.time_grid.iter().copied().max().unwrap_or(1).max(1) as f32;
    let (tmin, tmax) = u
        .peak_grid
        .iter()
        .flatten()
        .fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    let mut hover = None;
    for r in 0..GRID_ROWS {
        // Row 13 (most drive torque) at the top.
        let y = rect.min.y + (GRID_ROWS - 1 - r) as f32 * cell_h;
        for c in 0..GRID_COLS {
            let i = r * GRID_COLS + c;
            let x = rect.min.x + c as f32 * cell_w;
            let cr = egui::Rect::from_min_size(
                egui::Pos2::new(x, y),
                egui::Vec2::new(cell_w - 1.0, cell_h - 1.0),
            );
            let level = if peak {
                u.peak_grid[i].map(|v| {
                    if tmax > tmin {
                        (v - tmin) / (tmax - tmin)
                    } else {
                        1.0
                    }
                })
            } else {
                // Square root so rarely used cells stay visible.
                (u.time_grid[i] > 0).then(|| (u.time_grid[i] as f32 / max_time).sqrt())
            };
            let fill = match level {
                Some(l) => {
                    theme::SURFACE_3.lerp_to_gamma(theme::ORANGE, 0.15 + 0.85 * l.clamp(0.0, 1.0))
                }
                None => theme::SURFACE,
            };
            p.rect_filled(cr, 0.0, fill);
            if resp.hover_pos().is_some_and(|h| cr.contains(h)) {
                p.rect_stroke(
                    cr,
                    0.0,
                    egui::Stroke::new(1.0_f32, theme::TEXT),
                    egui::StrokeKind::Inside,
                );
                hover = Some((r, c, i));
            }
        }
        if r == 7 {
            // Zero-torque line under row 7 (0–40 Nm).
            let zy = y + cell_h - 0.5;
            p.line_segment(
                [
                    egui::Pos2::new(rect.min.x, zy),
                    egui::Pos2::new(rect.max.x, zy),
                ],
                egui::Stroke::new(1.0_f32, theme::TEXT_3),
            );
        }
    }
    let text = match hover {
        Some((r, c, i)) => {
            let (t0, t1) = grid_row_range(r);
            let speed = grid_col_label(c);
            let share = if total > 0 {
                100.0 * u.time_grid[i] as f64 / total as f64
            } else {
                0.0
            };
            let peak_text = u.peak_grid[i].map_or("never".to_string(), |v| format!("{v:.0} °C"));
            format!(
                "{t0}…{t1} Nm · {speed} · {} h ({share:.2} %) · peak {peak_text}",
                u.time_grid[i] / 3600
            )
        }
        None => "hover a cell".to_string(),
    };
    p.text(
        egui::Pos2::new(rect.min.x, rect.max.y - 13.0),
        egui::Align2::LEFT_TOP,
        text,
        egui::FontId::monospace(10.0),
        theme::TEXT_2,
    );
}

/// A label with its value on the line below, for values too long to share
/// a row with the label.
fn stacked_row(ui: &mut egui::Ui, lbl: &str, val: &str) {
    // Same fonts and border as theme::kv_row.
    ui.add_space(6.0);
    ui.label(
        egui::RichText::new(lbl)
            .font(egui::FontId::proportional(13.0))
            .color(theme::TEXT_2),
    );
    ui.add(
        egui::Label::new(
            egui::RichText::new(val)
                .font(egui::FontId::proportional(15.0))
                .color(theme::TEXT),
        )
        .wrap(),
    );
    ui.add_space(6.0);
    let r = ui.cursor();
    ui.painter().line_segment(
        [
            r.min,
            egui::Pos2::new(r.min.x + ui.available_width(), r.min.y),
        ],
        egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
    );
}

/// The IHU's update orders, newest first, each with its steps.
fn update_history(ui: &mut egui::Ui, ihu: &cma::ihu::IhuInfo) {
    use cma::ihu::{format_span, format_utc, OrderOutcome};
    let orders = ihu.orders();
    if orders.is_empty() {
        ui.label(theme::mono_dim("No update orders in the log."));
        return;
    }
    if let Some(last) = ihu.updates.last() {
        if last.order.is_none() {
            ui.label(theme::mono_dim(&format!(
                "No update order now (since {}).",
                format_utc(last.unix)
            )));
        }
    }
    for o in orders.iter().rev() {
        let (outcome, color) = match o.outcome() {
            OrderOutcome::Installed => ("installed", theme::GREEN),
            OrderOutcome::InstallFailed => ("installation failed", theme::RED),
            OrderOutcome::EndedWithoutInstall => ("ended without installation", theme::WARN),
            OrderOutcome::InProgress => ("in progress", theme::TEXT_2),
        };
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(theme::mono(&format!("Order {}", o.number)));
            ui.label(egui::RichText::new(outcome).monospace().color(color));
        });
        let failures = o.failures();
        // Same day: give the end time only.
        let (first, last) = (format_utc(o.first_unix()), format_utc(o.last_unix()));
        let last = if first[..10] == last[..10] {
            last[11..].to_string()
        } else {
            last
        };
        ui.label(theme::mono_dim(&format!(
            "{} … {} · {} steps{}",
            first,
            last,
            o.entries.len(),
            if failures > 0 {
                format!(" · {failures} failed")
            } else {
                String::new()
            },
        )));
        egui::CollapsingHeader::new(theme::mono_dim("steps"))
            .id_salt(("ihu_order", o.number))
            .show(ui, |ui| {
                let mut prev: Option<u64> = None;
                for e in &o.entries {
                    let gap = prev.map_or(String::new(), |p| {
                        let d = e.unix.saturating_sub(p);
                        if d >= 60 {
                            format!("  (+{})", format_span(d))
                        } else {
                            String::new()
                        }
                    });
                    let line = format!("{}  {}{}", format_utc(e.unix), e.label(), gap);
                    let color = if e.is_failure() {
                        theme::RED
                    } else {
                        theme::TEXT_2
                    };
                    ui.label(
                        egui::RichText::new(line)
                            .monospace()
                            .size(11.0)
                            .color(color),
                    );
                    prev = Some(e.unix);
                }
            });
    }
    ui.add_space(4.0);
    ui.label(theme::mono_dim("The log keeps only its latest entries. It shows what the unit received, not whether an update is waiting."));
}

/// The TCAM's connection status, features, pings and failsafe log; the
/// identifiers and network details behind a toggle.
fn tcam_section(ui: &mut egui::Ui, t: &cma::tcam::TcamStatus) {
    use cma::ihu::format_utc;
    let timed = |s: &cma::tcam::TimedStatus| match &s.time {
        Some(time) => format!("{} · {time}", s.status),
        None => s.status.clone(),
    };
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        ui.label(theme::section_label("CONNECTION"));
        ui.add_space(4.0);
        if let Some(ref u) = t.backend.url {
            stacked_row(ui, "Backend", u);
        }
        if let Some(ref e) = t.backend.entry_point {
            theme::kv_row(ui, "Backend entry point", &timed(e));
        }
        if let Some(ref f) = t.backend.features_status {
            theme::kv_row(ui, "Feature list", &timed(f));
        }
        if let Some(ref u) = t.broker.url {
            stacked_row(ui, "Message broker", u);
        }
        if let Some(ref st) = t.broker.state {
            theme::kv_row(
                ui,
                "Broker",
                &format!(
                    "{st} · {}/{} topics subscribed",
                    t.broker.topics_subscribed, t.broker.topics_total
                ),
            );
        }
        if let Some(ref m) = t.modem_firmware {
            stacked_row(ui, "Modem firmware", m);
        }
        if !t.pings.is_empty() {
            ui.add_space(10.0);
            ui.label(theme::section_label("LATEST PINGS"));
            for p in &t.pings {
                let resp = p.result_text();
                let rsrp = p
                    .rsrp_dbm
                    .map_or(String::new(), |r| format!(" · RSRP {r} dBm"));
                let when = p
                    .unix
                    .map_or(String::new(), |u| format!(" · {}", format_utc(u)));
                ui.label(theme::mono_dim(&format!("{}: {resp}{rsrp}{when}", p.apn)));
            }
        }
        let ui = &mut cols[1];
        ui.label(theme::section_label("ENABLED FEATURES"));
        ui.add_space(4.0);
        if t.backend.features.is_empty() {
            ui.label(theme::mono_dim("none listed"));
        }
        for f in &t.backend.features {
            ui.label(theme::mono(f));
        }
        if !t.failsafe.is_empty() {
            ui.add_space(10.0);
            ui.label(theme::section_label("LOGGED FAILSAFE CONCERNS"));
            for f in &t.failsafe {
                let when = f
                    .unix
                    .map_or(String::new(), |u| format!("{}  ", format_utc(u)));
                ui.label(
                    egui::RichText::new(format!("{when}{}", f.concern))
                        .monospace()
                        .size(11.0)
                        .color(theme::WARN),
                );
            }
            ui.label(theme::mono_dim(
                "Logged events with their time; not necessarily active now.",
            ));
        }
    });
    ui.add_space(10.0);
    let id = ui.scope_id().with("show_tcam_ids");
    let mut show = ui.data_mut(|d| *d.get_temp_mut_or(id, false));
    ui.checkbox(&mut show, "Show identifiers and network details");
    ui.data_mut(|d| d.insert_temp(id, show));
    if !show {
        return;
    }
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        ui.label(theme::section_label("IDENTIFIERS"));
        for (label, value) in &t.identifiers {
            theme::kv_row(ui, label, value);
        }
        let ui = &mut cols[1];
        ui.label(theme::section_label("OTHER READINGS"));
        for (label, value) in &t.other {
            theme::kv_row(ui, label, value);
        }
    });
    for b in &t.details {
        egui::CollapsingHeader::new(theme::mono(&format!(
            "{} (0x{:04X}) · {} values",
            b.title,
            b.did,
            b.rows.len()
        )))
        .id_salt(("tcam_detail", b.did))
        .show(ui, |ui| {
            for (k, v) in &b.rows {
                ui.label(
                    egui::RichText::new(format!("{k} = {v}"))
                        .monospace()
                        .size(11.0)
                        .color(theme::TEXT_2),
                );
            }
        });
    }
}

/// The 256 option indexes as a 32 × 8 map: fitted, supported but not
/// fitted, not offered.
fn build_options_map(ui: &mut egui::Ui, o: &cma::build_options::BuildOptions) {
    use cma::build_options::{option_name, OptionState};
    let c = o.counts();
    ui.columns(3, |cols| {
        theme::kv_row(&mut cols[0], "Fitted at the factory", &c.fitted.to_string());
        theme::kv_row(
            &mut cols[1],
            "Supported, not fitted",
            &c.supported.to_string(),
        );
        theme::kv_row(&mut cols[2], "Not offered", &c.absent.to_string());
    });
    ui.add_space(6.0);
    let per_row = 32usize;
    let width = ui.available_width();
    // Cells fill the width; only their height is capped.
    let cell_w = width / per_row as f32;
    let cell_h = cell_w.min(28.0);
    let rows = o.states.len().div_ceil(per_row);
    let (rect, resp) = ui.allocate_exact_size(
        egui::Vec2::new(width, cell_h * rows as f32 + 16.0),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    let mut hover = None;
    for (i, &s) in o.states.iter().enumerate() {
        let x = rect.min.x + (i % per_row) as f32 * cell_w;
        let y = rect.min.y + (i / per_row) as f32 * cell_h;
        let cr = egui::Rect::from_min_size(
            egui::Pos2::new(x, y),
            egui::Vec2::new(cell_w - 2.0, cell_h - 2.0),
        );
        let fill = match s {
            OptionState::Fitted => theme::ORANGE,
            OptionState::Supported => theme::SURFACE_3,
            OptionState::Absent => theme::SURFACE,
            OptionState::Unknown(_) => theme::WARN,
        };
        p.rect_filled(cr, 0.0, fill);
        if resp.hover_pos().is_some_and(|h| cr.contains(h)) {
            p.rect_stroke(
                cr,
                0.0,
                egui::Stroke::new(1.0_f32, theme::TEXT),
                egui::StrokeKind::Inside,
            );
            hover = Some((i, s));
        }
    }
    let text = match hover {
        Some((i, s)) => {
            let code = match s {
                OptionState::Unknown(b) => format!(" (code {b})"),
                _ => String::new(),
            };
            let name = option_name(i).map_or(String::new(), |n| format!(" · {n}"));
            format!("option 0x{i:02X}: {}{code}{name}", s.label())
        }
        None => "hover an option".to_string(),
    };
    p.text(
        egui::Pos2::new(rect.min.x, rect.max.y - 13.0),
        egui::Align2::LEFT_TOP,
        text,
        egui::FontId::monospace(10.0),
        theme::TEXT_2,
    );
    ui.add_space(4.0);
    ui.label(theme::mono_dim(
        "CEM 0xC010, one byte per option index. Orange: fitted · grey: the car is built for it but it isn't fitted · dark: not offered. Most indexes aren't named yet.",
    ));
}

/// Build the Markdown data report (the same one `polestar-diag report`
/// writes) from what the GUI has read: vehicle data always, battery and
/// fault codes if those tabs were read. The VIN is masked.
pub fn build_report(
    v: &VehicleData,
    battery: Option<&crate::worker::BatteryData>,
    dtcs: Option<&crate::worker::DtcData>,
) -> String {
    use cma::report::{mask_vin, BatterySection, FaultSection, VehicleReport};
    let created = v.clock.map_or_else(
        || {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            format!("unix time {secs}")
        },
        |c| c.to_string(),
    );
    let report = VehicleReport {
        created,
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        vin: v.vin.as_deref().map(mask_vin),
        clock: v.clock,
        odometer: v.odometer_check.clone(),
        trip: v.trip,
        battery: battery.map(|b| BatterySection {
            soh_pct: b.soh,
            soc_pct: b.soc,
            cells: b.cells.clone(),
            layout: Some(b.cell_layout.clone()),
            module_temps: b.module_temps.clone(),
        }),
        charging: battery.and_then(|b| b.charge),
        drive_units: v.drive_usage.clone(),
        learned: v.learned.clone(),
        software: v.software.clone(),
        ihu: v.ihu.clone(),
        build_options: v.build_options.clone(),
        tcam: v.tcam.clone(),
        faults: dtcs.map(|d| FaultSection {
            ecus_read: d
                .probe_results
                .iter()
                .filter(|r| r.present && r.ecu.supports_dtc)
                .count(),
            codes: d.dtcs.iter().map(|x| x.resolved.clone()).collect(),
        }),
    };
    report.to_markdown()
}

/// Save a report to the Downloads folder (or the home folder if there is
/// none) as `polestar-report-<unix time>.md`; returns the path. Its
/// button is hidden for now.
#[allow(dead_code)]
pub fn save_report(markdown: &str) -> std::io::Result<std::path::PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .ok_or_else(|| std::io::Error::other("no home folder"))?;
    let downloads = home.join("Downloads");
    let dir = if downloads.is_dir() { downloads } else { home };
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let path = dir.join(format!("polestar-report-{secs}.md"));
    std::fs::write(&path, markdown)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_drive_units_are_consistent() {
        let v = crate::worker::demo_state().vehicle.unwrap();
        assert!(
            v.drive_usage.iter().all(|u| u.consistent()),
            "demo bands must add up"
        );
    }

    #[test]
    fn demo_has_grids_options_and_update_orders() {
        let v = crate::worker::demo_state().vehicle.unwrap();
        assert!(v.drive_usage.iter().all(|u| u.grids_ok()));
        let o = v.build_options.as_ref().unwrap();
        assert_eq!(o.counts().absent, 74);
        let orders = v.ihu.as_ref().unwrap().orders();
        assert_eq!(orders.len(), 3);
        assert_eq!(orders[1].outcome(), cma::ihu::OrderOutcome::InstallFailed);
    }

    #[test]
    fn demo_report_has_the_vehicle_sections_and_a_masked_vin() {
        let state = crate::worker::demo_state();
        let v = state.vehicle.expect("demo has vehicle data");
        let md = build_report(&v, None, None);
        assert!(md.contains("# Vehicle data report"));
        assert!(md.contains("## Trip computer"));
        assert!(md.contains("## Drive units"));
        assert!(!md.contains("## Battery"), "battery not read");
        if let Some(ref vin) = v.vin {
            assert!(!md.contains(vin.as_str()), "VIN must be masked");
        }
    }
}
