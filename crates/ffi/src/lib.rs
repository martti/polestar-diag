//! UniFFI bridge exposing the read-only diagnostic core to native apps
//! (SwiftUI on iOS/macOS, Jetpack Compose on Android).
//!
//! This is a thin, stable surface over the `transport` / `cma` / `uds-dtc`
//! crates. `connect` opens a real DoIP session (or `"demo"` for sample data);
//! per-tab methods (`battery_report`, `vehicle_report`, `dtc_scan`) read the
//! relevant DIDs/DTCs over the wire. Each method holds the session lock for
//! the duration of its I/O so the single TCP stream is never used concurrently.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cma::probe::probe_each;
use transport::connection::Connection;
use transport::discovery::{find_doip_interface, probe};
use transport::uds::{read_data_by_identifier, read_dtc_by_status_mask};

uniffi::setup_scaffolding!();

const CEM: u16 = 0x1A01;
const BECM: u16 = 0x1635;
const DIM: u16 = 0x1801;

// ─────────────────────────── Records ───────────────────────────

/// A diagnostic trouble code paired with a human-readable description.
#[derive(uniffi::Record)]
pub struct DtcEntry {
    /// ECU-prefixed SAE J2012 code, e.g. `"CEM-B171D57"`.
    pub code: String,
    /// Best available description (community dictionary / standards fallback).
    pub description: String,
}

/// A vehicle found on the local network during discovery.
#[derive(uniffi::Record)]
pub struct DiscoveredCar {
    /// The vehicle's IP address, e.g. `"169.254.4.10"`.
    pub ip: String,
    /// VIN from the announcement, or empty if not present.
    pub vin: String,
}

/// One battery module's four cell-group voltages, in millivolts.
#[derive(uniffi::Record)]
pub struct CellModule {
    /// 4 cell-group voltages (mV).
    pub cells_mv: Vec<u16>,
}

/// A labelled histogram (paired labels + counts).
#[derive(uniffi::Record)]
pub struct Histogram {
    /// Bucket labels, e.g. `"25 °C"` or `"40–79 mA"`.
    pub labels: Vec<String>,
    /// Count per bucket.
    pub values: Vec<u32>,
}

/// HV traction battery report. All scalar fields are optional — a value that
/// couldn't be read is `None` rather than failing the whole report.
#[derive(uniffi::Record)]
pub struct BatteryReport {
    /// State of health, percent.
    pub soh_percent: Option<f64>,
    /// State of charge, percent.
    pub soc_percent: Option<f64>,
    /// Pack voltage, volts.
    pub pack_voltage_v: Option<f64>,
    /// Pack current, amperes (negative = discharge).
    pub pack_current_a: Option<f64>,
    /// Pack temperature, °C.
    pub pack_temp_c: Option<f64>,
    /// Highest cell-group voltage across the pack, mV.
    pub cell_max_mv: Option<u16>,
    /// Lowest cell-group voltage across the pack, mV.
    pub cell_min_mv: Option<u16>,
    /// Mean cell-group voltage across the pack, mV.
    pub cell_avg_mv: Option<u16>,
    /// Spread between the highest and lowest cell group, mV.
    pub cell_delta_mv: Option<u16>,
    /// Coolant inlet temperature, °C.
    pub coolant_in_c: Option<i8>,
    /// Coolant outlet temperature, °C.
    pub coolant_out_c: Option<i8>,
    /// 12V auxiliary battery charge, percent.
    pub aux_charge_percent: Option<f64>,
    /// 12V quiescent current average, mA.
    pub quiescent_ma: Option<f64>,
    /// Per-module cell-group voltages (typically 27 modules × 4 groups).
    pub modules: Vec<CellModule>,
    /// Cumulative time spent in each temperature band.
    pub temp_histogram: Option<Histogram>,
    /// 12V quiescent-current distribution.
    pub quiescent_histogram: Option<Histogram>,
}

/// Odometer cross-check reading from one ECU.
#[derive(uniffi::Record)]
pub struct TamperReading {
    /// ECU short name holding the copy, e.g. `"CEM"`.
    pub source: String,
    /// Odometer value held by that ECU, km.
    pub km: u32,
}

/// A km / days / motor-hours triple used for service intervals.
#[derive(uniffi::Record)]
pub struct ServiceTriple {
    /// Kilometres component, if present.
    pub km: Option<u32>,
    /// Days component, if present.
    pub days: Option<u32>,
    /// Motor-hours component, if present.
    pub hours: Option<u32>,
}

/// Vehicle identity / odometer / service report.
#[derive(uniffi::Record)]
pub struct VehicleReport {
    /// Vehicle Identification Number.
    pub vin: String,
    /// Factory build record lines (VIN, order, chassis, build/engine codes…).
    pub factory_lines: Vec<String>,
    /// Raw key-position / ignition-state byte, if read.
    pub key_position: Option<u8>,
    /// CEM uptime, seconds.
    pub uptime_secs: Option<f64>,
    /// Canonical odometer reading, km.
    pub odometer_km: Option<u32>,
    /// Per-ECU odometer copies for tamper cross-check.
    pub tamper: Vec<TamperReading>,
    /// Configured service interval.
    pub interval: ServiceTriple,
    /// Counters since last service.
    pub since: ServiceTriple,
    /// Counters used toward next service.
    pub used: ServiceTriple,
}

/// Presence + identity of one ECU after a probe.
#[derive(uniffi::Record)]
pub struct EcuStatus {
    /// DoIP logical address.
    pub address: u16,
    /// Short name, e.g. `"CEM"`.
    pub short_name: String,
    /// Descriptive name.
    pub long_name: String,
    /// Whether the ECU answered the probe.
    pub present: bool,
    /// Whether it supports the ReadDTCInformation service.
    pub supports_dtc: bool,
}

/// One positive hit from a DID sweep.
#[derive(uniffi::Record)]
pub struct DidHit {
    /// The Data Identifier that responded.
    pub did: u16,
    /// Response payload as space-separated hex, e.g. `"62 F1 90 4C 50 …"`.
    pub hex: String,
    /// Payload length in bytes.
    pub length: u32,
}

/// Catalogue entry describing a pollable live PID.
#[derive(uniffi::Record)]
pub struct LivePidInfo {
    /// Stable index into the catalogue (used as a selection key).
    pub index: u32,
    /// Short label, e.g. `"Torque"`.
    pub label: String,
    /// Unit string, e.g. `"Nm"`.
    pub unit: String,
    /// Grouping header, e.g. `"BECM · Battery"`.
    pub group: String,
    /// Suggested decimal places.
    pub decimals: u8,
}

/// One sampled live value.
#[derive(uniffi::Record)]
pub struct LiveSample {
    /// Catalogue index this sample is for.
    pub index: u32,
    /// Decoded value, or `None` if the read/decoded failed this cycle.
    pub value: Option<f64>,
}

// ─────────────────────────── Errors ───────────────────────────

/// Errors surfaced to the host application.
#[derive(uniffi::Error, Debug, thiserror::Error)]
pub enum DiagError {
    /// The supplied connection address could not be parsed.
    #[error("invalid address: {msg}")]
    InvalidAddress {
        /// Parser message.
        msg: String,
    },
    /// Opening or activating the DoIP connection failed.
    #[error("connection failed: {msg}")]
    Transport {
        /// Underlying transport error.
        msg: String,
    },
    /// An operation requiring an open session was attempted while disconnected.
    #[error("not connected")]
    NotConnected,
}

// ─────────────────────────── Client ───────────────────────────

/// Current session state held behind the client's mutex.
enum Session {
    Disconnected,
    /// Demo mode: returns sample data without a car.
    Demo,
    /// A live, routing-activated DoIP connection.
    Live(Connection),
}

/// A diagnostic session handle held by the app for the lifetime of a connection.
#[derive(uniffi::Object)]
pub struct DiagClient {
    inner: Mutex<Session>,
}

#[uniffi::export]
impl DiagClient {
    /// Create a new, disconnected client.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Session::Disconnected),
        })
    }

    /// Open a connection. Pass a link-local IP like `"169.254.4.10"`, or the
    /// literal `"demo"` to enter demo mode without a car.
    pub fn connect(&self, address: String) -> Result<(), DiagError> {
        if address == "demo" {
            *self.inner.lock().unwrap() = Session::Demo;
            return Ok(());
        }

        let ip: IpAddr = address
            .parse()
            .map_err(|e: std::net::AddrParseError| DiagError::InvalidAddress { msg: e.to_string() })?;

        let mut conn = Connection::open(ip)
            .and_then(|c| c.activate_routing())
            .map_err(|e| DiagError::Transport { msg: e.to_string() })?;
        conn.start_keepalive();

        *self.inner.lock().unwrap() = Session::Live(conn);
        Ok(())
    }

    /// Whether a session is currently open (live or demo).
    pub fn is_connected(&self) -> bool {
        !matches!(*self.inner.lock().unwrap(), Session::Disconnected)
    }

    /// Close the session, stopping the keepalive and dropping the socket.
    pub fn disconnect(&self) {
        let mut guard = self.inner.lock().unwrap();
        if let Session::Live(ref mut c) = *guard {
            c.stop_keepalive();
        }
        *guard = Session::Disconnected;
    }

    /// Quick VIN read for headers. Empty string if unavailable.
    pub fn vin(&self) -> Result<String, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => Ok("LPSVSEDEXXXXXXXXX".to_string()),
            Session::Live(ref mut conn) => Ok(read_vin(conn)),
        }
    }

    /// Read the full HV battery report.
    pub fn battery_report(&self) -> Result<BatteryReport, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => Ok(sample_battery()),
            Session::Live(ref mut conn) => Ok(read_battery(conn)),
        }
    }

    /// Read the vehicle identity / odometer / service report.
    pub fn vehicle_report(&self) -> Result<VehicleReport, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => Ok(sample_vehicle()),
            Session::Live(ref mut conn) => Ok(read_vehicle(conn)),
        }
    }

    /// Probe all ECUs and read their trouble codes.
    pub fn dtc_scan(&self) -> Result<Vec<DtcEntry>, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => Ok(sample_dtcs()),
            Session::Live(ref mut conn) => Ok(read_dtcs(conn)),
        }
    }

    /// Probe every ECU and report which are present.
    pub fn ecu_map(&self) -> Result<Vec<EcuStatus>, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => Ok(sample_ecu_map()),
            Session::Live(ref mut conn) => Ok(read_ecu_map(conn)),
        }
    }

    /// Sweep a DID range on one ECU, returning the DIDs that responded.
    /// The range is clamped so a single call reads at most 4096 DIDs.
    pub fn did_scan(&self, ecu: u16, start: u16, end: u16) -> Result<Vec<DidHit>, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => Ok(sample_did_scan(ecu, start, end)),
            Session::Live(ref mut conn) => Ok(read_did_scan(conn, ecu, start, end)),
        }
    }

    /// Sample the selected live PIDs once (call repeatedly on a timer).
    pub fn read_live(&self, indices: Vec<u32>) -> Result<Vec<LiveSample>, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => Ok(demo_live(&indices)),
            Session::Live(ref mut conn) => Ok(read_live_values(conn, &indices)),
        }
    }
}

/// The full ECU registry (no probe / connection needed) — for pickers.
/// `present` is always true here (it just means "known in the registry").
#[uniffi::export]
pub fn ecu_list() -> Vec<EcuStatus> {
    cma::ECUS
        .iter()
        .map(|e| EcuStatus {
            address: e.address,
            short_name: e.short_name.to_string(),
            long_name: e.long_name.to_string(),
            present: true,
            supports_dtc: e.supports_dtc,
        })
        .collect()
}

/// The static live-PID catalogue (no connection needed).
#[uniffi::export]
pub fn live_pids() -> Vec<LivePidInfo> {
    cma::live::LIVE_PIDS
        .iter()
        .enumerate()
        .map(|(i, p)| LivePidInfo {
            index: i as u32,
            label: p.label.to_string(),
            unit: p.unit.to_string(),
            group: p.group.to_string(),
            decimals: p.decimals,
        })
        .collect()
}

/// Discover vehicles on the local network by broadcasting a DoIP Vehicle
/// Identification Request and collecting unicast replies for `timeout_secs`.
///
/// On iOS the Local Network permission must already be granted (the app
/// triggers the prompt via Network.framework before calling this).
#[uniffi::export]
pub fn discover(timeout_secs: u32) -> Result<Vec<DiscoveredCar>, DiagError> {
    let bind = find_doip_interface().unwrap_or(Ipv4Addr::UNSPECIFIED);
    let secs = timeout_secs.clamp(1, 30) as u64;
    let vehicles =
        probe(bind, Duration::from_secs(secs)).map_err(|e| DiagError::Transport { msg: e.to_string() })?;
    Ok(vehicles
        .into_iter()
        .map(|v| DiscoveredCar {
            ip: v.ip.to_string(),
            vin: v.vin_str().unwrap_or("").to_string(),
        })
        .collect())
}

/// One IPv4 network interface, for the connect-screen diagnostic.
#[derive(uniffi::Record)]
pub struct NetIface {
    /// Interface name, e.g. `"eth0"`.
    pub name: String,
    /// IPv4 address, e.g. `"169.254.10.10"`.
    pub ip: String,
    /// True for a `169.254.x.x` link-local address (what the car uses).
    pub is_link_local: bool,
}

/// List the device's IPv4 interfaces so the user can confirm whether a
/// link-local (169.254.x.x) address negotiated on the Ethernet adapter.
/// Loopback is omitted.
#[uniffi::export]
pub fn network_interfaces() -> Vec<NetIface> {
    let Ok(addrs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    addrs
        .into_iter()
        .filter_map(|iface| match iface.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => {
                let o = v4.ip.octets();
                Some(NetIface {
                    name: iface.name,
                    ip: v4.ip.to_string(),
                    is_link_local: o[0] == 169 && o[1] == 254,
                })
            }
            _ => None,
        })
        .collect()
}

/// Diagnostic-core version string — a quick sanity check that the FFI link works.
#[uniffi::export]
pub fn library_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

// ─────────────────────── Live reads ───────────────────────

fn read_vin(conn: &mut Connection) -> String {
    read_data_by_identifier(conn, CEM, 0xF190)
        .ok()
        .map(|d| String::from_utf8_lossy(&d).trim().to_string())
        .unwrap_or_default()
}

fn read_u16(conn: &mut Connection, ecu: u16, did: u16) -> Option<u16> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 2 {
            Some(u16::from_be_bytes([d[0], d[1]]))
        } else {
            None
        }
    })
}

fn read_battery(conn: &mut Connection) -> BatteryReport {
    let pack_voltage_v = read_u16(conn, BECM, 0x4803).map(|v| v as f64);
    let pack_current_a = read_u16(conn, BECM, 0x4802).map(|raw| raw as i16 as f64 * 0.1);
    let soc_percent = read_u16(conn, BECM, 0x4A89).map(|raw| raw as f64 / 14.75);
    let soh_percent = read_data_by_identifier(conn, BECM, 0x496D)
        .ok()
        .and_then(|d| cma::decode::decode_hvsoh(&d).ok())
        .map(|v| v as f64);
    let coolant_in_c = read_u16(conn, BECM, 0x4804).map(|v| (v as f32 * 0.1) as i8);
    let coolant_out_c = read_u16(conn, BECM, 0x4990).map(|v| (v as f32 * 0.1) as i8);

    let aux_charge_percent = read_data_by_identifier(conn, CEM, 0x4028)
        .ok()
        .and_then(|d| cma::decode::decode_accucharge(&d).ok())
        .map(|v| v as f64);
    let quiescent_ma = read_data_by_identifier(conn, CEM, 0x4025)
        .ok()
        .and_then(|d| cma::decode::decode_quiescent_avg_ma(&d).ok())
        .map(|v| v as f64);

    // Per-module cell voltages (BECM 0x4B10..=0x4B2A).
    let mut modules = Vec::new();
    for did in cma::decode::MODULE_VOLTAGE_DID_START..=cma::decode::MODULE_VOLTAGE_DID_END {
        if let Ok(data) = read_data_by_identifier(conn, BECM, did) {
            if let Ok(mv) = cma::decode::decode_module_cell_voltages(&data) {
                modules.push(CellModule {
                    cells_mv: mv.cells_mv.to_vec(),
                });
            }
        }
    }
    let (cell_min_mv, cell_max_mv, cell_avg_mv, cell_delta_mv) = cell_stats(&modules);

    let temp_histogram = read_data_by_identifier(conn, CEM, 0x414B)
        .ok()
        .and_then(|d| cma::decode::decode_temperature_histogram(&d).ok())
        .map(|h| Histogram {
            labels: TEMP_BAND_LABELS.iter().map(|s| s.to_string()).collect(),
            values: h.bins.iter().map(|&v| v as u32).collect(),
        });

    let quiescent_histogram = read_data_by_identifier(conn, CEM, 0x40D7)
        .ok()
        .and_then(|d| cma::decode::decode_quiescent_histogram(&d).ok())
        .map(|h| Histogram {
            labels: QUIESCENT_BIN_LABELS.iter().map(|s| s.to_string()).collect(),
            values: h.bins.iter().map(|&v| v as u32).collect(),
        });

    let pack_temp_c = read_data_by_identifier(conn, BECM, 0x4980).ok().and_then(|d| {
        if d.len() >= 2 {
            let raw = u16::from_be_bytes([d[0], d[1]]);
            Some(raw as f64 / 100.0 - 273.15)
        } else {
            None
        }
    });

    BatteryReport {
        soh_percent,
        soc_percent,
        pack_voltage_v,
        pack_current_a,
        pack_temp_c,
        cell_max_mv,
        cell_min_mv,
        cell_avg_mv,
        cell_delta_mv,
        coolant_in_c,
        coolant_out_c,
        aux_charge_percent,
        quiescent_ma,
        modules,
        temp_histogram,
        quiescent_histogram,
    }
}

/// Min / max / mean / delta of all cell-group voltages, or all `None` if empty.
fn cell_stats(modules: &[CellModule]) -> (Option<u16>, Option<u16>, Option<u16>, Option<u16>) {
    let cells: Vec<u16> = modules.iter().flat_map(|m| m.cells_mv.iter().copied()).collect();
    if cells.is_empty() {
        return (None, None, None, None);
    }
    let min = *cells.iter().min().unwrap();
    let max = *cells.iter().max().unwrap();
    let avg = (cells.iter().map(|&v| v as u32).sum::<u32>() / cells.len() as u32) as u16;
    (Some(min), Some(max), Some(avg), Some(max - min))
}

fn read_vehicle(conn: &mut Connection) -> VehicleReport {
    let vin = read_vin(conn);

    let factory_lines = read_data_by_identifier(conn, CEM, 0xF114)
        .ok()
        .and_then(|d| cma::decode::decode_factory_record(&d).ok())
        .map(|r| r.records)
        .unwrap_or_default();

    let key_position = read_data_by_identifier(conn, CEM, 0xDD0A)
        .ok()
        .and_then(|d| cma::decode::decode_keypos_raw(&d).ok());

    let uptime_secs = read_data_by_identifier(conn, CEM, 0xDD00)
        .ok()
        .and_then(|d| cma::decode::decode_time_seconds(&d).ok())
        .map(|v| v as f64);

    let odometer_km = read_data_by_identifier(conn, DIM, 0xDD01)
        .ok()
        .and_then(|d| cma::decode::decode_tamper_km(&d).ok());

    let tamper_sources: &[(&str, u16, u16)] = &[
        ("DIM", DIM, 0xEE98),
        ("CEM", CEM, 0xDD01),
        ("SRS", 0x1C01, 0xDD01),
        ("BCM2", 0x16A1, 0xDD01),
    ];
    let mut tamper = Vec::new();
    for (name, ecu, did) in tamper_sources {
        if let Ok(data) = read_data_by_identifier(conn, *ecu, *did) {
            if let Ok(km) = cma::decode::decode_tamper_km(&data) {
                tamper.push(TamperReading {
                    source: name.to_string(),
                    km,
                });
            }
        }
    }

    let interval = ServiceTriple {
        km: read_data_by_identifier(conn, DIM, 0xDCC5)
            .ok()
            .and_then(|d| cma::decode::decode_km_service_interval(&d).ok()),
        days: read_data_by_identifier(conn, DIM, 0xDCC6)
            .ok()
            .and_then(|d| cma::decode::decode_days_service_interval(&d).ok()),
        hours: read_data_by_identifier(conn, DIM, 0xDCC7)
            .ok()
            .and_then(|d| cma::decode::decode_motor_hours_service_interval(&d).ok()),
    };

    let since = read_data_by_identifier(conn, DIM, 0xD906)
        .ok()
        .and_then(|d| cma::decode::decode_service_since(&d).ok())
        .map(|s| ServiceTriple {
            km: Some(s.km),
            days: Some(s.days()),
            hours: Some(s.motor_hours as u32),
        })
        .unwrap_or(ServiceTriple { km: None, days: None, hours: None });

    let used = read_data_by_identifier(conn, DIM, 0xD903)
        .ok()
        .and_then(|d| cma::decode::decode_service_used(&d).ok())
        .map(|u| ServiceTriple {
            km: Some(u.km as u32),
            days: Some(u.days as u32),
            hours: Some(u.motor_hours as u32),
        })
        .unwrap_or(ServiceTriple { km: None, days: None, hours: None });

    VehicleReport {
        vin,
        factory_lines,
        key_position,
        uptime_secs,
        odometer_km,
        tamper,
        interval,
        since,
        used,
    }
}

fn read_dtcs(conn: &mut Connection) -> Vec<DtcEntry> {
    let mut present: Vec<&'static cma::EcuInfo> = Vec::new();
    probe_each(conn, |r| {
        if r.present && r.ecu.supports_dtc {
            present.push(r.ecu);
        }
    });

    let mut dtcs = Vec::new();
    for ecu in present {
        if let Ok(reports) = read_dtc_by_status_mask(conn, ecu.address, 0x20) {
            for d in reports {
                let resolved = cma::resolve(d.raw, d.status, Some(ecu));
                let description = resolved
                    .description
                    .clone()
                    .unwrap_or_else(|| resolved.title.clone());
                dtcs.push(DtcEntry {
                    code: format!("{}-{}", ecu.short_name, resolved.code),
                    description,
                });
            }
        }
    }
    dtcs
}

fn read_ecu_map(conn: &mut Connection) -> Vec<EcuStatus> {
    let mut out = Vec::new();
    probe_each(conn, |r| {
        out.push(EcuStatus {
            address: r.ecu.address,
            short_name: r.ecu.short_name.to_string(),
            long_name: r.ecu.long_name.to_string(),
            present: r.present,
            supports_dtc: r.ecu.supports_dtc,
        });
    });
    out
}

fn read_did_scan(conn: &mut Connection, ecu: u16, start: u16, end: u16) -> Vec<DidHit> {
    let (start, end) = (start.min(end), start.max(end));
    let end = end.min(start.saturating_add(4095)); // cap one call to 4096 DIDs
    let mut hits = Vec::new();
    for did in start..=end {
        if let Ok(data) = read_data_by_identifier(conn, ecu, did) {
            hits.push(DidHit {
                did,
                hex: hex_string(&data),
                length: data.len() as u32,
            });
        }
    }
    hits
}

fn read_live_values(conn: &mut Connection, indices: &[u32]) -> Vec<LiveSample> {
    indices
        .iter()
        .map(|&i| {
            let value = cma::live::LIVE_PIDS.get(i as usize).and_then(|pid| {
                read_data_by_identifier(conn, pid.ecu, pid.did)
                    .ok()
                    .and_then(|d| (pid.decode)(&d))
            });
            LiveSample { index: i, value }
        })
        .collect()
}

fn hex_string(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

// ─────────────────────── Band labels ───────────────────────

/// Temperature-histogram band-centre labels (matches `decode::TemperatureHistogram`).
const TEMP_BAND_LABELS: [&str; 12] = [
    "75 °C", "65 °C", "55 °C", "45 °C", "35 °C", "25 °C", "15 °C", "5 °C", "-5 °C", "-15 °C",
    "-25 °C", "-35 °C",
];

/// Quiescent-current histogram bin labels (matches `decode::QuiescentHistogram`).
const QUIESCENT_BIN_LABELS: [&str; 7] = [
    "0–9 mA",
    "10–19 mA",
    "20–29 mA",
    "30–39 mA",
    "40–79 mA",
    "80–119 mA",
    "120+ mA",
];

// ─────────────────────── Demo samples ───────────────────────

fn sample_battery() -> BatteryReport {
    let base: [u16; 27] = [
        3634, 3635, 3637, 3635, 3633, 3631, 3631, 3633, 3632, 3631, 3631, 3630, 3630, 3630, 3634,
        3634, 3634, 3635, 3632, 3635, 3632, 3630, 3633, 3632, 3634, 3635, 3636,
    ];
    let modules: Vec<CellModule> = base
        .iter()
        .map(|&b| CellModule {
            cells_mv: vec![b, b + 1, b + 2, b + 3],
        })
        .collect();
    let (cell_min_mv, cell_max_mv, cell_avg_mv, cell_delta_mv) = cell_stats(&modules);

    BatteryReport {
        soh_percent: cma::decode::decode_hvsoh(&[0x00, 0x00, 0x23, 0x9A]).ok().map(|v| v as f64),
        soc_percent: Some(71.0),
        pack_voltage_v: Some(392.5),
        pack_current_a: Some(0.3),
        pack_temp_c: Some(26.8),
        cell_max_mv,
        cell_min_mv,
        cell_avg_mv,
        cell_delta_mv,
        coolant_in_c: Some(27),
        coolant_out_c: Some(26),
        aux_charge_percent: Some(79.9),
        quiescent_ma: Some(47.8),
        modules,
        temp_histogram: Some(Histogram {
            labels: TEMP_BAND_LABELS.iter().map(|s| s.to_string()).collect(),
            values: vec![0, 0, 0, 30, 878, 3482, 3871, 1584, 145, 2, 0, 0],
        }),
        quiescent_histogram: Some(Histogram {
            labels: QUIESCENT_BIN_LABELS.iter().map(|s| s.to_string()).collect(),
            values: vec![19, 17, 713, 2660, 510, 18, 3],
        }),
    }
}

fn sample_vehicle() -> VehicleReport {
    VehicleReport {
        vin: "LPSVSEDEXXXXXXXXX".to_string(),
        factory_lines: vec![
            "LPSVSEDEXXXXXXXXX".to_string(),
            "000000000".to_string(),
            "534".to_string(),
            "000000".to_string(),
            "RF80".to_string(),
        ],
        key_position: Some(0x0B),
        uptime_secs: Some(20040.0),
        odometer_km: Some(18452),
        tamper: vec![
            TamperReading { source: "DIM".to_string(), km: 18452 },
            TamperReading { source: "CEM".to_string(), km: 18452 },
            TamperReading { source: "SRS".to_string(), km: 18445 },
            TamperReading { source: "BCM2".to_string(), km: 18452 },
        ],
        interval: ServiceTriple { km: Some(30000), days: Some(720), hours: Some(1300) },
        since: ServiceTriple { km: Some(12300), days: Some(210), hours: Some(180) },
        used: ServiceTriple { km: Some(17700), days: Some(510), hours: Some(1120) },
    }
}

fn sample_dtcs() -> Vec<DtcEntry> {
    [
        (0x1A01u16, [0x97, 0x1D, 0x57u8], 0x2Fu8), // CEM B171D57
        (0x1401, [0xEC, 0x72, 0x92], 0x2F),        // ASDM U2C7292
    ]
    .iter()
    .map(|&(addr, raw, status)| {
        let ecu = cma::lookup_ecu(addr);
        let resolved = cma::resolve(raw, status, ecu);
        let short = ecu.map(|e| e.short_name).unwrap_or("?");
        let description = resolved
            .description
            .clone()
            .unwrap_or_else(|| resolved.title.clone());
        DtcEntry {
            code: format!("{short}-{}", resolved.code),
            description,
        }
    })
    .collect()
}

fn sample_ecu_map() -> Vec<EcuStatus> {
    // All registered ECUs present except PAKM (the absent tile on the seed car).
    cma::ECUS
        .iter()
        .map(|e| EcuStatus {
            address: e.address,
            short_name: e.short_name.to_string(),
            long_name: e.long_name.to_string(),
            present: e.short_name != "PAKM",
            supports_dtc: e.supports_dtc,
        })
        .collect()
}

fn sample_did_scan(_ecu: u16, start: u16, end: u16) -> Vec<DidHit> {
    let (start, end) = (start.min(end), start.max(end));
    // A few plausible hits spread across the requested range.
    [start, start.wrapping_add((end - start) / 2), end]
        .into_iter()
        .enumerate()
        .map(|(i, did)| DidHit {
            did,
            hex: format!("62 {:02X} {:02X} {:02X} {:02X}", did >> 8, did & 0xFF, i, i + 1),
            length: 4,
        })
        .collect()
}

// A monotonically advancing counter so demo live values appear to move.
static DEMO_CYCLE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn demo_live(indices: &[u32]) -> Vec<LiveSample> {
    let cycle = DEMO_CYCLE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    indices
        .iter()
        .map(|&i| {
            let value = cma::live::LIVE_PIDS.get(i as usize).map(|p| {
                let base = demo_base(p);
                let amp = (base.abs() * 0.015).max(0.4);
                base + amp * ((cycle as f64) * 0.4 + i as f64).sin()
            });
            LiveSample { index: i, value }
        })
        .collect()
}

/// Plausible resting value for a demo PID, picked from its unit/group.
fn demo_base(p: &cma::live::LivePid) -> f64 {
    let twelve_v = p.group.starts_with("CEM") || p.label.contains("12V");
    match p.unit {
        "%" if p.label.contains("SoH") => 91.0,
        "%" => 71.0,
        "V" if twelve_v => 14.2,
        "V" => 392.0,
        "A" if twelve_v => 5.0,
        "A" => 2.0,
        "°C" => 28.0,
        "kW" if p.label.contains("limit") => 150.0,
        "kW" => 1.0,
        "bar" => 8.0,
        _ => 0.0, // rpm, km/h, Nm, unitless
    }
}
