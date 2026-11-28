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
use transport::connection::{AbortHandle, Connection};
use transport::discovery::{find_doip_interface, probe};
use transport::uds::{read_data_by_identifier, read_dtc_by_status_mask};

uniffi::setup_scaffolding!();

// The apps' free tier lives in `free.rs`, which isn't in the public
// repository; `build.rs` enables this when the file is present.
#[cfg(free_tier)]
mod free;

const CEM: u16 = 0x1A01;
const BECM: u16 = 0x1635;
const DIM: u16 = 0x1801;

// ─────────────────────────── Records ───────────────────────────

/// How far the running read has got, for a progress bar. Poll it with
/// [`DiagClient::progress`] from another thread while a read runs.
#[derive(uniffi::Record, Debug, Clone, PartialEq)]
pub struct ReadProgress {
    /// What is being read now, e.g. `"cell values"` or `"finding ECUs: CEM"`.
    pub step: String,
    /// Steps finished so far.
    pub done: u32,
    /// Total steps; can grow once the ECUs present are known.
    pub total: u32,
}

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
    /// Module number, 1-based, as on the BECM (0x4B10 = module 1). Modules
    /// that couldn't be read are left out, so use this, not the position.
    pub module: u32,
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
    /// Coldest module temperature sensor, °C.
    pub temp_min_c: Option<f64>,
    /// Warmest module temperature sensor, °C.
    pub temp_max_c: Option<f64>,
    /// Mean of the module temperature sensors, °C.
    pub temp_avg_c: Option<f64>,
    /// Remaining pack energy, kWh (not read from the car yet; demo only).
    pub capacity_remaining_kwh: Option<f64>,
    /// Total usable pack energy, kWh (not read from the car yet; demo only).
    pub capacity_total_kwh: Option<f64>,
    /// Lifetime charging sessions (OBC), if read.
    pub charge: Option<ChargeReport>,
    /// Per-cell-group health summary, if the per-cell series were read.
    pub cell_health: Option<CellHealth>,
    /// Per-cell-group values (voltage, SoH, capacity), cell 1 first; empty if
    /// not read or if the series disagreed about the layout.
    pub cells: Vec<CellInfo>,
    /// True when the pack layout is the verified 108-group (27 × 4) one, so
    /// module numbers on cells and temperature sensors can be trusted.
    pub layout_verified: bool,
    /// Why the per-cell data was dropped (the series disagree), if it was.
    pub layout_problem: Option<String>,
    /// Module temperature sensors (two per module), module 1 first.
    pub module_temps: Vec<ModuleTemp>,
}

/// Lifetime charging sessions from the on-board charger.
#[derive(uniffi::Record)]
pub struct ChargeReport {
    /// AC charging sessions.
    pub ac_sessions: Option<u32>,
    /// DC charging sessions.
    pub dc_sessions: Option<u32>,
    /// AC total, probably kWh (unconfirmed).
    pub ac_total_unconfirmed: Option<u32>,
    /// DC total, unit unknown (unconfirmed).
    pub dc_total_unconfirmed: Option<u32>,
}

/// Summary of per-cell-group SoH and capacity.
#[derive(uniffi::Record)]
pub struct CellHealth {
    /// Lowest cell-group SoH, %. Pack SoH is the weakest cell's.
    pub weakest_soh_pct: f32,
    /// Cell number (1-based) of the weakest.
    pub weakest_cell: u32,
    /// Highest cell-group SoH, %.
    pub strongest_soh_pct: f32,
    /// Cell number (1-based) of the strongest.
    pub strongest_cell: u32,
    /// Mean cell-group SoH, %.
    pub mean_soh_pct: f32,
    /// Lowest cell-group capacity, Ah.
    pub capacity_min_ah: Option<f32>,
    /// Mean cell-group capacity, Ah.
    pub capacity_mean_ah: Option<f32>,
    /// Highest cell-group capacity, Ah.
    pub capacity_max_ah: Option<f32>,
    /// Nominal cell-group capacity measured from this car (capacity ÷ SoH), Ah.
    pub nominal_capacity_ah: Option<f32>,
}

/// One cell group's values.
#[derive(uniffi::Record)]
pub struct CellInfo {
    /// Cell number, 1-based.
    pub cell: u32,
    /// Voltage at 0.1 mV resolution, mV.
    pub voltage_mv: Option<f32>,
    /// State of health, %.
    pub soh_pct: Option<f32>,
    /// Capacity, Ah.
    pub capacity_ah: Option<f32>,
}

/// One module's two temperature sensors.
#[derive(uniffi::Record)]
pub struct ModuleTemp {
    /// Module number, 1-based (sensor pair number if the layout isn't verified).
    pub module: u32,
    /// Sensor A, °C (`None` = no reading).
    pub sensor_a: Option<f32>,
    /// Sensor B, °C.
    pub sensor_b: Option<f32>,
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
    /// Factory build record (CEM 0xF114), labelled.
    pub factory_fields: Vec<FactoryField>,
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
    /// Recorded usage of each drive unit that answered.
    pub drive_units: Vec<DriveUnitReport>,
    /// Infotainment unit identity and update orders, if it answered.
    pub ihu: Option<IhuReport>,
    /// Factory option list (CEM 0xC010), if read.
    pub build_options: Option<BuildOptionsReport>,
    /// Telematics connection summary, if the TCAM answered.
    pub tcam: Option<TcamReport>,
    /// The car's clock (DIM), `YYYY-MM-DD HH:MM:SS`.
    pub clock: Option<String>,
    /// Trip computer values (DIM), if any were read.
    pub trip: Option<TripReport>,
    /// Learned consumption per speed band (VCU1), if read.
    pub learned: Option<LearnedReport>,
    /// Odometer copies from every ECU that answered, if read.
    pub odometer_check: Option<OdometerCheckReport>,
    /// GNSS status and position (TCAM). Location data.
    pub gnss: Option<GnssReport>,
}

/// One labelled field of the factory build record.
#[derive(uniffi::Record)]
pub struct FactoryField {
    /// What the field is (with "probably" where unconfirmed).
    pub label: String,
    /// The value, formatted for display.
    pub value: String,
    /// Whether it identifies the car or its order (hide by default).
    pub identifying: bool,
}

/// One trip meter.
#[derive(uniffi::Record)]
pub struct TripLeg {
    /// Distance, km.
    pub distance_km: Option<f32>,
    /// Average consumption, kWh/100 km.
    pub consumption_kwh_per_100km: Option<f32>,
    /// Average speed, km/h.
    pub avg_speed_kmh: Option<u32>,
    /// Driving time, `H:MM`.
    pub driving_time: Option<String>,
}

/// Trip computer values as the car shows them.
#[derive(uniffi::Record)]
pub struct TripReport {
    /// Range shown, km.
    pub range_km: Option<u32>,
    /// State of charge shown on the display, %.
    pub displayed_soc_pct: Option<f32>,
    /// TM, the long-term trip meter.
    pub long_term: TripLeg,
    /// TA, the automatic trip meter.
    pub automatic: TripLeg,
}

/// One speed band of the learned consumption.
#[derive(uniffi::Record)]
pub struct LearnedBand {
    /// Lower edge, km/h.
    pub from_kmh: u32,
    /// Upper edge, km/h.
    pub to_kmh: u32,
    /// Learned consumption, kWh/100 km.
    pub kwh_per_100km: f32,
    /// Samples behind the value (0 = default / extrapolated).
    pub samples: u32,
}

/// Learned consumption per 5 km/h speed band.
#[derive(uniffi::Record)]
pub struct LearnedReport {
    /// All bands, slowest first.
    pub bands: Vec<LearnedBand>,
    /// Sample-weighted average over learned bands, kWh/100 km.
    pub weighted_average: Option<f32>,
    /// Total samples.
    pub total_samples: u32,
}

/// Odometer copies held by every ECU that answered.
#[derive(uniffi::Record)]
pub struct OdometerCheckReport {
    /// One reading per ECU.
    pub readings: Vec<TamperReading>,
    /// How many agree with the reference within the tolerance.
    pub agreeing: u32,
    /// Agreement tolerance, km.
    pub tolerance_km: u32,
    /// Lowest reading, km.
    pub min_km: Option<u32>,
    /// Highest reading, km.
    pub max_km: Option<u32>,
    /// Readings that differ from the reference.
    pub outliers: Vec<TamperReading>,
}

/// GNSS receiver status and position from the TCAM.
#[derive(uniffi::Record)]
pub struct GnssReport {
    /// Fix in words, e.g. `"3D fix"`.
    pub fix: String,
    /// Satellites used in the fix.
    pub satellites_used: Option<u32>,
    /// Satellites in view, total.
    pub in_view_total: u32,
    /// Satellites in view per system, e.g. `"GPS 12"`.
    pub in_view: Vec<String>,
    /// Horizontal dilution of precision.
    pub hdop: Option<f32>,
    /// Position dilution of precision.
    pub pdop: Option<f32>,
    /// GNSS time, UTC.
    pub utc: Option<String>,
    /// Latitude, degrees (0xFD45 if read, else NMEA).
    pub lat: Option<f64>,
    /// Longitude, degrees.
    pub lon: Option<f64>,
    /// Altitude, m.
    pub altitude_m: Option<f32>,
    /// Fix time of the 0xFD45 position, if read.
    pub position_time: Option<String>,
}

/// Part numbers and version strings of one ECU.
#[derive(uniffi::Record)]
pub struct EcuSoftwareReport {
    /// DoIP address.
    pub address: u16,
    /// Short name, e.g. `"CEM"`.
    pub name: String,
    /// The ECU's own description, if it gave one.
    pub description: Option<String>,
    /// Diagnostic part number.
    pub diag_part: Option<String>,
    /// Hardware part number.
    pub hw_part: Option<String>,
    /// Software part numbers.
    pub sw_parts: Vec<String>,
    /// Serial number (identifying; hide by default).
    pub serial: Option<String>,
    /// Version strings, e.g. `"supplier software version: 2.8.14"`.
    pub versions: Vec<String>,
}

/// Result of the guarded software-version read.
#[derive(uniffi::Record)]
pub struct SoftwareRead {
    /// ECUs read completely, in order.
    pub ecus: Vec<EcuSoftwareReport>,
    /// ECUs finished.
    pub ecus_done: u32,
    /// ECUs that were to be read.
    pub ecus_total: u32,
    /// Why the read stopped early, if it did. The session is then closed so
    /// nothing more is sent; check the car before reconnecting.
    pub stopped: Option<String>,
}

/// Telematics (TCAM) connection summary. Identifiers (SIM, IMEI, phone)
/// are not included.
#[derive(uniffi::Record)]
pub struct TcamReport {
    /// Backend entry-point status and time, e.g. "SUCCESS 2026-11-20 16:42:01".
    pub backend_status: Option<String>,
    /// Message broker state, e.g. "CONNECTED".
    pub broker_state: Option<String>,
    /// Topics subscribed / listed.
    pub topics_subscribed: u32,
    /// Topics listed.
    pub topics_total: u32,
    /// Enabled connected-car features.
    pub features: Vec<String>,
    /// Modem firmware.
    pub modem_firmware: Option<String>,
    /// Latest ping per APN: "APN: 144 ms" or "APN: no answer".
    pub pings: Vec<String>,
    /// Logged failsafe concerns with their UTC time, newest first.
    pub failsafe: Vec<String>,
}

/// One band of a drive-unit histogram.
#[derive(uniffi::Record)]
pub struct BandShare {
    /// Band label, e.g. `"0–50 Nm"` or `"band 2"`.
    pub label: String,
    /// Share of operating time, percent.
    pub share_pct: f32,
    /// Time in the band, seconds.
    pub seconds: u64,
}

/// Recorded usage of one drive unit (lifetime histograms).
#[derive(uniffi::Record)]
pub struct DriveUnitReport {
    /// "Rear" or "Front".
    pub name: String,
    /// Operating time, hours.
    pub operating_h: Option<u64>,
    /// Powered time, hours.
    pub powered_h: Option<u32>,
    /// Share of operating time spent regenerating, percent.
    pub regen_pct: Option<f32>,
    /// Whether the bands match the layout seen so far (if not, they are empty).
    pub bands_trusted: bool,
    /// Torque bands (50 Nm each, most negative first).
    pub torque_bands: Vec<BandShare>,
    /// Inverter temperature bands (estimated; ranges unknown).
    pub thermal_bands: Vec<BandShare>,
    /// Seconds per torque × speed cell, row-major (row 0 = most negative
    /// torque); empty if not read.
    pub time_grid: Vec<u32>,
    /// Peak temperature per cell, °C (`None` = never visited); empty if not read.
    pub peak_grid: Vec<Option<f32>>,
    /// Grid rows (torque, 40 Nm each; row 7 = 0–40 Nm).
    pub grid_rows: u32,
    /// Grid columns (motor speed, 1000 rpm each; column 0 = reverse, column 1 = 0–1000 rpm).
    pub grid_cols: u32,
    /// Torque range per grid row, e.g. `"-40…0 Nm"` (row 0 first).
    pub grid_row_labels: Vec<String>,
    /// Speed per grid column, e.g. `"reverse"` or `"6000–7000 rpm"`.
    pub grid_col_labels: Vec<String>,
}

/// One step of an IHU update order.
#[derive(uniffi::Record)]
pub struct UpdateStep {
    /// Unix time, seconds.
    pub unix: u64,
    /// State as logged, e.g. `"INSTALLATION_FAILED"`.
    pub state: String,
    /// Plain-words label for the state.
    pub label: String,
    /// Whether the step reports a failure.
    pub failed: bool,
}

/// One IHU update order.
#[derive(uniffi::Record)]
pub struct UpdateOrderReport {
    /// 1-based number in the log.
    pub number: u32,
    /// "installed", "installation failed", "ended without installation" or "in progress".
    pub outcome: String,
    /// Steps, oldest first.
    pub steps: Vec<UpdateStep>,
}

/// Infotainment unit identity and update orders.
#[derive(uniffi::Record)]
pub struct IhuReport {
    /// Software build.
    pub build: Option<String>,
    /// Android release, e.g. "13".
    pub android_release: Option<String>,
    /// Security patch level, `YYYY-MM-DD`.
    pub patch_level: Option<String>,
    /// Hardware type, e.g. "DAB".
    pub hardware_type: Option<String>,
    /// Version string of unconfirmed meaning (0xDA05).
    pub version_da05: Option<String>,
    /// Whether the unit has finished starting.
    pub finished_starting: Option<bool>,
    /// Storage wear estimate A in words (probable source).
    pub storage_wear: Option<String>,
    /// Update orders, oldest first.
    pub orders: Vec<UpdateOrderReport>,
}

/// Factory option list (CEM 0xC010).
#[derive(uniffi::Record)]
pub struct BuildOptionsReport {
    /// Options fitted at the factory.
    pub fitted: u32,
    /// Options the car supports but doesn't have.
    pub supported: u32,
    /// Options not offered on this car.
    pub absent: u32,
    /// Raw code per option index: 0 = not offered, 1 = supported, 2 = fitted.
    pub codes: Vec<u8>,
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
    /// Part of the free tier (the apps lock the rest behind the purchase).
    #[cfg(free_tier)]
    pub free: bool,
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
    /// Progress of the running read. A separate lock from `inner`, so the app
    /// can read it while a read holds the session.
    progress: Tracker,
    /// Closes the live connection without the session lock, so
    /// [`DiagClient::disconnect`] can stop a read that is waiting on the car.
    abort: Mutex<Option<AbortHandle>>,
}

/// Shared progress slot: written by a read, read by [`DiagClient::progress`].
#[derive(Default)]
struct Tracker(Mutex<Option<ReadProgress>>);

impl Tracker {
    fn set(&self, step: impl Into<String>, done: usize, total: usize) {
        *self.0.lock().unwrap() = Some(ReadProgress {
            step: step.into(),
            done: done as u32,
            total: total as u32,
        });
    }

    /// Mark step `i` of `steps` as the one running.
    fn step(&self, steps: &[&str], i: usize) {
        self.set(steps[i], i, steps.len());
    }

    fn get(&self) -> Option<ReadProgress> {
        self.0.lock().unwrap().clone()
    }

    /// Start a read; the progress clears when the guard drops, however the read ends.
    fn run(&self) -> TrackerRun<'_> {
        *self.0.lock().unwrap() = None;
        TrackerRun(self)
    }
}

/// Clears the progress when a read ends.
struct TrackerRun<'a>(&'a Tracker);

impl Drop for TrackerRun<'_> {
    fn drop(&mut self) {
        *self.0 .0.lock().unwrap() = None;
    }
}

/// How long each demo read takes in total, so the progress bar is visible
/// without a car. Zero in tests.
#[cfg(not(test))]
fn demo_time(ms: u64) -> Duration {
    Duration::from_millis(ms)
}
#[cfg(test)]
fn demo_time(_ms: u64) -> Duration {
    Duration::ZERO
}

/// Walk the demo through `steps`, spending `total` time on them.
fn demo_walk<S: AsRef<str>>(t: &Tracker, steps: &[S], total: Duration) {
    let each = total / steps.len().max(1) as u32;
    for (i, s) in steps.iter().enumerate() {
        t.set(s.as_ref(), i, steps.len());
        std::thread::sleep(each);
    }
}

/// Steps of a battery read.
const BATTERY_STEPS: [&str; 7] = [
    "pack values",
    "charging history",
    "module temperatures",
    "12 V values and histograms",
    "module voltages",
    "cell values",
    "pack temperature",
];

/// Steps of a vehicle read (as the desktop app, without the software versions).
const VEHICLE_STEPS: [&str; 13] = [
    "identity",
    "odometer",
    "service intervals",
    "trip computer",
    "clock",
    "learned consumption",
    "drive units",
    "finding ECUs",
    "odometer copies",
    "GNSS",
    "factory options",
    "infotainment unit",
    "telematics",
];

/// Demo steps for a read that visits every registry ECU.
fn demo_ecu_steps(prefix: &str) -> Vec<String> {
    cma::ECUS
        .iter()
        .map(|e| format!("{prefix}{}", e.short_name))
        .collect()
}

/// Probe every registry ECU one at a time, reporting each as a step, and
/// return those that answer. Steps run `0..ECUS.len()` out of `total`.
fn find_present(conn: &mut Connection, t: &Tracker, total: usize) -> Vec<&'static cma::EcuInfo> {
    let mut present = Vec::new();
    let mut i = 0;
    t.set(
        format!("finding ECUs: {}", cma::ECUS[0].short_name),
        0,
        total,
    );
    probe_each(conn, |r| {
        i += 1;
        if let Some(next) = cma::ECUS.get(i) {
            t.set(format!("finding ECUs: {}", next.short_name), i, total);
        }
        if r.present {
            present.push(r.ecu);
        }
    });
    present
}

#[uniffi::export]
impl DiagClient {
    /// Create a new, disconnected client.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Session::Disconnected),
            progress: Tracker::default(),
            abort: Mutex::new(None),
        })
    }

    /// Open a connection. Pass a link-local IP like `"169.254.4.10"`, or the
    /// literal `"demo"` to enter demo mode without a car.
    pub fn connect(&self, address: String) -> Result<(), DiagError> {
        if address == "demo" {
            *self.inner.lock().unwrap() = Session::Demo;
            return Ok(());
        }

        let ip: IpAddr =
            address
                .parse()
                .map_err(|e: std::net::AddrParseError| DiagError::InvalidAddress {
                    msg: e.to_string(),
                })?;

        let mut conn = Connection::open(ip)
            .and_then(|c| c.activate_routing())
            .map_err(|e| DiagError::Transport { msg: e.to_string() })?;
        conn.start_keepalive();
        let abort = conn.abort_handle().ok();

        *self.inner.lock().unwrap() = Session::Live(conn);
        *self.abort.lock().unwrap() = abort;
        Ok(())
    }

    /// Whether a session is currently open (live or demo).
    pub fn is_connected(&self) -> bool {
        !matches!(*self.inner.lock().unwrap(), Session::Disconnected)
    }

    /// Close the session, stopping the keepalive and dropping the socket.
    ///
    /// Safe to call while a read is running: the socket is closed first, so
    /// the read fails at once and releases the session instead of finishing.
    pub fn disconnect(&self) {
        if let Some(h) = self.abort.lock().unwrap().take() {
            h.abort();
        }
        let mut guard = self.inner.lock().unwrap();
        if let Session::Live(ref mut c) = *guard {
            c.stop_keepalive();
        }
        *guard = Session::Disconnected;
    }

    /// Progress of the read now running, or `None` when idle. Safe to call
    /// from any thread while another call holds the session.
    pub fn progress(&self) -> Option<ReadProgress> {
        self.progress.get()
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
        let _run = self.progress.run();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => {
                demo_walk(&self.progress, &BATTERY_STEPS, demo_time(1400));
                Ok(sample_battery())
            }
            Session::Live(ref mut conn) => Ok(read_battery(conn, &self.progress)),
        }
    }

    /// Read the vehicle identity / odometer / service report.
    pub fn vehicle_report(&self) -> Result<VehicleReport, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        let _run = self.progress.run();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => {
                demo_walk(&self.progress, &VEHICLE_STEPS, demo_time(2600));
                Ok(sample_vehicle())
            }
            Session::Live(ref mut conn) => Ok(read_vehicle(conn, &self.progress)),
        }
    }

    /// Probe all ECUs and read their trouble codes.
    pub fn dtc_scan(&self) -> Result<Vec<DtcEntry>, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        let _run = self.progress.run();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => {
                demo_walk(
                    &self.progress,
                    &demo_ecu_steps("finding ECUs: "),
                    demo_time(2000),
                );
                Ok(sample_dtcs())
            }
            Session::Live(ref mut conn) => Ok(read_dtcs(conn, &self.progress)),
        }
    }

    /// Probe every ECU and report which are present.
    pub fn ecu_map(&self) -> Result<Vec<EcuStatus>, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        let _run = self.progress.run();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => {
                demo_walk(&self.progress, &demo_ecu_steps("probing "), demo_time(1500));
                Ok(sample_ecu_map())
            }
            Session::Live(ref mut conn) => Ok(read_ecu_map(conn, &self.progress)),
        }
    }

    /// Sweep a DID range on one ECU, returning the DIDs that responded.
    /// The range is clamped so a single call reads at most 4096 DIDs.
    pub fn did_scan(&self, ecu: u16, start: u16, end: u16) -> Result<Vec<DidHit>, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        let _run = self.progress.run();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => {
                let (lo, hi) = (start.min(end), start.max(end));
                let steps: Vec<String> = (lo..=hi)
                    .step_by(16)
                    .map(|d| format!("DID 0x{d:04X}"))
                    .collect();
                demo_walk(&self.progress, &steps, demo_time(1500));
                Ok(sample_did_scan(ecu, start, end))
            }
            Session::Live(ref mut conn) => Ok(read_did_scan(conn, ecu, start, end, &self.progress)),
        }
    }

    /// Read part numbers and software versions, one request at a time.
    ///
    /// Separate from [`DiagClient::vehicle_report`] on purpose: this read
    /// checks that the CEM and VGM still answer before every ECU and
    /// stops at the first request that gets no answer at all. After a stop
    /// the session is closed so nothing more is sent. Takes about a minute;
    /// the car should be parked, not in drive-ready.
    pub fn read_software(&self) -> Result<SoftwareRead, DiagError> {
        let mut guard = self.inner.lock().unwrap();
        let _run = self.progress.run();
        match *guard {
            Session::Disconnected => Err(DiagError::NotConnected),
            Session::Demo => {
                let sw = cma::demo::software();
                let steps: Vec<String> = demo_ecu_steps("finding ECUs: ")
                    .into_iter()
                    .chain(sw.iter().map(|e| e.name.to_string()))
                    .collect();
                demo_walk(&self.progress, &steps, demo_time(3000));
                let ecus: Vec<EcuSoftwareReport> = sw.iter().map(software_report).collect();
                let n = ecus.len() as u32;
                Ok(SoftwareRead {
                    ecus,
                    ecus_done: n,
                    ecus_total: n,
                    stopped: None,
                })
            }
            Session::Live(ref mut conn) => {
                let t = &self.progress;
                let n = cma::ECUS.len();
                let addresses: Vec<u16> = find_present(conn, t, n * 2)
                    .iter()
                    .map(|e| e.address)
                    .collect();
                let total = n + addresses.len();
                let read = cma::ident::read_software_guarded(conn, &addresses, |done, _, ecu| {
                    let name = cma::ecu::lookup(ecu).map_or("?", |e| e.short_name);
                    t.set(name, n + done, total);
                });
                let result = SoftwareRead {
                    ecus: read.software.iter().map(software_report).collect(),
                    ecus_done: read.ecus_done as u32,
                    ecus_total: addresses.len() as u32,
                    stopped: read.aborted.as_ref().map(|a| a.to_string()),
                };
                if read.aborted.is_some() {
                    conn.stop_keepalive();
                    *guard = Session::Disconnected;
                    self.abort.lock().unwrap().take();
                }
                Ok(result)
            }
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
            #[cfg(free_tier)]
            free: free::is_free(p.key),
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
    let vehicles = probe(bind, Duration::from_secs(secs))
        .map_err(|e| DiagError::Transport { msg: e.to_string() })?;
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

/// Battery values in library types; live reads and demo mode both fill
/// this, and [`battery_report`] turns it into the FFI record.
#[derive(Default)]
struct BatteryParts {
    soh: Option<f32>,
    soc: Option<f32>,
    pack_voltage: Option<f32>,
    pack_current: Option<f32>,
    pack_temp_c: Option<f32>,
    coolant_in_c: Option<i8>,
    coolant_out_c: Option<i8>,
    aux_charge: Option<f32>,
    quiescent_ma: Option<f32>,
    capacity_remaining_kwh: Option<f32>,
    capacity_total_kwh: Option<f32>,
    charge: Option<cma::charging::ChargeStats>,
    pack: Option<cma::decode::PackCellVoltages>,
    cells: cma::decode::CellSeries,
    layout: Option<cma::decode::CellLayout>,
    module_temps: Option<cma::decode::PackModuleTemps>,
    temp_hist: Option<cma::decode::TemperatureHistogram>,
    quiescent_hist: Option<cma::decode::QuiescentHistogram>,
}

/// Same reads as the desktop GUI's battery tab.
fn read_battery(conn: &mut Connection, t: &Tracker) -> BatteryReport {
    use cma::decode;
    let step = |i| t.step(&BATTERY_STEPS, i);
    step(0);
    let pack_voltage = read_u16(conn, BECM, 0x4803).map(|v| v as f32);
    let pack_current = read_u16(conn, BECM, 0x4802).map(|raw| raw as i16 as f32 * 0.1);
    let soc = read_u16(conn, BECM, 0x4A89).map(|raw| raw as f32 / 14.75);
    let soh = read_data_by_identifier(conn, BECM, 0x496D)
        .ok()
        .and_then(|d| decode::decode_hvsoh(&d).ok());
    let coolant_in_c = read_u16(conn, BECM, 0x4804).map(|v| (v as f32 * 0.1) as i8);
    let coolant_out_c = read_u16(conn, BECM, 0x4990).map(|v| (v as f32 * 0.1) as i8);
    // Charging sessions live on the OBC.
    step(1);
    let charge = Some(cma::charging::read_charge_stats(conn))
        .filter(|c| *c != cma::charging::ChargeStats::default());

    // Module temperature sensors: 27 DIDs × 2, batched (4-byte length known).
    step(2);
    let temp_values = decode::MODULE_TEMP_DIDS
        .iter()
        .fold(
            cma::fastread::BatchReader::new(decode::MODULE_TEMP_DIDS.map(|d| (BECM, d))),
            |r, &d| r.with_len(BECM, d, 4),
        )
        .read(conn);
    let mut temps = decode::PackModuleTemps::default();
    for did in decode::MODULE_TEMP_DIDS {
        let pair = temp_values
            .get(&(BECM, did))
            .and_then(|d| decode::decode_module_temps(d).ok())
            .unwrap_or([None, None]);
        temps.pairs.push(pair);
    }
    let module_temps = (temps.count() > 0).then_some(temps);

    // CEM 12V values and histograms in one batched read.
    step(3);
    let cem_values = cma::fastread::BatchReader::new([
        (CEM, 0x4028),
        (CEM, 0x4025),
        (CEM, 0x414B),
        (CEM, 0x40D7),
    ])
    .read(conn);
    let cem = |did: u16| cem_values.get(&(CEM, did));
    let aux_charge = cem(0x4028).and_then(|d| decode::decode_accucharge(d).ok());
    let quiescent_ma = cem(0x4025).and_then(|d| decode::decode_quiescent_avg_ma(d).ok());
    let temp_hist = cem(0x414B).and_then(|d| decode::decode_temperature_histogram(d).ok());
    let quiescent_hist = cem(0x40D7).and_then(|d| decode::decode_quiescent_histogram(d).ok());

    // Module voltages, then the per-cell series checked against them.
    step(4);
    let module_read = cma::battery::read_module_voltages(conn);
    step(5);
    let (cells, layout) = cma::battery::read_cells(conn, module_read.module_cells());
    let pack = (module_read.pack.read_count() > 0).then_some(module_read.pack);

    // Pack temperature: BECM 0x4980, Kelvin × 100.
    step(6);
    let pack_temp_c = read_u16(conn, BECM, 0x4980).map(|raw| raw as f32 / 100.0 - 273.15);

    battery_report(BatteryParts {
        soh,
        soc,
        pack_voltage,
        pack_current,
        pack_temp_c,
        coolant_in_c,
        coolant_out_c,
        aux_charge,
        quiescent_ma,
        capacity_remaining_kwh: None,
        capacity_total_kwh: None,
        charge,
        pack,
        cells,
        layout: Some(layout),
        module_temps,
        temp_hist,
        quiescent_hist,
    })
}

fn battery_report(p: BatteryParts) -> BatteryReport {
    use cma::decode::{CellLayout, CellStats};
    let f = |v: Option<f32>| v.map(f64::from);
    let modules: Vec<CellModule> = p
        .pack
        .as_ref()
        .map(|pack| {
            pack.modules
                .iter()
                .enumerate()
                .filter_map(|(i, m)| {
                    m.as_ref().map(|m| CellModule {
                        module: i as u32 + 1,
                        cells_mv: m.cells_mv.to_vec(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    // Cell min/mean/max from the 0.1 mV series when read, else the modules.
    let to_mv = |v: f32| v.round() as u16;
    let (cell_min_mv, cell_max_mv, cell_avg_mv, cell_delta_mv) =
        match p.cells.voltages_mv.as_deref().and_then(CellStats::of) {
            Some(s) => (
                Some(to_mv(s.min)),
                Some(to_mv(s.max)),
                Some(to_mv(s.mean)),
                Some(to_mv(s.spread())),
            ),
            None => cell_stats(&modules),
        };

    let cell_health = p
        .cells
        .soh_pct
        .as_deref()
        .and_then(CellStats::of)
        .map(|soh| {
            let cap = p.cells.capacity_ah.as_deref().and_then(CellStats::of);
            CellHealth {
                weakest_soh_pct: soh.min,
                weakest_cell: soh.min_cell as u32,
                strongest_soh_pct: soh.max,
                strongest_cell: soh.max_cell as u32,
                mean_soh_pct: soh.mean,
                capacity_min_ah: cap.map(|c| c.min),
                capacity_mean_ah: cap.map(|c| c.mean),
                capacity_max_ah: cap.map(|c| c.max),
                nominal_capacity_ah: p.cells.nominal_capacity_ah(),
            }
        });
    let n_cells = [&p.cells.voltages_mv, &p.cells.soh_pct, &p.cells.capacity_ah]
        .iter()
        .filter_map(|s| s.as_ref().map(Vec::len))
        .max()
        .unwrap_or(0);
    let at = |s: &Option<Vec<f32>>, i: usize| s.as_ref().and_then(|v| v.get(i).copied());
    let cells = (0..n_cells)
        .map(|i| CellInfo {
            cell: i as u32 + 1,
            voltage_mv: at(&p.cells.voltages_mv, i),
            soh_pct: at(&p.cells.soh_pct, i),
            capacity_ah: at(&p.cells.capacity_ah, i),
        })
        .collect();

    let mt = p.module_temps.as_ref();
    BatteryReport {
        soh_percent: f(p.soh),
        soc_percent: f(p.soc),
        pack_voltage_v: f(p.pack_voltage),
        pack_current_a: f(p.pack_current),
        pack_temp_c: f(p.pack_temp_c),
        cell_max_mv,
        cell_min_mv,
        cell_avg_mv,
        cell_delta_mv,
        coolant_in_c: p.coolant_in_c,
        coolant_out_c: p.coolant_out_c,
        aux_charge_percent: f(p.aux_charge),
        quiescent_ma: f(p.quiescent_ma),
        modules,
        temp_histogram: p.temp_hist.map(|h| Histogram {
            labels: TEMP_BAND_LABELS.iter().map(|s| s.to_string()).collect(),
            values: h.bins.iter().map(|&v| v as u32).collect(),
        }),
        quiescent_histogram: p.quiescent_hist.map(|h| Histogram {
            labels: QUIESCENT_BIN_LABELS.iter().map(|s| s.to_string()).collect(),
            values: h.bins.iter().map(|&v| v as u32).collect(),
        }),
        temp_min_c: f(mt.and_then(|t| t.min())),
        temp_max_c: f(mt.and_then(|t| t.max())),
        temp_avg_c: f(mt.and_then(|t| t.mean())),
        capacity_remaining_kwh: f(p.capacity_remaining_kwh),
        capacity_total_kwh: f(p.capacity_total_kwh),
        charge: p.charge.map(|c| ChargeReport {
            ac_sessions: c.ac_sessions.map(u32::from),
            dc_sessions: c.dc_sessions.map(u32::from),
            ac_total_unconfirmed: c.ac_total_raw,
            dc_total_unconfirmed: c.dc_total_raw,
        }),
        cell_health,
        cells,
        layout_verified: p.layout.as_ref().is_some_and(CellLayout::is_verified_108),
        layout_problem: match p.layout {
            Some(CellLayout::Mismatch(why)) => Some(why),
            _ => None,
        },
        module_temps: mt
            .map(|t| {
                t.pairs
                    .iter()
                    .enumerate()
                    .map(|(i, [a, b])| ModuleTemp {
                        module: i as u32 + 1,
                        sensor_a: *a,
                        sensor_b: *b,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Min / max / mean / delta of all cell-group voltages, or all `None` if empty.
fn cell_stats(modules: &[CellModule]) -> (Option<u16>, Option<u16>, Option<u16>, Option<u16>) {
    let cells: Vec<u16> = modules
        .iter()
        .flat_map(|m| m.cells_mv.iter().copied())
        .collect();
    if cells.is_empty() {
        return (None, None, None, None);
    }
    let min = *cells.iter().min().unwrap();
    let max = *cells.iter().max().unwrap();
    let avg = (cells.iter().map(|&v| v as u32).sum::<u32>() / cells.len() as u32) as u16;
    (Some(min), Some(max), Some(avg), Some(max - min))
}

/// Vehicle values in library types; live reads and demo mode both fill
/// this, and [`vehicle_report`] turns it into the FFI record.
struct VehicleParts {
    vin: String,
    factory_fields: Vec<cma::decode::LabelledFactoryField>,
    key_position: Option<u8>,
    uptime_secs: Option<f32>,
    odometer_km: Option<u32>,
    tamper: Vec<(String, u32)>,
    interval: ServiceTriple,
    since: ServiceTriple,
    used: ServiceTriple,
    trip: Option<cma::trip::TripComputer>,
    clock: Option<cma::trip::DimClock>,
    learned: Option<cma::consumption::LearnedConsumption>,
    drive_usage: Vec<cma::drive_usage::DriveUnitUsage>,
    odometer_check: Option<cma::odometer::OdometerCheck>,
    gnss: Option<cma::gnss::GnssStatus>,
    position: Option<cma::decode::GpsFix>,
    build_options: Option<cma::build_options::BuildOptions>,
    ihu: Option<cma::ihu::IhuInfo>,
    tcam: Option<cma::tcam::TcamStatus>,
}

/// Same reads as the desktop GUI's vehicle tab (software versions are a
/// separate, guarded read: [`DiagClient::read_software`]).
fn read_vehicle(conn: &mut Connection, t: &Tracker) -> VehicleReport {
    use cma::decode;
    let step = |i| t.step(&VEHICLE_STEPS, i);
    step(0);
    let vin = read_vin(conn);
    let factory_fields = read_data_by_identifier(conn, CEM, 0xF114)
        .ok()
        .and_then(|d| decode::decode_factory_record(&d).ok())
        .map(|r| r.fields())
        .unwrap_or_default();
    let key_position = read_data_by_identifier(conn, CEM, 0xDD0A)
        .ok()
        .and_then(|d| decode::decode_keypos_raw(&d).ok());
    let uptime_secs = read_data_by_identifier(conn, CEM, 0xDD00)
        .ok()
        .and_then(|d| decode::decode_time_seconds(&d).ok());
    step(1);
    let odometer_km = read_data_by_identifier(conn, DIM, 0xDD01)
        .ok()
        .and_then(|d| decode::decode_tamper_km(&d).ok());

    let tamper_sources: &[(&str, u16, u16)] = &[
        ("DIM", DIM, 0xEE98),
        ("CEM", CEM, 0xDD01),
        ("SRS", 0x1C01, 0xDD01),
        ("BCM2", 0x16A1, 0xDD01),
    ];
    let mut tamper = Vec::new();
    for (name, ecu, did) in tamper_sources {
        if let Some(km) = read_data_by_identifier(conn, *ecu, *did)
            .ok()
            .and_then(|d| decode::decode_tamper_km(&d).ok())
        {
            tamper.push((name.to_string(), km));
        }
    }

    step(2);
    let interval = ServiceTriple {
        km: read_data_by_identifier(conn, DIM, 0xDCC5)
            .ok()
            .and_then(|d| decode::decode_km_service_interval(&d).ok()),
        days: read_data_by_identifier(conn, DIM, 0xDCC6)
            .ok()
            .and_then(|d| decode::decode_days_service_interval(&d).ok()),
        hours: read_data_by_identifier(conn, DIM, 0xDCC7)
            .ok()
            .and_then(|d| decode::decode_motor_hours_service_interval(&d).ok()),
    };
    let since = read_data_by_identifier(conn, DIM, 0xD906)
        .ok()
        .and_then(|d| decode::decode_service_since(&d).ok())
        .map(|s| ServiceTriple {
            km: Some(s.km),
            days: Some(s.days()),
            hours: Some(s.motor_hours as u32),
        })
        .unwrap_or(ServiceTriple {
            km: None,
            days: None,
            hours: None,
        });
    let used = read_data_by_identifier(conn, DIM, 0xD903)
        .ok()
        .and_then(|d| decode::decode_service_used(&d).ok())
        .map(|u| ServiceTriple {
            km: Some(u.km as u32),
            days: Some(u.days as u32),
            hours: Some(u.motor_hours as u32),
        })
        .unwrap_or(ServiceTriple {
            km: None,
            days: None,
            hours: None,
        });

    step(3);
    let trip = Some(cma::trip::read_trip_computer(conn))
        .filter(|t| *t != cma::trip::TripComputer::default());
    step(4);
    let clock = cma::trip::read_dim_clock(conn);
    step(5);
    let learned = cma::consumption::read_learned_consumption(conn);
    step(6);
    let drive_usage = cma::drive_usage::read_drive_usage(conn);
    // Only ECUs that answer a one-at-a-time probe, so nothing is sent to
    // addresses that aren't there.
    step(7);
    let addresses = cma::probe::present_addresses(conn);
    step(8);
    let odometer_check =
        Some(cma::odometer::read_odometers(conn, &addresses)).filter(|c| !c.readings.is_empty());
    step(9);
    let gnss = cma::gnss::read_gnss(conn);
    let position = cma::gnss::read_position(conn);
    step(10);
    let build_options = cma::build_options::read_build_options(conn);
    step(11);
    let ihu = cma::ihu::read_ihu(conn);
    step(12);
    let tcam = cma::tcam::read_tcam(conn);

    vehicle_report(VehicleParts {
        vin,
        factory_fields,
        key_position,
        uptime_secs,
        odometer_km,
        tamper,
        interval,
        since,
        used,
        trip,
        clock,
        learned,
        drive_usage,
        odometer_check,
        gnss,
        position,
        build_options,
        ihu,
        tcam,
    })
}

fn vehicle_report(p: VehicleParts) -> VehicleReport {
    let leg = |t: &cma::trip::Trip| TripLeg {
        distance_km: t.distance_km,
        consumption_kwh_per_100km: t.consumption_kwh_per_100km,
        avg_speed_kmh: t.avg_speed_kmh,
        driving_time: t.duration_hhmm(),
    };
    let reading = |r: &cma::odometer::OdometerReading| TamperReading {
        source: r.name.clone(),
        km: r.km,
    };
    VehicleReport {
        vin: p.vin,
        factory_fields: p
            .factory_fields
            .into_iter()
            .map(|f| FactoryField {
                label: f.label,
                value: f.value,
                identifying: f.identifying,
            })
            .collect(),
        key_position: p.key_position,
        uptime_secs: p.uptime_secs.map(f64::from),
        odometer_km: p.odometer_km,
        tamper: p
            .tamper
            .into_iter()
            .map(|(source, km)| TamperReading { source, km })
            .collect(),
        interval: p.interval,
        since: p.since,
        used: p.used,
        drive_units: p.drive_usage.iter().map(drive_unit_report).collect(),
        ihu: p.ihu.as_ref().map(ihu_report),
        build_options: p.build_options.as_ref().map(build_options_report),
        tcam: p.tcam.as_ref().map(tcam_report),
        clock: p.clock.map(|c| c.to_string()),
        trip: p.trip.map(|t| TripReport {
            range_km: t.range_km,
            displayed_soc_pct: t.displayed_soc_pct,
            long_term: leg(&t.tm),
            automatic: leg(&t.ta),
        }),
        learned: p.learned.map(|l| LearnedReport {
            weighted_average: l.weighted_average(),
            total_samples: l.total_samples(),
            bands: l
                .bands
                .iter()
                .map(|b| LearnedBand {
                    from_kmh: b.from_kmh.into(),
                    to_kmh: b.to_kmh.into(),
                    kwh_per_100km: b.kwh_per_100km,
                    samples: b.samples.into(),
                })
                .collect(),
        }),
        odometer_check: p.odometer_check.map(|c| OdometerCheckReport {
            readings: c.readings.iter().map(reading).collect(),
            agreeing: c.agreeing() as u32,
            tolerance_km: cma::odometer::TOLERANCE_KM,
            min_km: c.range().map(|r| r.0),
            max_km: c.range().map(|r| r.1),
            outliers: c.outliers().into_iter().map(reading).collect(),
        }),
        gnss: (p.gnss.is_some() || p.position.is_some()).then(|| {
            let g = p.gnss.unwrap_or_default();
            let pos = p.position.as_ref();
            GnssReport {
                fix: g.fix_text().to_string(),
                satellites_used: g.satellites_used.map(u32::from),
                in_view_total: g.total_in_view(),
                in_view: g
                    .satellites_in_view
                    .iter()
                    .map(|s| format!("{} {}", s.system, s.count))
                    .collect(),
                hdop: g.hdop,
                pdop: g.pdop,
                utc: g.utc.clone(),
                lat: pos.map(|p| f64::from(p.lat)).or(g.lat),
                lon: pos.map(|p| f64::from(p.lon)).or(g.lon),
                altitude_m: pos.map(|p| p.asl_m).or(g.altitude_m),
                position_time: pos.map(|p| p.timestamp.clone()),
            }
        }),
    }
}

fn software_report(e: &cma::ident::EcuSoftware) -> EcuSoftwareReport {
    EcuSoftwareReport {
        address: e.address,
        name: e.name.clone(),
        description: e.description.clone(),
        diag_part: e.diag_part.as_ref().map(|p| p.to_string()),
        hw_part: e.hw_part.as_ref().map(|p| p.to_string()),
        sw_parts: e.sw_parts.iter().map(|p| p.to_string()).collect(),
        serial: e.serial.as_ref().map(|p| p.to_string()),
        versions: e
            .versions
            .iter()
            .map(|v| format!("{}: {}", v.label, v.text))
            .collect(),
    }
}

fn band_shares(bands: &[u32], label: impl Fn(usize) -> String) -> Vec<BandShare> {
    cma::drive_usage::DriveUnitUsage::shares(bands)
        .into_iter()
        .zip(bands)
        .enumerate()
        .map(|(i, (share_pct, &s))| BandShare {
            label: label(i),
            share_pct,
            seconds: u64::from(s),
        })
        .collect()
}

fn drive_unit_report(u: &cma::drive_usage::DriveUnitUsage) -> DriveUnitReport {
    use cma::drive_usage::{
        grid_col_label, grid_row_range, torque_band_label, GRID_COLS, GRID_ROWS,
    };
    let trusted = u.consistent();
    let n = u.torque_bands.len();
    DriveUnitReport {
        name: u.name.to_string(),
        operating_h: u.operating_s().map(|s| s / 3600),
        powered_h: u.powered_s.map(|s| s / 3600),
        regen_pct: u.regen_share(),
        bands_trusted: trusted,
        torque_bands: if trusted {
            band_shares(&u.torque_bands, |i| torque_band_label(i, n))
        } else {
            Vec::new()
        },
        thermal_bands: if trusted {
            band_shares(&u.thermal_bands, |i| format!("band {i}"))
        } else {
            Vec::new()
        },
        time_grid: if u.grids_ok() {
            u.time_grid.clone()
        } else {
            Vec::new()
        },
        peak_grid: if u.grids_ok() {
            u.peak_grid.clone()
        } else {
            Vec::new()
        },
        grid_rows: GRID_ROWS as u32,
        grid_cols: GRID_COLS as u32,
        grid_row_labels: (0..GRID_ROWS)
            .map(|r| {
                let (from, to) = grid_row_range(r);
                format!("{from}…{to} Nm")
            })
            .collect(),
        grid_col_labels: (0..GRID_COLS).map(grid_col_label).collect(),
    }
}

fn ihu_report(i: &cma::ihu::IhuInfo) -> IhuReport {
    use cma::ihu::OrderOutcome;
    IhuReport {
        build: i.build.clone(),
        android_release: i.android_release(),
        patch_level: i.patch_level.clone(),
        hardware_type: i.hardware_type.clone(),
        version_da05: i.version_da05.clone(),
        finished_starting: i.finished_starting,
        storage_wear: i.storage_wear_a.and_then(cma::ihu::wear_text),
        orders: i
            .orders()
            .iter()
            .map(|o| UpdateOrderReport {
                number: o.number as u32,
                outcome: match o.outcome() {
                    OrderOutcome::Installed => "installed",
                    OrderOutcome::InstallFailed => "installation failed",
                    OrderOutcome::EndedWithoutInstall => "ended without installation",
                    OrderOutcome::InProgress => "in progress",
                }
                .to_string(),
                steps: o
                    .entries
                    .iter()
                    .map(|e| UpdateStep {
                        unix: e.unix,
                        state: e.state.clone(),
                        label: e.label(),
                        failed: e.is_failure(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn build_options_report(o: &cma::build_options::BuildOptions) -> BuildOptionsReport {
    use cma::build_options::OptionState;
    let c = o.counts();
    BuildOptionsReport {
        fitted: c.fitted as u32,
        supported: c.supported as u32,
        absent: c.absent as u32,
        codes: o
            .states
            .iter()
            .map(|s| match *s {
                OptionState::Absent => 0,
                OptionState::Supported => 1,
                OptionState::Fitted => 2,
                OptionState::Unknown(b) => b,
            })
            .collect(),
    }
}

fn tcam_report(t: &cma::tcam::TcamStatus) -> TcamReport {
    TcamReport {
        backend_status: t.backend.entry_point.as_ref().map(|e| {
            format!("{} {}", e.status, e.time.as_deref().unwrap_or(""))
                .trim()
                .to_string()
        }),
        broker_state: t.broker.state.clone(),
        topics_subscribed: t.broker.topics_subscribed as u32,
        topics_total: t.broker.topics_total as u32,
        features: t.backend.features.clone(),
        modem_firmware: t.modem_firmware.clone(),
        pings: t
            .pings
            .iter()
            .map(|p| format!("{}: {}", p.apn, p.result_text()))
            .collect(),
        failsafe: t
            .failsafe
            .iter()
            .map(|f| {
                format!(
                    "{} {}",
                    f.concern,
                    f.unix.map(cma::ihu::format_utc).unwrap_or_default()
                )
                .trim()
                .to_string()
            })
            .collect(),
    }
}

fn read_dtcs(conn: &mut Connection, t: &Tracker) -> Vec<DtcEntry> {
    // Probe, then read codes from each ECU that answered and has them; the
    // total grows once the present ECUs are known.
    let n = cma::ECUS.len();
    let present: Vec<_> = find_present(conn, t, n * 2)
        .into_iter()
        .filter(|e| e.supports_dtc)
        .collect();
    let total = n + present.len();

    let mut dtcs = Vec::new();
    for (i, ecu) in present.into_iter().enumerate() {
        t.set(format!("reading codes: {}", ecu.short_name), n + i, total);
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

fn read_ecu_map(conn: &mut Connection, t: &Tracker) -> Vec<EcuStatus> {
    let n = cma::ECUS.len();
    let mut out = Vec::new();
    t.set(format!("probing {}", cma::ECUS[0].short_name), 0, n);
    probe_each(conn, |r| {
        if let Some(next) = cma::ECUS.get(out.len() + 1) {
            t.set(format!("probing {}", next.short_name), out.len() + 1, n);
        }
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

fn read_did_scan(
    conn: &mut Connection,
    ecu: u16,
    start: u16,
    end: u16,
    t: &Tracker,
) -> Vec<DidHit> {
    let (start, end) = (start.min(end), start.max(end));
    let end = end.min(start.saturating_add(4095)); // cap one call to 4096 DIDs
    let count = (end - start) as usize + 1;
    let mut hits = Vec::new();
    for did in start..=end {
        t.set(format!("DID 0x{did:04X}"), (did - start) as usize, count);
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
    data.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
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

/// Demo battery: the desktop demo's values ([`cma::demo`]).
fn sample_battery() -> BatteryReport {
    use cma::demo;
    battery_report(BatteryParts {
        soh: Some(91.14),
        soc: Some(37.0),
        pack_voltage: Some(392.5),
        pack_current: Some(0.3),
        pack_temp_c: Some(26.85),
        coolant_in_c: Some(20),
        coolant_out_c: Some(19),
        aux_charge: Some(79.9),
        quiescent_ma: Some(47.8),
        capacity_remaining_kwh: Some(49.4),
        capacity_total_kwh: Some(71.1),
        charge: Some(demo::charge()),
        pack: Some(demo::pack()),
        cells: demo::cells(),
        layout: Some(cma::decode::CellLayout::Cells(cma::decode::CELL_COUNT)),
        module_temps: Some(demo::module_temps()),
        temp_hist: Some(demo::temp_histogram()),
        quiescent_hist: Some(demo::quiescent_histogram()),
    })
}

/// Demo vehicle: the desktop demo's values ([`cma::demo`]).
fn sample_vehicle() -> VehicleReport {
    use cma::demo;
    let km = demo::ODOMETER_KM;
    vehicle_report(VehicleParts {
        vin: demo::VIN.to_string(),
        factory_fields: demo::factory_fields(),
        key_position: Some(0x02),
        uptime_secs: Some(138_565_085.8),
        odometer_km: Some(km),
        tamper: ["DIM", "CEM", "SRS", "BCM2"]
            .iter()
            .map(|n| (n.to_string(), km))
            .collect(),
        interval: ServiceTriple {
            km: Some(30_000),
            days: Some(720),
            hours: Some(1300),
        },
        since: ServiceTriple {
            km: Some(52897),
            days: Some(1585),
            hours: Some(1131),
        },
        used: ServiceTriple {
            km: Some(1272),
            days: Some(17),
            hours: Some(19),
        },
        trip: Some(demo::trip()),
        clock: Some(demo::clock()),
        learned: demo::learned(),
        drive_usage: demo::drive_usage(),
        odometer_check: Some(demo::odometer_check()),
        gnss: Some(demo::gnss()),
        position: None,
        build_options: demo::build_options(),
        ihu: Some(demo::ihu()),
        tcam: Some(demo::tcam()),
    })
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
        .map(|(i, did)| {
            // Payload only (no 62 + DID echo), like the live read.
            let data = [0x00, 0x00, i as u8, i as u8 + 1];
            DidHit {
                did,
                hex: hex_string(&data),
                length: data.len() as u32,
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_vehicle_matches_the_desktop_demo() {
        // Every vehicle section is filled from cma::demo, like the GUI's --demo.
        let v = sample_vehicle();
        assert_eq!(v.vin, cma::demo::VIN);
        assert_eq!(v.odometer_km, Some(cma::demo::ODOMETER_KM));
        assert!(v.factory_fields.iter().any(|f| f.identifying));
        assert_eq!(v.drive_units.len(), 2);
        let rear = &v.drive_units[0];
        assert!(rear.bands_trusted);
        assert_eq!(rear.torque_bands.len(), 14);
        assert_eq!(rear.torque_bands[7].label, "0–50 Nm");
        assert!((rear.regen_pct.unwrap() - 20.3).abs() < 0.1);
        assert_eq!(
            rear.time_grid.len(),
            (rear.grid_rows * rear.grid_cols) as usize
        );
        let ihu = v.ihu.unwrap();
        assert_eq!(ihu.android_release.as_deref(), Some("13"));
        assert_eq!(ihu.orders.len(), 3);
        assert_eq!(ihu.orders[1].outcome, "installation failed");
        let o = v.build_options.unwrap();
        assert_eq!((o.fitted, o.supported, o.absent), (60, 122, 74));
        let t = v.tcam.unwrap();
        assert_eq!(t.broker_state.as_deref(), Some("CONNECTED"));
        assert_eq!(t.pings.len(), 2);
        assert!(!t.features.is_empty() && !t.failsafe.is_empty() && t.modem_firmware.is_some());
        let trip = v.trip.unwrap();
        assert_eq!(trip.range_km, Some(290));
        assert_eq!(trip.long_term.driving_time.as_deref(), Some("32:57"));
        assert!(v.clock.unwrap().starts_with("2026-11-21"));
        let l = v.learned.unwrap();
        assert_eq!(l.bands.len(), cma::consumption::BANDS);
        assert!(l.weighted_average.is_some());
        let oc = v.odometer_check.unwrap();
        assert_eq!((oc.agreeing, oc.readings.len()), (33, 33));
        assert!(oc.outliers.is_empty());
        let g = v.gnss.unwrap();
        assert_eq!(g.fix, "3D fix");
        assert_eq!((g.in_view_total, g.lat, g.lon), (33, Some(0.0), Some(0.0)));
    }

    #[test]
    fn sample_battery_matches_the_desktop_demo() {
        // Cell health, per-cell values and module temperatures come through.
        let b = sample_battery();
        assert!(b.layout_verified && b.layout_problem.is_none());
        assert_eq!(b.cells.len(), cma::decode::CELL_COUNT);
        assert_eq!(b.modules.len(), cma::decode::MODULE_COUNT);
        assert_eq!(b.module_temps.len(), cma::decode::MODULE_COUNT);
        let h = b.cell_health.unwrap();
        assert_eq!(h.weakest_cell, 47);
        assert!((h.weakest_soh_pct - 91.14).abs() < 0.01);
        assert!(h.nominal_capacity_ah.is_some());
        assert_eq!(b.charge.unwrap().ac_sessions, Some(392));
        assert_eq!(
            (b.temp_min_c.map(f64::round), b.temp_max_c.map(f64::round)),
            (Some(20.0), Some(21.0))
        );
        assert_eq!(b.capacity_total_kwh, Some(71.1f32 as f64));
    }

    #[test]
    fn demo_software_read_is_complete() {
        // Demo returns every sample ECU and never stops early.
        let r = demo().read_software().unwrap();
        assert_eq!(r.ecus.len(), cma::demo::software().len());
        assert_eq!(r.ecus_done, r.ecus_total);
        assert!(r.stopped.is_none());
        assert!(r.ecus.iter().all(|e| !e.versions.is_empty()));
    }

    #[test]
    fn untrusted_bands_are_left_out() {
        let u = cma::drive_usage::DriveUnitUsage {
            ecu: cma::drive_usage::IHFA,
            name: "Front",
            powered_s: None,
            thermal_bands: vec![10; 10],
            torque_bands: vec![1; 14],
            time_grid: vec![0; 224],
            peak_grid: vec![None; 224],
        };
        let r = drive_unit_report(&u);
        assert!(!r.bands_trusted);
        assert!(r.torque_bands.is_empty());
        assert_eq!(r.time_grid.len(), 224);
        assert_eq!((r.grid_rows, r.grid_cols), (14, 16));
        // One label per row and column, matching the desktop hover text.
        assert_eq!(r.grid_row_labels.len(), 14);
        assert_eq!(r.grid_row_labels[7], "0…40 Nm");
        assert_eq!(r.grid_col_labels[0], "reverse");
        assert_eq!(r.grid_col_labels[1], "0–1000 rpm");
    }

    /// A client already in demo mode.
    fn demo() -> Arc<DiagClient> {
        let c = DiagClient::new();
        c.connect("demo".into()).unwrap();
        c
    }

    #[test]
    fn new_client_is_disconnected_and_refuses_reads() {
        // Before connect every read reports NotConnected.
        let c = DiagClient::new();
        assert!(!c.is_connected());
        assert!(matches!(c.vin(), Err(DiagError::NotConnected)));
        assert!(matches!(c.battery_report(), Err(DiagError::NotConnected)));
    }

    #[test]
    fn demo_connect_and_disconnect() {
        // "demo" connects without a car; disconnect returns to NotConnected everywhere.
        let c = demo();
        assert!(c.is_connected());
        c.disconnect();
        assert!(!c.is_connected());
        assert!(matches!(c.vin(), Err(DiagError::NotConnected)));
        assert!(matches!(c.battery_report(), Err(DiagError::NotConnected)));
        assert!(matches!(c.vehicle_report(), Err(DiagError::NotConnected)));
        assert!(matches!(c.dtc_scan(), Err(DiagError::NotConnected)));
        assert!(matches!(c.ecu_map(), Err(DiagError::NotConnected)));
        assert!(matches!(
            c.did_scan(0x1A01, 0, 1),
            Err(DiagError::NotConnected)
        ));
        assert!(matches!(c.read_live(vec![0]), Err(DiagError::NotConnected)));
        assert!(matches!(c.read_software(), Err(DiagError::NotConnected)));
    }

    #[test]
    fn disconnect_stops_a_read_waiting_on_a_silent_car() {
        // A fake gateway on 127.0.0.1 grants routing activation, then never
        // answers. Without the abort a full battery read would wait out every
        // request; Disconnect has to end it at once.
        use std::io::{Read, Write};
        use std::time::Instant;
        let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", transport::DOIP_PORT)) else {
            eprintln!("DoIP port busy; skipping");
            return;
        };
        let gateway = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 19];
            s.read_exact(&mut req).unwrap();
            s.write_all(&[
                0x02, 0xFD, 0x00, 0x06, 0x00, 0x00, 0x00, 0x09, 0x0E, 0x80, 0x10, 0x21, 0x10, 0x00,
                0x00, 0x00, 0x00,
            ])
            .unwrap();
            // Swallow requests silently until the client closes.
            let mut buf = [0u8; 512];
            while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
        });
        let c = DiagClient::new();
        c.connect("127.0.0.1".into()).unwrap();
        let reader = {
            let c = c.clone();
            std::thread::spawn(move || c.battery_report())
        };
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        c.disconnect();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert!(!c.is_connected());
        reader.join().unwrap().unwrap();
        gateway.join().unwrap();
    }

    #[test]
    fn connect_rejects_unparseable_address() {
        // A non-IP, non-"demo" address fails before any socket is opened.
        let c = DiagClient::new();
        assert!(matches!(
            c.connect("not-an-ip".into()),
            Err(DiagError::InvalidAddress { .. })
        ));
        assert!(!c.is_connected());
    }

    #[test]
    fn demo_drive_units_carry_heat_map_grids() {
        // The apps draw the operating maps in demo mode too, so the demo
        // vehicle must deliver full grids with some visited cells.
        let v = demo().vehicle_report().unwrap();
        assert!(!v.drive_units.is_empty());
        for u in &v.drive_units {
            assert_eq!(u.time_grid.len(), (u.grid_rows * u.grid_cols) as usize);
            assert_eq!(u.peak_grid.len(), u.time_grid.len());
            assert!(u.time_grid.iter().any(|&s| s > 0));
            assert!(u.peak_grid.iter().any(|p| p.is_some()));
        }
    }

    #[test]
    fn progress_is_idle_before_and_after_a_read() {
        // Nothing is reported while idle, and a finished read clears its progress.
        let c = demo();
        assert_eq!(c.progress(), None);
        c.vehicle_report().unwrap();
        c.dtc_scan().unwrap();
        assert_eq!(c.progress(), None);
    }

    #[test]
    fn tracker_reports_named_steps() {
        // `step` reports the step's name, its index as done, and the step count.
        let t = Tracker::default();
        let run = t.run();
        t.step(&BATTERY_STEPS, 5);
        assert_eq!(
            t.get(),
            Some(ReadProgress {
                step: "cell values".into(),
                done: 5,
                total: 7
            })
        );
        drop(run);
        assert_eq!(t.get(), None);
    }

    #[test]
    fn demo_walk_ends_on_the_last_step() {
        // The demo walks every step in order; the last one stays set until the run ends.
        let t = Tracker::default();
        demo_walk(&t, &VEHICLE_STEPS, Duration::ZERO);
        assert_eq!(
            t.get(),
            Some(ReadProgress {
                step: "telematics".into(),
                done: 12,
                total: 13
            })
        );
    }

    #[test]
    fn demo_vin_is_placeholder() {
        // Demo mode never carries a real VIN.
        assert_eq!(demo().vin().unwrap(), "LPSVSEDEXXXXXXXXX");
    }

    #[test]
    fn demo_battery_report_shape() {
        // Headline values are present and the cell stats are consistent.
        let b = demo().battery_report().unwrap();
        assert!(b.soh_percent.is_some() && b.soc_percent.is_some());
        assert!(!b.modules.is_empty());
        assert!(b.modules.iter().all(|m| m.cells_mv.len() == 4));
        // Each module carries its own number (1-based), not just a position.
        assert!(b
            .modules
            .iter()
            .enumerate()
            .all(|(i, m)| m.module == i as u32 + 1));
        let (max, min) = (b.cell_max_mv.unwrap(), b.cell_min_mv.unwrap());
        assert!(max >= min);
        if let Some(h) = b.temp_histogram {
            assert_eq!(h.labels.len(), h.values.len());
        }
    }

    #[test]
    fn demo_vehicle_report_shape() {
        // Identity and odometer fields are filled with placeholder data.
        let v = demo().vehicle_report().unwrap();
        assert_eq!(v.vin, "LPSVSEDEXXXXXXXXX");
        assert!(v.odometer_km.is_some());
        assert!(!v.drive_units.is_empty());
    }

    #[test]
    fn demo_dtc_scan_lists_seed_codes() {
        // The two sample codes come back ECU-prefixed with a description.
        let d = demo().dtc_scan().unwrap();
        let codes: Vec<&str> = d.iter().map(|e| e.code.as_str()).collect();
        assert!(codes.contains(&"CEM-B171D57"), "{codes:?}");
        assert!(d.iter().all(|e| !e.description.is_empty()));
    }

    #[test]
    fn demo_ecu_map_covers_registry_with_pakm_absent() {
        // One entry per registered ECU; only PAKM is shown absent.
        let m = demo().ecu_map().unwrap();
        assert_eq!(m.len(), cma::ECUS.len());
        assert!(m.iter().all(|e| e.present == (e.short_name != "PAKM")));
    }

    #[test]
    fn demo_did_scan_hits_within_range() {
        // Hits fall inside the requested range, even if given reversed.
        let hits = demo().did_scan(0x1A01, 0x4100, 0x4000).unwrap();
        assert_eq!(hits.len(), 3);
        assert!(hits.iter().all(|h| (0x4000..=0x4100).contains(&h.did)));
        assert_eq!(hits[0].did, 0x4000);
        assert_eq!(hits[2].did, 0x4100);
        // Length matches the payload bytes shown (no 62 + DID echo).
        assert!(hits
            .iter()
            .all(|h| h.hex.split_whitespace().count() == h.length as usize));
    }

    #[test]
    fn demo_read_live_one_sample_per_index() {
        // Known indices get a value; an out-of-range index gets None.
        let bad = cma::live::LIVE_PIDS.len() as u32;
        let s = demo().read_live(vec![0, 1, bad]).unwrap();
        assert_eq!(
            s.iter().map(|x| x.index).collect::<Vec<_>>(),
            vec![0, 1, bad]
        );
        assert!(s[0].value.is_some() && s[1].value.is_some());
        assert!(s[2].value.is_none());
    }

    #[test]
    fn ecu_list_matches_registry() {
        // Every registered ECU is listed and marked present.
        let l = ecu_list();
        assert_eq!(l.len(), cma::ECUS.len());
        assert!(l.iter().all(|e| e.present && !e.short_name.is_empty()));
        assert!(l.iter().any(|e| e.short_name == "CEM" && e.address == CEM));
    }

    #[test]
    fn live_pids_are_indexed_in_order() {
        // Indices are 0..n and labels are non-empty.
        let p = live_pids();
        assert_eq!(p.len(), cma::live::LIVE_PIDS.len());
        assert!(p
            .iter()
            .enumerate()
            .all(|(i, x)| x.index == i as u32 && !x.label.is_empty()));
    }

    #[test]
    fn library_version_is_crate_version() {
        // The version string is the crate's Cargo version.
        assert_eq!(library_version(), env!("CARGO_PKG_VERSION"));
        assert!(!library_version().is_empty());
    }
}
