//! A plain data report: everything the tool reads, in one Markdown
//! document. No scores or verdicts, just the values with their units and
//! where a value is unconfirmed, a note saying so.
//!
//! Callers fill in the sections they have (each is optional) and call
//! [`VehicleReport::to_markdown`](crate::report::VehicleReport::to_markdown).

use std::fmt::Write as _;

use crate::build_options::{BuildOptions, OptionState};
use crate::charging::ChargeStats;
use crate::consumption::LearnedConsumption;
use crate::decode::{CellLayout, CellSeries, CellStats, PackModuleTemps};
use crate::drive_usage::{torque_band_label, DriveUnitUsage};
use crate::ident::EcuSoftware;
use crate::ihu::{format_utc, wear_text, IhuInfo, OrderOutcome};
use crate::lookup::ResolvedDtc;
use crate::odometer::OdometerCheck;
use crate::tcam::TcamStatus;
use crate::trip::{DimClock, TripComputer};

/// Battery values for the report.
#[derive(Debug, Clone, Default)]
pub struct BatterySection {
    /// Pack state of health, %.
    pub soh_pct: Option<f32>,
    /// State of charge (BMS), %.
    pub soc_pct: Option<f32>,
    /// Per-cell series.
    pub cells: CellSeries,
    /// Layout the cell data describes.
    pub layout: Option<CellLayout>,
    /// Module temperatures.
    pub module_temps: Option<PackModuleTemps>,
}

/// Fault codes for the report.
#[derive(Debug, Clone, Default)]
pub struct FaultSection {
    /// ECUs whose fault memory was read.
    pub ecus_read: usize,
    /// Codes found.
    pub codes: Vec<ResolvedDtc>,
}

/// Everything the report can contain. Every section is optional.
#[derive(Debug, Clone, Default)]
pub struct VehicleReport {
    /// When the report was made (free text, e.g. the car clock).
    pub created: String,
    /// Tool version.
    pub tool_version: String,
    /// VIN as it should appear (already masked if wanted).
    pub vin: Option<String>,
    /// The car's clock.
    pub clock: Option<DimClock>,
    /// Odometer copies.
    pub odometer: Option<OdometerCheck>,
    /// Trip computer.
    pub trip: Option<TripComputer>,
    /// Battery.
    pub battery: Option<BatterySection>,
    /// Charging statistics.
    pub charging: Option<ChargeStats>,
    /// Drive-unit usage.
    pub drive_units: Vec<DriveUnitUsage>,
    /// Learned consumption.
    pub learned: Option<LearnedConsumption>,
    /// Software per ECU.
    pub software: Vec<EcuSoftware>,
    /// Infotainment unit identity and update orders.
    pub ihu: Option<IhuInfo>,
    /// Factory option list.
    pub build_options: Option<BuildOptions>,
    /// Telematics connection summary (identifiers are never written).
    pub tcam: Option<TcamStatus>,
    /// Fault codes.
    pub faults: Option<FaultSection>,
}

/// Mask a VIN, keeping the manufacturer prefix (first 3 characters) and
/// the last 2: `LPSVSEDEXXXXXXXXX` → `LPS************XX`.
pub fn mask_vin(vin: &str) -> String {
    let chars: Vec<char> = vin.chars().collect();
    if chars.len() <= 5 {
        return "*".repeat(chars.len());
    }
    chars
        .iter()
        .enumerate()
        .map(|(i, c)| {
            if i < 3 || i >= chars.len() - 2 {
                *c
            } else {
                '*'
            }
        })
        .collect()
}

fn opt<T: std::fmt::Display>(v: Option<T>, unit: &str) -> String {
    v.map_or("—".to_string(), |v| format!("{v}{unit}"))
}

impl VehicleReport {
    /// Render the report as Markdown.
    pub fn to_markdown(&self) -> String {
        let mut m = String::new();
        let _ = writeln!(m, "# Vehicle data report\n");
        let _ = writeln!(m, "| | |\n|---|---|");
        let _ = writeln!(m, "| Created | {} |", self.created);
        if let Some(ref vin) = self.vin {
            let _ = writeln!(m, "| VIN | {vin} |");
        }
        if let Some(c) = self.clock {
            let _ = writeln!(m, "| Car clock | {c} |");
        }
        let _ = writeln!(m, "| Tool | polestar-diag {} |\n", self.tool_version);

        if let Some(ref o) = self.odometer {
            let _ = writeln!(m, "## Odometer\n");
            let _ = writeln!(
                m,
                "Reference: **{} km**. {} of {} ECUs agree within {} km.\n",
                opt(o.reference_km(), ""),
                o.agreeing(),
                o.readings.len(),
                crate::odometer::TOLERANCE_KM
            );
            let out = o.outliers();
            if !out.is_empty() {
                let _ = writeln!(m, "| ECU | km |\n|---|---|");
                for r in out {
                    let _ = writeln!(m, "| {} | {} (differs) |", r.name, r.km);
                }
                m.push('\n');
            }
        }

        if let Some(ref t) = self.trip {
            let _ = writeln!(m, "## Trip computer\n");
            let _ = writeln!(m, "| | TM (long-term) | TA (automatic) |\n|---|---|---|");
            let d = |x: Option<f32>| x.map_or("—".to_string(), |v| format!("{v:.1} km"));
            let c = |x: Option<f32>| x.map_or("—".to_string(), |v| format!("{v:.1} kWh/100 km"));
            let s = |x: Option<u32>| x.map_or("—".to_string(), |v| format!("{v} km/h"));
            let _ = writeln!(
                m,
                "| Distance | {} | {} |",
                d(t.tm.distance_km),
                d(t.ta.distance_km)
            );
            let _ = writeln!(
                m,
                "| Consumption | {} | {} |",
                c(t.tm.consumption_kwh_per_100km),
                c(t.ta.consumption_kwh_per_100km)
            );
            let _ = writeln!(
                m,
                "| Average speed | {} | {} |",
                s(t.tm.avg_speed_kmh),
                s(t.ta.avg_speed_kmh)
            );
            let _ = writeln!(
                m,
                "| Driving time | {} | {} |\n",
                t.tm.duration_hhmm().unwrap_or("—".into()),
                t.ta.duration_hhmm().unwrap_or("—".into())
            );
            let _ = writeln!(
                m,
                "Range shown: {}. Displayed SoC: {}.\n",
                opt(t.range_km, " km"),
                t.displayed_soc_pct
                    .map_or("—".into(), |v| format!("{v:.1} %"))
            );
        }

        if let Some(ref b) = self.battery {
            let _ = writeln!(m, "## Battery\n");
            let _ = writeln!(m, "| | |\n|---|---|");
            let _ = writeln!(
                m,
                "| State of health | {} |",
                b.soh_pct.map_or("—".into(), |v| format!("{v:.2} %"))
            );
            let _ = writeln!(
                m,
                "| State of charge (BMS) | {} |",
                b.soc_pct.map_or("—".into(), |v| format!("{v:.1} %"))
            );
            match &b.layout {
                Some(CellLayout::Cells(n)) => {
                    let _ = writeln!(m, "| Cell groups | {n} |");
                }
                Some(CellLayout::Mismatch(why)) => {
                    let _ = writeln!(m, "| Cell data | not shown: sources disagree ({why}) |");
                }
                _ => {}
            }
            if let Some(s) = b.cells.soh_pct.as_deref().and_then(CellStats::of) {
                let _ = writeln!(m, "| Cell SoH | weakest {:.2} % (cell {}), strongest {:.2} % (cell {}), mean {:.2} % |",
                    s.min, s.min_cell, s.max, s.max_cell, s.mean);
            }
            if let Some(s) = b.cells.capacity_ah.as_deref().and_then(CellStats::of) {
                let _ = writeln!(
                    m,
                    "| Cell capacity | {:.2} / {:.2} / {:.2} Ah (min / mean / max) |",
                    s.min, s.mean, s.max
                );
            }
            if let Some(n) = b.cells.nominal_capacity_ah() {
                let _ = writeln!(
                    m,
                    "| Nominal cell-group capacity | {n:.1} Ah (capacity ÷ SoH) |"
                );
            }
            if let Some(s) = b.cells.voltages_mv.as_deref().and_then(CellStats::of) {
                let _ = writeln!(
                    m,
                    "| Cell voltages | {:.1} – {:.1} mV, spread {:.1} mV |",
                    s.min,
                    s.max,
                    s.spread()
                );
            }
            if let Some(ref t) = b.module_temps {
                if let (Some(mn), Some(mx), Some(mean)) = (t.min(), t.max(), t.mean()) {
                    let _ = writeln!(m, "| Module temperatures | {mn:.1} – {mx:.1} °C, mean {mean:.1} °C ({} sensors) |", t.count());
                }
            }
            m.push('\n');
        }

        if let Some(ref c) = self.charging {
            let _ = writeln!(m, "## Charging (lifetime)\n");
            let _ = writeln!(m, "| | |\n|---|---|");
            let _ = writeln!(m, "| AC sessions | {} |", opt(c.ac_sessions, ""));
            let _ = writeln!(m, "| DC sessions | {} |", opt(c.dc_sessions, ""));
            if let Some(ac) = c.ac_total_raw {
                let _ = writeln!(m, "| AC energy | {ac} kWh (unconfirmed unit) |");
            }
            let _ = writeln!(m, "\nSessions include short automatic restarts.\n");
        }

        if !self.drive_units.is_empty() {
            let _ = writeln!(m, "## Drive units\n");
            let _ = writeln!(m, "| Unit | Operating time | Powered time |\n|---|---|---|");
            for u in &self.drive_units {
                let _ = writeln!(
                    m,
                    "| {} | {} | {} |",
                    u.name,
                    u.operating_s()
                        .map_or("—".into(), |s| format!("{} h", s / 3600)),
                    u.powered_s
                        .map_or("—".into(), |s| format!("{} h", s / 3600))
                );
            }
            m.push('\n');
            for u in self.drive_units.iter().filter(|u| u.consistent()) {
                let n = u.torque_bands.len();
                let torque: Vec<String> = DriveUnitUsage::shares(&u.torque_bands)
                    .iter()
                    .enumerate()
                    .filter(|(_, &s)| s >= 0.05)
                    .map(|(i, s)| format!("{}: {s:.1} %", torque_band_label(i, n)))
                    .collect();
                let _ = writeln!(
                    m,
                    "{} torque (share of operating time): {}\n",
                    u.name,
                    torque.join(", ")
                );
                if let Some(r) = u.regen_share() {
                    let _ = writeln!(m, "{} regenerating: {r:.1} % of operating time\n", u.name);
                }
                let thermal: Vec<String> = DriveUnitUsage::shares(&u.thermal_bands)
                    .iter()
                    .enumerate()
                    .filter(|(_, &s)| s >= 0.05)
                    .map(|(i, s)| format!("{i}: {s:.1} %"))
                    .collect();
                let _ = writeln!(
                    m,
                    "{} inverter temperature bands (estimated, cold → hot, ranges not known): {}\n",
                    u.name,
                    thermal.join(", ")
                );
            }
        }

        if let Some(ref l) = self.learned {
            let _ = writeln!(m, "## Learned consumption (recent driving)\n");
            let _ = writeln!(m, "| Speed | kWh/100 km | Samples |\n|---|---|---|");
            for b in l.learned() {
                let _ = writeln!(
                    m,
                    "| {}–{} km/h | {:.1} | {} |",
                    b.from_kmh, b.to_kmh, b.kwh_per_100km, b.samples
                );
            }
            if let Some(a) = l.weighted_average() {
                let _ = writeln!(
                    m,
                    "\nSample-weighted average {a:.1} kWh/100 km over {} samples.\n",
                    l.total_samples()
                );
            }
        }

        if let Some(ref f) = self.faults {
            let _ = writeln!(m, "## Fault codes\n");
            let _ = writeln!(m, "{} codes from {} ECUs.\n", f.codes.len(), f.ecus_read);
            if !f.codes.is_empty() {
                let _ = writeln!(
                    m,
                    "| ECU | Code | Status | Description |\n|---|---|---|---|"
                );
                for c in &f.codes {
                    let _ = writeln!(
                        m,
                        "| {} | {} | 0x{:02X} | {} |",
                        c.ecu_short.unwrap_or("?"),
                        c.code,
                        c.status,
                        c.title
                    );
                }
                m.push('\n');
            }
        }

        if !self.software.is_empty() {
            let _ = writeln!(m, "## Software\n");
            let _ = writeln!(
                m,
                "| ECU | Description | Diagnostic part | Versions |\n|---|---|---|---|"
            );
            for e in &self.software {
                let versions: Vec<&str> = e.versions.iter().map(|v| v.text.as_str()).collect();
                let _ = writeln!(
                    m,
                    "| {} | {} | {} | {} |",
                    e.name,
                    e.description.as_deref().unwrap_or(""),
                    e.diag_part
                        .as_ref()
                        .map_or(String::new(), |p| p.to_string()),
                    versions.join("<br>")
                );
            }
            m.push('\n');
        }

        if let Some(ref i) = self.ihu {
            let _ = writeln!(m, "## Infotainment unit\n");
            let _ = writeln!(m, "| | |\n|---|---|");
            let rows: [(&str, Option<String>); 6] = [
                ("Software build", i.build.clone()),
                ("Android", i.android_release()),
                ("Security patch level", i.patch_level.clone()),
                ("Hardware type", i.hardware_type.clone()),
                (
                    "Version (0xDA05, meaning unconfirmed)",
                    i.version_da05.clone(),
                ),
                (
                    "Storage wear A (probable)",
                    i.storage_wear_a.and_then(wear_text),
                ),
            ];
            for (label, v) in rows {
                if let Some(v) = v {
                    let _ = writeln!(m, "| {label} | {v} |");
                }
            }
            let orders = i.orders();
            if !orders.is_empty() {
                let _ = writeln!(m, "\n| Update order | Outcome | From | To | Steps | Failed steps |\n|---|---|---|---|---|---|");
                for o in orders.iter().rev() {
                    let outcome = match o.outcome() {
                        OrderOutcome::Installed => "installed",
                        OrderOutcome::InstallFailed => "installation failed",
                        OrderOutcome::EndedWithoutInstall => "ended without installation",
                        OrderOutcome::InProgress => "in progress",
                    };
                    let _ = writeln!(
                        m,
                        "| {} | {outcome} | {} | {} | {} | {} |",
                        o.number,
                        format_utc(o.first_unix()),
                        format_utc(o.last_unix()),
                        o.entries.len(),
                        o.failures()
                    );
                }
                let _ = writeln!(m, "\nThe unit's log keeps only its latest entries.");
            }
            m.push('\n');
        }

        if let Some(ref t) = self.tcam {
            let _ = writeln!(m, "## Telematics (TCAM)\n");
            let _ = writeln!(m, "| | |\n|---|---|");
            if let Some(ref e) = t.backend.entry_point {
                let _ = writeln!(
                    m,
                    "| Backend entry point | {} {} |",
                    e.status,
                    e.time.as_deref().unwrap_or("")
                );
            }
            if let Some(ref st) = t.broker.state {
                let _ = writeln!(
                    m,
                    "| Message broker | {st}, {}/{} topics subscribed |",
                    t.broker.topics_subscribed, t.broker.topics_total
                );
            }
            if !t.backend.features.is_empty() {
                let _ = writeln!(
                    m,
                    "| Enabled features | {} |",
                    t.backend.features.join(", ")
                );
            }
            if let Some(ref fw) = t.modem_firmware {
                let _ = writeln!(m, "| Modem firmware | {fw} |");
            }
            for p in &t.pings {
                let _ = writeln!(m, "| Ping {} | {} |", p.apn, p.result_text());
            }
            for f in &t.failsafe {
                let _ = writeln!(
                    m,
                    "| Logged failsafe concern | {} {} |",
                    f.concern,
                    f.unix.map(format_utc).unwrap_or_default()
                );
            }
            m.push('\n');
        }

        if let Some(ref o) = self.build_options {
            let c = o.counts();
            let _ = writeln!(m, "## Factory options (CEM 0xC010)\n");
            let _ = writeln!(
                m,
                "| Fitted | Supported, not fitted | Not offered |\n|---|---|---|"
            );
            let _ = writeln!(m, "| {} | {} | {} |\n", c.fitted, c.supported, c.absent);
            let fitted: Vec<String> = o
                .indexes(OptionState::Fitted)
                .iter()
                .map(|i| format!("0x{i:02X}"))
                .collect();
            let _ = writeln!(
                m,
                "Fitted option indexes (most aren't named yet): {}\n",
                fitted.join(", ")
            );
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::odometer::OdometerReading;

    #[test]
    fn masks_vins() {
        assert_eq!(mask_vin("LPSVSEDEXXXXXXXXX"), "LPS************XX");
        assert_eq!(mask_vin("ABC"), "***");
    }

    #[test]
    fn renders_only_the_sections_given() {
        let r = VehicleReport {
            created: "2026-11-21 16:00".into(),
            tool_version: "0.0.1".into(),
            vin: Some(mask_vin("LPSVSEDEXXXXXXXXX")),
            odometer: Some(OdometerCheck {
                readings: vec![
                    OdometerReading {
                        ecu: 0x1801,
                        name: "DIM".into(),
                        km: 59_010,
                    },
                    OdometerReading {
                        ecu: 0x1A01,
                        name: "CEM".into(),
                        km: 59_010,
                    },
                ],
            }),
            charging: Some(ChargeStats {
                ac_sessions: Some(392),
                dc_sessions: Some(23),
                ac_total_raw: Some(13329),
                dc_total_raw: Some(158),
            }),
            ..Default::default()
        };
        let md = r.to_markdown();
        assert!(md.contains("| VIN | LPS************XX |"));
        assert!(md.contains("**59010 km**. 2 of 2 ECUs agree"));
        assert!(md.contains("| AC sessions | 392 |"));
        assert!(md.contains("unconfirmed unit"));
        assert!(!md.contains("## Battery"), "absent sections are left out");
        assert!(!md.contains("## Fault codes"));
        assert!(!md.contains("## Infotainment unit"));
    }

    #[test]
    fn renders_the_ihu_and_factory_options() {
        let r = VehicleReport {
            ihu: Some(IhuInfo {
                patch_level: Some("2026-02-01".into()),
                storage_wear_a: Some(1),
                updates: crate::ihu::parse_update_log(
                    b"1000:a:INSTALLATION_STARTING,4000:a:INSTALLATION_FAILED,5000:a:ORDER_REMOVED,5000::NO_ASSIGNMENT",
                ),
                ..Default::default()
            }),
            build_options: BuildOptions::decode(&[1, 2, 2, 0]),
            ..Default::default()
        };
        let md = r.to_markdown();
        assert!(md.contains("| Security patch level | 2026-02-01 |"));
        assert!(md.contains("| Storage wear A (probable) | 0–10 % of estimated life used |"));
        assert!(md.contains("| 1 | installation failed |"));
        assert!(
            md.contains("| 2 | 1 | 1 |"),
            "fitted / supported / absent counts"
        );
        assert!(md.contains("0x01, 0x02"));
    }

    #[test]
    fn tcam_summary_leaves_identifiers_out() {
        let r = VehicleReport {
            tcam: Some(TcamStatus {
                broker: crate::tcam::parse_broker(
                    b"<BROKER:ssl://b.example:8883:CONNECTED><TOPIC:A:SUBSCRIBED>",
                ),
                failsafe: vec![crate::tcam::FailsafeConcern {
                    concern: "FAILSAFE_X".into(),
                    unix: Some(0),
                }],
                identifiers: vec![("Phone number".into(), "+000123".into())],
                ..Default::default()
            }),
            ..Default::default()
        };
        let md = r.to_markdown();
        assert!(md.contains("| Message broker | CONNECTED, 1/1 topics subscribed |"));
        assert!(md.contains("FAILSAFE_X 1970-01-01 00:00 UTC"));
        assert!(
            !md.contains("+000123"),
            "identifiers never go into the report"
        );
    }
}
