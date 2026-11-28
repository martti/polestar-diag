use eframe::egui;

use crate::theme;
use crate::worker::{DtcData, VehicleData};
use cma::decode::format_uptime_age;
use uds_dtc::DtcStatus;

fn format_age_relative(event_secs: f32, current_secs: Option<f32>) -> String {
    match current_secs {
        Some(now) if now > event_secs => format_uptime_age(now - event_secs),
        _ => format_uptime_age(event_secs),
    }
}

fn keypos_label(pos: u8) -> &'static str {
    match pos {
        0x00 => "Off",
        0x01 => "Accessory",
        0x02 => "Active",
        0x0B => "Convenience",
        0x0D => "Cranking",
        _ => "Unknown",
    }
}

/// Draw the DTC tab for `data`, or a prompt to scan when `None`. `vehicle`
/// supplies current odometer, key position and uptime to compare against
/// each DTC's snapshot.
pub fn show(ui: &mut egui::Ui, data: Option<&DtcData>, vehicle: Option<&VehicleData>) {
    let Some(d) = data else {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(theme::label("Press Scan to read DTCs from all ECUs"));
        });
        return;
    };

    egui::ScrollArea::both().show(ui, |ui| {
        let present = d.probe_results.iter().filter(|r| r.present).count();
        let absent = d.probe_results.len() - present;

        theme::card(ui, |ui| {
            ui.label(theme::heading("Probe Summary"));
            ui.add_space(8.0);
            theme::stat_row(ui, "ECUs Probed", &format!("{}", d.probe_results.len()));
            theme::stat_row(ui, "Present", &format!("{}", present));
            theme::stat_row(ui, "Absent", &format!("{}", absent));
            theme::stat_row(ui, "DTCs Found", &format!("{}", d.dtcs.len()));
        });
        ui.add_space(8.0);

        if d.dtcs.is_empty() {
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new("No DTCs")
                            .font(egui::FontId::proportional(20.0))
                            .color(theme::GREEN),
                    );
                });
            });
        } else {
            for detail in &d.dtcs {
                let dtc = &detail.resolved;
                let ds = DtcStatus(dtc.status);
                let status_color = if ds.test_failed() {
                    theme::RED
                } else if ds.is_confirmed() {
                    theme::ORANGE
                } else {
                    theme::TEXT_DIM
                };

                theme::card(ui, |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);

                    ui.horizontal(|ui| {
                        let code_text = format!("{}-{}", dtc.ecu_short.unwrap_or("?"), dtc.code,);
                        let resp = ui.label(
                            egui::RichText::new(&code_text)
                                .font(egui::FontId::monospace(16.0))
                                .color(status_color),
                        );
                        if let Some(name) = dtc.ecu_short {
                            if let Some(ecu) = cma::ecu::lookup_by_name(name) {
                                resp.on_hover_text(format!(
                                    "{} — {}\n0x{:04X}",
                                    ecu.short_name, ecu.long_name, ecu.address,
                                ));
                            }
                        }

                        let status_text = if ds.is_currently_active() {
                            "ACTIVE"
                        } else if ds.is_confirmed() {
                            "CONFIRMED"
                        } else if ds.is_pending() {
                            "PENDING"
                        } else {
                            "STORED"
                        };
                        ui.label(
                            egui::RichText::new(format!("  0x{:02X} {}", dtc.status, status_text))
                                .font(egui::FontId::monospace(12.0))
                                .color(status_color),
                        );
                    });

                    ui.label(
                        egui::RichText::new(&dtc.title)
                            .font(egui::FontId::proportional(12.0))
                            .color(theme::TEXT_DIM),
                    );
                    if let Some(ref desc) = dtc.description {
                        if !desc.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(desc)
                                        .font(egui::FontId::proportional(12.0))
                                        .color(theme::TEXT_3),
                                )
                                .wrap_mode(egui::TextWrapMode::Wrap),
                            );
                        }
                    }

                    let has_detail = detail.snapshot.is_some() || detail.extended.is_some();
                    if has_detail {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);

                        egui::Grid::new(format!("dtc_detail_{}", dtc.code))
                            .num_columns(3)
                            .spacing([16.0, 2.0])
                            .show(ui, |ui| {
                                // Column headers
                                ui.label(theme::label(""));
                                ui.label(theme::label("At Fault"));
                                ui.label(theme::label("Current"));
                                ui.end_row();

                                if let Some(ref snap) = detail.snapshot {
                                    // Odometer
                                    if let Some(km) = snap.odometer_km {
                                        ui.label(theme::label("Odometer"));
                                        ui.label(theme::value(&format!("{} km", km)));
                                        let current =
                                            vehicle.and_then(|v| v.odometer_km).map(|c| {
                                                let delta = c.saturating_sub(km);
                                                format!("{} km (+{})", c, delta)
                                            });
                                        ui.label(theme::value(current.as_deref().unwrap_or("—")));
                                        ui.end_row();
                                    }

                                    // 12V voltage
                                    if let Some(v) = snap.supply_voltage {
                                        ui.label(theme::label("12V Battery"));
                                        ui.label(theme::value(&format!("{:.2} V", v)));
                                        // No live 12V reading from same source, show dash
                                        ui.label(theme::value("—"));
                                        ui.end_row();
                                    }

                                    // Key position
                                    if let Some(pos) = snap.key_pos {
                                        ui.label(theme::label("Key Position"));
                                        ui.label(theme::value(keypos_label(pos)));
                                        let current = vehicle
                                            .and_then(|v| v.key_pos)
                                            .map(|p| keypos_label(p).to_string());
                                        ui.label(theme::value(current.as_deref().unwrap_or("—")));
                                        ui.end_row();
                                    }

                                    // Uptime
                                    if let Some(secs) = snap.uptime_secs {
                                        ui.label(theme::label("CEM Uptime"));
                                        let days = (secs / 86400.0) as u32;
                                        let hours = ((secs % 86400.0) / 3600.0) as u32;
                                        ui.label(theme::value(&format!("{}d {}h", days, hours)));
                                        let current =
                                            vehicle.and_then(|v| v.uptime_secs).map(|c| {
                                                let d = (c / 86400.0) as u32;
                                                let h = ((c % 86400.0) / 3600.0) as u32;
                                                format!("{}d {}h", d, h)
                                            });
                                        ui.label(theme::value(current.as_deref().unwrap_or("—")));
                                        ui.end_row();
                                    }
                                }

                                // Extended data (no "current" column for these)
                                if let Some(ref ext) = detail.extended {
                                    if let Some(count) = ext.occurrence_count {
                                        ui.label(theme::label("Occurrences"));
                                        let text = if count == 255 {
                                            "255+".to_string()
                                        } else {
                                            format!("{}", count)
                                        };
                                        ui.label(theme::value(&text));
                                        ui.label(theme::value(""));
                                        ui.end_row();
                                    }
                                    if let Some(count) = ext.aging_count {
                                        ui.label(theme::label("Aging counter"));
                                        ui.label(theme::value(&format!("{}", count)));
                                        ui.label(theme::value(""));
                                        ui.end_row();
                                    }
                                    if let Some(count) = ext.failed_since_clear {
                                        ui.label(theme::label("Failed since clear"));
                                        ui.label(theme::value(&format!("{}", count)));
                                        ui.label(theme::value(""));
                                        ui.end_row();
                                    }
                                    if let Some(secs) = ext.first_occurrence_secs {
                                        ui.label(theme::label("First occurrence"));
                                        ui.label(theme::value(&format_age_relative(
                                            secs,
                                            d.cem_uptime_secs,
                                        )));
                                        ui.label(theme::value(""));
                                        ui.end_row();
                                    }
                                    if let Some(secs) = ext.last_occurrence_secs {
                                        ui.label(theme::label("Last occurrence"));
                                        ui.label(theme::value(&format_age_relative(
                                            secs,
                                            d.cem_uptime_secs,
                                        )));
                                        ui.label(theme::value(""));
                                        ui.end_row();
                                    }
                                }
                            });
                    }

                    if let Some(ref raw) = detail.snapshot_raw {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.label(theme::label(&format!(
                            "Battery freeze-frame ({} bytes)",
                            raw.len()
                        )));
                        ui.add_space(4.0);
                        egui::ScrollArea::horizontal()
                            .id_salt(format!("snap_hex_{}", dtc.code))
                            .max_height(200.0)
                            .show(ui, |ui| {
                                let mut hex_lines = String::new();
                                for chunk in raw.chunks(16) {
                                    let hex: String = chunk
                                        .iter()
                                        .map(|b| format!("{:02X}", b))
                                        .collect::<Vec<_>>()
                                        .join(" ");
                                    let ascii: String = chunk
                                        .iter()
                                        .map(|&b| {
                                            if (0x20..0x7F).contains(&b) {
                                                b as char
                                            } else {
                                                '.'
                                            }
                                        })
                                        .collect();
                                    hex_lines.push_str(&format!("{:<48}  {}\n", hex, ascii));
                                }
                                ui.label(
                                    egui::RichText::new(hex_lines.trim_end())
                                        .font(egui::FontId::monospace(11.0))
                                        .color(theme::TEXT_DIM),
                                );
                            });
                    }
                });
                ui.add_space(4.0);
            }
        }
    });
}

/// Number of DTCs to show on the tab badge; 0 when no scan has run.
pub fn badge_count(data: Option<&DtcData>) -> usize {
    data.map_or(0, |d| d.dtcs.len())
}

/// Plain-text DTC report for copying or saving, with VIN and odometer from
/// `vehicle` when given.
pub fn format_report(d: &DtcData, vehicle: Option<&VehicleData>) -> String {
    let mut out = String::new();
    out.push_str("=== Polestar Diagnostics — DTC Report ===\n\n");

    if let Some(v) = vehicle {
        if let Some(ref vin) = v.vin {
            out.push_str(&format!("VIN: {}\n", vin));
        }
        if let Some(km) = v.odometer_km {
            out.push_str(&format!("Odometer: {} km\n", km));
        }
        out.push('\n');
    }

    let present = d.probe_results.iter().filter(|r| r.present).count();
    out.push_str(&format!(
        "Probed {} ECUs, {} present, {} DTCs found\n\n",
        d.probe_results.len(),
        present,
        d.dtcs.len(),
    ));

    for detail in &d.dtcs {
        let dtc = &detail.resolved;
        let ds = DtcStatus(dtc.status);
        let status_text = if ds.is_currently_active() {
            "ACTIVE"
        } else if ds.is_confirmed() {
            "CONFIRMED"
        } else if ds.is_pending() {
            "PENDING"
        } else {
            "STORED"
        };
        out.push_str(&format!(
            "{}-{}  status=0x{:02X} {}  {}\n",
            dtc.ecu_short.unwrap_or("?"),
            dtc.code,
            dtc.status,
            status_text,
            dtc.title,
        ));
        if let Some(ref desc) = dtc.description {
            if !desc.is_empty() {
                out.push_str(&format!("  {}\n", desc));
            }
        }
        if let Some(ref snap) = detail.snapshot {
            if let Some(km) = snap.odometer_km {
                out.push_str(&format!("  Odometer at fault: {} km\n", km));
            }
        }
        if let Some(ref ext) = detail.extended {
            if let Some(count) = ext.occurrence_count {
                out.push_str(&format!("  Occurrences: {}\n", count));
            }
            if let Some(secs) = ext.last_occurrence_secs {
                if let Some(now) = d.cem_uptime_secs {
                    if now > secs {
                        out.push_str(&format!(
                            "  Last occurrence: {}\n",
                            format_uptime_age(now - secs),
                        ));
                    }
                }
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> DtcData {
        DtcData {
            probe_results: Vec::new(),
            dtcs: Vec::new(),
            cem_uptime_secs: None,
        }
    }

    #[test]
    fn badge_count_is_zero_without_a_scan_or_faults() {
        assert_eq!(badge_count(None), 0);
        assert_eq!(badge_count(Some(&empty())), 0);
    }

    #[test]
    fn badge_count_counts_every_dtc() {
        let state = crate::worker::demo_state();
        let d = state.dtcs.as_ref().unwrap();
        assert_eq!(badge_count(Some(d)), d.dtcs.len());
        assert!(!d.dtcs.is_empty());
    }

    #[test]
    fn format_report_summarises_and_lists_each_dtc() {
        let state = crate::worker::demo_state();
        let d = state.dtcs.as_ref().unwrap();
        let report = format_report(d, None);
        assert!(report.starts_with("=== Polestar Diagnostics — DTC Report ==="));
        assert!(report.contains(&format!("{} DTCs found", d.dtcs.len())));
        assert!(report.contains("CEM-B171D57"));
        assert!(!report.contains("VIN:"));
    }

    #[test]
    fn format_report_includes_vehicle_header_when_given() {
        let state = crate::worker::demo_state();
        let report = format_report(&empty(), state.vehicle.as_ref());
        assert!(report.contains("VIN: LPSVSEDEXXXXXXXXX"));
        assert!(report.contains("Odometer: 54244 km"));
        assert!(report.contains("Probed 0 ECUs, 0 present, 0 DTCs found"));
    }
}
