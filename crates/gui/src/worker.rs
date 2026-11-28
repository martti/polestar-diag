use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cma::decode::GpsFix;
use cma::decode::{
    self, CellLayout, CellSeries, CellStats, DtcExtended, DtcSnapshot, PackCellVoltages,
    PackModuleTemps, QuiescentHistogram, TemperatureHistogram,
};
use cma::gnss::GnssStatus;
use cma::ident::EcuSoftware;
use cma::lookup::{resolve, ResolvedDtc};
use cma::probe::{probe_each, EcuProbeResult};
use cma::trip::{read_dim_clock, read_trip_computer, DimClock, TripComputer};
use transport::connection::Connection;
use transport::discovery;
use transport::uds::{
    read_data_by_identifier, read_dtc_by_status_mask, read_dtc_extended_data, read_dtc_snapshot,
};

const BECM: u16 = 0x1635;
const CEM: u16 = 0x1A01;
const DIM: u16 = 0x1801;

/// State shared between the UI thread and the background worker.
///
/// The worker writes results here behind a mutex; the UI reads it every frame.
#[derive(Default)]
pub struct AppState {
    /// One-line status message shown in the status bar.
    pub status: String,
    /// True while a DoIP connection to the car is open.
    pub connected: bool,
    /// VIN from the DoIP vehicle announcement seen during discovery, if any.
    pub vin: Option<String>,

    /// Result of the last battery read, if one has completed.
    pub battery: Option<BatteryData>,
    /// Result of the last vehicle-info read, if one has completed.
    pub vehicle: Option<VehicleData>,
    /// Result of the last DTC scan, if one has completed.
    pub dtcs: Option<DtcData>,
    /// Result of the last DID sweep, if one has completed.
    pub did_scan: Option<DidScanData>,
    /// Progress of a running DID sweep as `(done, total)` DIDs; `None` when idle.
    pub did_scan_progress: Option<(u32, u32)>,
    /// Progress of a running battery, vehicle or DTC read as `(done, total)` steps; `None` when idle.
    pub scan_progress: Option<(u32, u32)>,
    /// Live-data polling state and latest values, once live polling has started.
    pub live: Option<LiveData>,
    /// Closes the open connection from the UI thread, so Disconnect works
    /// even while a read is waiting on the car.
    pub abort: Option<transport::connection::AbortHandle>,
    /// Vehicles found by the last network scan; `None` before the first scan.
    pub discovered: Option<Vec<FoundVehicle>>,
    /// True while a network scan is running.
    pub discovering: bool,
    /// Set by the UI to stop a running scan; checked between attempts.
    pub stop_scan: bool,
    /// Status changes and raw errors, oldest first, for the connect
    /// screen's log (at most [`LOG_LINES`]; never VINs).
    pub log: Vec<String>,
}

/// A vehicle that answered the DoIP discovery broadcast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundVehicle {
    /// Address of its DoIP gateway.
    pub ip: IpAddr,
    /// VIN from the announcement, when it was valid text.
    pub vin: Option<String>,
}

/// Everything the battery tab shows.
pub struct BatteryData {
    /// HV battery state of health, percent (BECM 0x496D).
    pub soh: Option<f32>,
    /// HV battery state of charge, percent (BECM 0x4A89).
    pub soc: Option<f32>,
    /// HV pack voltage, volts (BECM 0x4803).
    pub pack_voltage: Option<f32>,
    /// HV pack current, amps, signed (BECM 0x4802).
    pub pack_current: Option<f32>,
    /// Highest cell voltage, mV.
    pub cell_max_mv: Option<u16>,
    /// Lowest cell voltage, mV.
    pub cell_min_mv: Option<u16>,
    /// Mean cell voltage, mV.
    pub cell_avg_mv: Option<u16>,
    /// Spread between highest and lowest cell voltage, mV.
    pub cell_delta_mv: Option<u16>,
    /// Highest module temperature sensor reading, °C.
    pub temp_max_c: Option<i8>,
    /// Lowest module temperature sensor reading, °C.
    pub temp_min_c: Option<i8>,
    /// Mean of the module temperature sensor readings, °C.
    pub temp_avg_c: Option<i8>,
    /// Remaining pack energy, kWh. Not read yet (always `None` from the car).
    pub capacity_remaining_kwh: Option<f32>,
    /// Total usable pack energy, kWh. Not read yet (always `None` from the car).
    pub capacity_total_kwh: Option<f32>,
    /// Lifetime AC/DC charging sessions and totals (OBC).
    pub charge: Option<cma::charging::ChargeStats>,
    /// Battery coolant inlet temperature, °C (BECM 0x4804).
    pub coolant_in_c: Option<i8>,
    /// Battery coolant outlet temperature, °C (BECM 0x4990).
    pub coolant_out_c: Option<i8>,
    /// Number of battery modules in the cell-voltage read.
    pub module_count: Option<u8>,
    /// Cells per module; set only when the 108-cell layout is verified.
    pub cells_per_module: Option<u8>,
    /// All module temperature sensor readings, if any were read.
    pub module_temps: Option<PackModuleTemps>,
    /// Per-cell series (0.1 mV voltages, SoH, capacity), already checked
    /// against each other; empty if they disagreed.
    pub cells: CellSeries,
    /// The pack layout the cell data describes.
    pub cell_layout: CellLayout,
    /// 12V battery state of charge, percent (CEM 0x4028).
    pub aux_charge: Option<f32>,
    /// 12V quiescent (sleep) current average, mA (CEM 0x4025).
    pub quiescent_ma: Option<f32>,
    /// Per-module cell voltages, if any module answered.
    pub pack: Option<PackCellVoltages>,
    /// Lifetime HV battery temperature histogram (CEM 0x414B).
    pub temp_hist: Option<TemperatureHistogram>,
    /// 12V quiescent current histogram (CEM 0x40D7).
    pub quiescent_hist: Option<QuiescentHistogram>,
    /// HV pack temperature, °C (first value of BECM 0x4980).
    pub pack_temp_c: Option<f32>,
}

/// Everything the vehicle tab shows.
pub struct VehicleData {
    /// VIN read from CEM 0xF190.
    pub vin: Option<String>,
    /// Factory build record (CEM 0xF114), labelled.
    pub factory_fields: Vec<cma::decode::LabelledFactoryField>,
    /// Raw key/usage-mode byte from CEM 0xDD0A (mapping only partly known).
    pub key_pos: Option<u8>,
    /// CEM uptime counter, seconds (CEM 0xDD00).
    pub uptime_secs: Option<f32>,
    /// Odometer, km (DIM 0xDD01).
    pub odometer_km: Option<u32>,
    /// Odometer copies held by other ECUs as `(ECU name, km)`.
    pub tamper: Vec<(String, u32)>,
    /// Configured service interval, km (DIM 0xDCC5).
    pub service_interval_km: Option<u32>,
    /// Configured service interval, days (DIM 0xDCC6).
    pub service_interval_days: Option<u32>,
    /// Configured service interval, motor hours (DIM 0xDCC7).
    pub service_interval_hours: Option<u32>,
    /// Kilometres since the last service (DIM 0xD906).
    pub service_since_km: Option<u32>,
    /// Days since the last service (DIM 0xD906).
    pub service_since_days: Option<u32>,
    /// Motor hours since the last service (DIM 0xD906).
    pub service_since_hours: Option<u16>,
    /// Kilometre counter used toward the next service (DIM 0xD903).
    pub service_used_km: Option<u16>,
    /// Day counter used toward the next service (DIM 0xD903).
    pub service_used_days: Option<u16>,
    /// Motor-hour counter used toward the next service (DIM 0xD903).
    pub service_used_hours: Option<u16>,
    /// Trip computer values; `None` if nothing was read.
    pub trip: Option<TripComputer>,
    /// The car's clock (DIM).
    pub clock: Option<DimClock>,
    /// Part numbers and version strings for every ECU that answered.
    pub software: Vec<EcuSoftware>,
    /// GNSS status from the TCAM NMEA buffer (0xFD44).
    pub gnss: Option<GnssStatus>,
    /// Position from the TCAM (0xFD45). Location data.
    pub position: Option<GpsFix>,
    /// Learned consumption per 5 km/h speed band (VCU1).
    pub learned: Option<cma::consumption::LearnedConsumption>,
    /// Recorded usage of the drive units (lifetime histograms).
    pub drive_usage: Vec<cma::drive_usage::DriveUnitUsage>,
    /// Odometer copies from every ECU (0xDD01).
    pub odometer_check: Option<cma::odometer::OdometerCheck>,
    /// Factory option list (CEM 0xC010).
    pub build_options: Option<cma::build_options::BuildOptions>,
    /// Infotainment unit identity and update history.
    pub ihu: Option<cma::ihu::IhuInfo>,
    /// Telematics connectivity, identifiers and network details.
    pub tcam: Option<cma::tcam::TcamStatus>,
}

/// One DTC found by a scan, with whatever detail could be read for it.
pub struct DtcDetail {
    /// The DTC with its ECU, code, status and resolved description.
    pub resolved: ResolvedDtc,
    /// Decoded snapshot (freeze-frame) record, if read.
    pub snapshot: Option<DtcSnapshot>,
    /// Decoded extended-data record, if read.
    pub extended: Option<DtcExtended>,
    /// Raw snapshot bytes — large snapshots (like VCU1's battery dump)
    /// are preserved for detailed rendering.
    pub snapshot_raw: Option<Vec<u8>>,
}

/// Result of a DTC scan across all ECUs.
pub struct DtcData {
    /// Which ECUs were probed and whether each answered.
    pub probe_results: Vec<EcuProbeResult>,
    /// Every DTC found, with its detail.
    pub dtcs: Vec<DtcDetail>,
    /// Current CEM uptime in seconds, used to compute DTC ages.
    pub cem_uptime_secs: Option<f32>,
}

/// Result of a DID sweep on one ECU.
pub struct DidScanData {
    /// Short name of the swept ECU (or its hex address if unknown).
    pub ecu_name: String,
    /// Every DID that answered, with its raw response bytes.
    pub hits: Vec<(u16, Vec<u8>)>,
}

/// A request from the UI to the background worker.
pub enum Command {
    /// Look for vehicles on the network (DoIP discovery) and list them in
    /// [`AppState::discovered`]; doesn't connect.
    Discover,
    /// Connect to the car over DoIP.
    Connect {
        /// Gateway IP address, picked from the scan results or typed.
        ip: String,
        /// VIN from the scan, shown in the connection bar.
        vin: Option<String>,
    },
    /// Ask NetworkManager to give `iface` a link-local address (Linux).
    SetupLinkLocal {
        /// Wired interface name, e.g. `enp3s0`.
        iface: String,
    },
    /// Read the battery tab data.
    ReadBattery,
    /// Read the vehicle tab data.
    ReadVehicle,
    /// Guarded one-at-a-time software-version read (needs vehicle info read).
    ReadSoftware,
    /// Probe all ECUs and read their DTCs.
    ScanDtcs,
    /// Try every DID in `start..=end` on one ECU and keep the ones that answer.
    SweepDids {
        /// DoIP address of the ECU to sweep.
        ecu: u16,
        /// First DID to try.
        start: u16,
        /// Last DID to try (inclusive).
        end: u16,
    },
    /// Start polling the given live values.
    StartLive {
        /// Indices into `LIVE_PIDS` of the values to poll.
        selected: Vec<usize>,
    },
    /// Stop live polling.
    StopLive,
    /// Close the connection to the car.
    Disconnect,
}

// ── Live data types ──

// The live PID catalogue, decoders, and presets now live in `cma::live` so
// the FFI / native apps can share them. Re-exported here for the egui tabs.
pub use cma::live::{
    preset_all, preset_battery, preset_charging, preset_drivetrain, preset_heating, preset_thermal,
    LIVE_PIDS,
};

/// Latest, lowest and highest value seen for one live PID since polling started.
#[derive(Clone)]
pub struct LiveValue {
    /// Most recent decoded value.
    pub current: f64,
    /// Lowest value seen.
    pub min: f64,
    /// Highest value seen.
    pub max: f64,
}

/// Live polling state shown on the live tab.
pub struct LiveData {
    /// Values keyed by index into `LIVE_PIDS`.
    pub values: std::collections::HashMap<usize, LiveValue>,
    /// Polling rate, full read cycles per second.
    pub rate_hz: f32,
    /// True while polling is active.
    pub running: bool,
    /// Read cycles completed since polling started.
    pub cycle_count: u64,
}

/// Start the background worker thread.
///
/// The worker owns the car connection, runs each `Command` received on `rx`,
/// writes results into `state`, and asks `ctx` to repaint after updates.
pub fn spawn_worker(
    state: Arc<Mutex<AppState>>,
    rx: Receiver<Command>,
    ctx: egui::Context,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut conn: Option<Connection> = None;
        let mut live_active = false;
        let mut live_selected: Vec<usize> = Vec::new();
        // Batched reads for the live view: several DIDs per request, all
        // ECUs at once (5.4x faster in the 2026-11-21 speed test).
        let mut live_reader: Option<cma::fastread::BatchReader> = None;
        let mut live_start = std::time::Instant::now();
        let mut live_cycles = 0u64;

        loop {
            let cmd = if live_active {
                match rx.try_recv() {
                    Ok(cmd) => Some(cmd),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                }
            } else {
                match rx.recv() {
                    Ok(cmd) => Some(cmd),
                    Err(_) => break,
                }
            };

            if let Some(cmd) = cmd {
                if live_active && !matches!(cmd, Command::StopLive | Command::StartLive { .. }) {
                    live_active = false;
                    let mut s = state.lock().unwrap();
                    if let Some(ref mut live) = s.live {
                        live.running = false;
                    }
                }
                match cmd {
                    Command::Discover => {
                        {
                            let mut s = state.lock().unwrap();
                            s.discovering = true;
                            s.discovered = None;
                            s.stop_scan = false;
                        }
                        set_status(&state, &ctx, "Scanning the network…");
                        let found = discover_vehicles(&state, &ctx);
                        let stopped = std::mem::take(&mut state.lock().unwrap().stop_scan);
                        let status = match found.len() {
                            0 if stopped => "Scan stopped".to_string(),
                            0 => no_vehicle_found_message(),
                            1 => "Found 1 vehicle".to_string(),
                            n => format!("Found {n} vehicles"),
                        };
                        let mut s = state.lock().unwrap();
                        s.discovering = false;
                        s.discovered = Some(found);
                        s.status = status;
                        ctx.request_repaint();
                    }

                    Command::SetupLinkLocal { iface } => {
                        set_status(
                            &state,
                            &ctx,
                            &format!("Asking NetworkManager to set up {iface}…"),
                        );
                        let msg = match crate::linklocal::setup_with_network_manager(&iface) {
                            Ok(()) => {
                                // The address takes a few seconds (address conflict probing).
                                let deadline = Instant::now() + Duration::from_secs(15);
                                let mut ready = false;
                                while Instant::now() < deadline {
                                    if !matches!(
                                        crate::linklocal::cable_state(),
                                        crate::linklocal::CableState::NeedsAddress(ref n) if *n == iface
                                    ) {
                                        ready = true;
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_millis(500));
                                }
                                if ready {
                                    format!(
                                        "{iface} has a link-local address now; scan the network"
                                    )
                                } else {
                                    format!("Link-local requested on {iface}; no address yet, try scanning in a moment")
                                }
                            }
                            Err(e) => format!(
                                "Couldn't set up {iface}: {e}. Use the commands below instead."
                            ),
                        };
                        set_status(&state, &ctx, &msg);
                    }

                    Command::Connect { ip, vin } => {
                        let car_ip = match ip.trim().parse::<IpAddr>() {
                            Ok(a) => a,
                            Err(e) => {
                                set_status(&state, &ctx, &format!("Bad IP: {}", e));
                                continue;
                            }
                        };
                        state.lock().unwrap().vin = vin;

                        set_status(&state, &ctx, &format!("Connecting to {}...", car_ip));
                        // From the cable's own address, like the scan.
                        let local = match car_ip {
                            IpAddr::V4(v4) if v4.is_link_local() => {
                                Some(IpAddr::V4(scan_address())).filter(|l| !l.is_unspecified())
                            }
                            _ => None,
                        };
                        if let Some(local) = local {
                            log(&state, &ctx, &format!("connecting from {local}"));
                        }
                        match Connection::open_from(car_ip, local) {
                            Ok(unact) => match unact.activate_routing() {
                                Ok(mut c) => {
                                    c.start_keepalive();
                                    let abort = c.abort_handle().ok();
                                    conn = Some(c);
                                    let mut s = state.lock().unwrap();
                                    s.abort = abort;
                                    s.discovered = None;
                                    s.connected = true;
                                    s.status = "Connected".to_string();
                                    ctx.request_repaint();
                                }
                                Err(e) => {
                                    log(
                                        &state,
                                        &ctx,
                                        &format!("routing activation with {car_ip}: {e:?}"),
                                    );
                                    set_status(&state, &ctx, &format!("Routing: {}", e))
                                }
                            },
                            Err(e) => {
                                log(
                                    &state,
                                    &ctx,
                                    &format!("TCP connect to {car_ip}:13400: {e:?}"),
                                );
                                set_status(&state, &ctx, &format!("TCP: {}", e))
                            }
                        }
                    }

                    Command::ReadBattery => {
                        if let Some(ref mut c) = conn {
                            set_status(&state, &ctx, "Reading battery...");
                            let data = read_battery(c, &state, &ctx);
                            let mut s = state.lock().unwrap();
                            s.battery = Some(data);
                            s.scan_progress = None;
                            s.status = "Battery data loaded".to_string();
                            ctx.request_repaint();
                        }
                    }

                    Command::ReadSoftware => {
                        if state.lock().unwrap().vehicle.is_none() {
                            set_status(&state, &ctx, "Read vehicle info first");
                            continue;
                        }
                        if let Some(ref mut c) = conn {
                            set_status(&state, &ctx, "Finding ECUs (one at a time)...");
                            let addresses = cma::probe::present_addresses(c);
                            let guarded = cma::ident::read_software_guarded(
                                c,
                                &addresses,
                                |done, total, ecu| {
                                    let name = cma::ecu::lookup(ecu).map_or("?", |e| e.short_name);
                                    let mut s = state.lock().unwrap();
                                    s.scan_progress = Some((done as u32, total as u32));
                                    s.status = format!(
                                        "Reading software versions: {name} ({}/{total})…",
                                        done + 1
                                    );
                                    drop(s);
                                    ctx.request_repaint();
                                },
                            );
                            let aborted = guarded.aborted.clone();
                            {
                                let mut s = state.lock().unwrap();
                                s.scan_progress = None;
                                if let Some(ref mut v) = s.vehicle {
                                    v.software = guarded.software;
                                }
                                s.status = match &aborted {
                                None => format!("Software versions read from {} ECUs", guarded.ecus_done),
                                Some(why) => format!(
                                    "STOPPED after {} of {} ECUs: {why}. Disconnected so nothing more is sent; check the car.",
                                    guarded.ecus_done,
                                    addresses.len()
                                ),
                            };
                            }
                            // After a stop, drop the connection (and its keepalive)
                            // so the car gets no further requests at all.
                            if aborted.is_some() {
                                live_active = false;
                                if let Some(mut c) = conn.take() {
                                    c.stop_keepalive();
                                }
                                state.lock().unwrap().connected = false;
                            }
                            ctx.request_repaint();
                        }
                    }

                    Command::ReadVehicle => {
                        if let Some(ref mut c) = conn {
                            set_status(&state, &ctx, "Reading vehicle info...");
                            let (data, timing) = read_vehicle(c, &state, &ctx);
                            let mut s = state.lock().unwrap();
                            s.vehicle = Some(data);
                            s.scan_progress = None;
                            s.status = format!("Vehicle info loaded {timing}");
                            ctx.request_repaint();
                        }
                    }

                    Command::ScanDtcs => {
                        if let Some(ref mut c) = conn {
                            set_status(&state, &ctx, "Scanning DTCs...");
                            let data = scan_dtcs(c, &state, &ctx);
                            let mut s = state.lock().unwrap();
                            s.dtcs = Some(data);
                            s.scan_progress = None;
                            s.status = "DTC scan complete".to_string();
                            ctx.request_repaint();
                        }
                    }

                    Command::SweepDids { ecu, start, end } => {
                        if let Some(ref mut c) = conn {
                            let ecu_name = cma::lookup_ecu(ecu).map_or_else(
                                || format!("0x{:04X}", ecu),
                                |e| e.short_name.to_string(),
                            );
                            set_status(&state, &ctx, &format!("Scanning DIDs on {}...", ecu_name));
                            let range = (end as u32) - (start as u32) + 1;
                            let mut hits = Vec::new();
                            for did in start..=end {
                                let progress = (did as u32 - start as u32, range);
                                state.lock().unwrap().did_scan_progress = Some(progress);
                                ctx.request_repaint();

                                if let Ok(data) = read_data_by_identifier(c, ecu, did) {
                                    hits.push((did, data))
                                }
                            }
                            let mut s = state.lock().unwrap();
                            s.did_scan = Some(DidScanData {
                                ecu_name: ecu_name.clone(),
                                hits,
                            });
                            s.did_scan_progress = None;
                            s.status = format!("DID scan complete on {}", ecu_name);
                            ctx.request_repaint();
                        }
                    }

                    Command::StartLive { selected } => {
                        if conn.is_some() {
                            live_active = true;
                            live_reader = Some(cma::fastread::BatchReader::new(
                                selected
                                    .iter()
                                    .filter_map(|&i| LIVE_PIDS.get(i))
                                    .map(|p| (p.ecu, p.did)),
                            ));
                            live_selected = selected;
                            live_start = std::time::Instant::now();
                            live_cycles = 0;
                            let mut s = state.lock().unwrap();
                            s.live = Some(LiveData {
                                values: std::collections::HashMap::new(),
                                rate_hz: 0.0,
                                running: true,
                                cycle_count: 0,
                            });
                            s.status = "Live polling active".to_string();
                            ctx.request_repaint();
                        }
                    }

                    Command::StopLive => {
                        live_active = false;
                        let mut s = state.lock().unwrap();
                        if let Some(ref mut live) = s.live {
                            live.running = false;
                        }
                        s.status = "Live polling stopped".to_string();
                        ctx.request_repaint();
                    }

                    Command::Disconnect => {
                        live_active = false;
                        if let Some(mut c) = conn.take() {
                            c.stop_keepalive();
                        }
                        let mut s = state.lock().unwrap();
                        s.abort = None;
                        s.connected = false;
                        s.status = "Disconnected".to_string();
                        s.battery = None;
                        s.vehicle = None;
                        s.dtcs = None;
                        s.did_scan = None;
                        s.live = None;
                        ctx.request_repaint();
                    }
                }
            } // end if let Some(cmd)

            // Live polling cycle
            if live_active {
                if let (Some(c), Some(reader)) = (conn.as_mut(), live_reader.as_mut()) {
                    let values = reader.read(c);
                    for &pid_idx in &live_selected {
                        if pid_idx >= LIVE_PIDS.len() {
                            continue;
                        }
                        let pid = &LIVE_PIDS[pid_idx];
                        if let Some(data) = values.get(&(pid.ecu, pid.did)) {
                            if let Some(v) = (pid.decode)(data) {
                                let mut s = state.lock().unwrap();
                                if let Some(ref mut live) = s.live {
                                    let entry = live.values.entry(pid_idx).or_insert(LiveValue {
                                        current: v,
                                        min: v,
                                        max: v,
                                    });
                                    entry.current = v;
                                    if v < entry.min {
                                        entry.min = v;
                                    }
                                    if v > entry.max {
                                        entry.max = v;
                                    }
                                }
                            }
                        }
                    }
                    live_cycles += 1;
                    let elapsed = live_start.elapsed().as_secs_f32();
                    let rate = if elapsed > 0.1 {
                        live_cycles as f32 / elapsed
                    } else {
                        0.0
                    };
                    let mut s = state.lock().unwrap();
                    if let Some(ref mut live) = s.live {
                        live.rate_hz = rate;
                        live.cycle_count = live_cycles;
                    }
                    s.status = format!("Live · {:.1} Hz · {} cycles", rate, live_cycles);
                    ctx.request_repaint();
                }
            }
        } // end loop

        if let Some(mut c) = conn.take() {
            c.stop_keepalive();
        }
    })
}

/// Broadcast DoIP discovery and collect every vehicle that answers, one
/// entry per address. Retries until something answers or the window ends:
/// 60 s on macOS, where the first broadcast fails until the user allows
/// Local Network access (there's no API to wait for that grant), 10 s
/// elsewhere. Stops early when the UI sets [`AppState::stop_scan`]; each
/// attempt listens for 1.5 s (cars answer within milliseconds).
fn discover_vehicles(state: &Arc<Mutex<AppState>>, ctx: &egui::Context) -> Vec<FoundVehicle> {
    let window = if cfg!(target_os = "macos") { 60 } else { 10 };
    let deadline = Instant::now() + Duration::from_secs(window);
    let stopped = || state.lock().unwrap().stop_scan;
    let mut last_from = None;
    loop {
        if stopped() {
            return Vec::new();
        }
        // Looked up each round: the address can arrive during the scan.
        let from = scan_address();
        if last_from != Some(from) {
            log(state, ctx, &format!("broadcasting from {from}"));
            last_from = Some(from);
        }
        match discovery::probe(from, Duration::from_millis(1500)) {
            Ok(v) if !v.is_empty() => {
                for found in &v {
                    log(state, ctx, &format!("answer from {}", found.ip));
                }
                return unique_vehicles(&v);
            }
            Ok(_) => set_status(state, ctx, "Scanning the network…"),
            Err(e) => {
                log(state, ctx, &format!("probe from {from}: {e:?}"));
                if cfg!(target_os = "macos") {
                    set_status(state, ctx, "Waiting for Local Network permission…")
                } else {
                    set_status(state, ctx, &format!("Scanning the network… ({e})"))
                }
            }
        }
        if Instant::now() >= deadline {
            return Vec::new();
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The address to broadcast from: the link-local address of the wired port
/// the cable check found ready, else the best link-local address on any
/// interface, else all interfaces. Other interfaces can have link-local
/// addresses too (a stopped VPN adapter on Windows), so the cable's own
/// port comes first.
fn scan_address() -> Ipv4Addr {
    match crate::linklocal::cable_state() {
        crate::linklocal::CableState::Ready { address, .. } => address,
        _ => discovery::find_doip_interface().unwrap_or(Ipv4Addr::UNSPECIFIED),
    }
}

/// One [`FoundVehicle`] per address, in the order they answered.
fn unique_vehicles(found: &[discovery::DiscoveredVehicle]) -> Vec<FoundVehicle> {
    let mut out: Vec<FoundVehicle> = Vec::new();
    for v in found {
        if !out.iter().any(|o| o.ip == v.ip) {
            out.push(FoundVehicle {
                ip: v.ip,
                vin: v.vin_str().map(str::to_string),
            });
        }
    }
    out
}

/// Status line after a scan that found nothing, naming the likely cause.
fn no_vehicle_found_message() -> String {
    use crate::linklocal::CableState;
    match crate::linklocal::cable_state() {
        CableState::NeedsAddress(name) => {
            return format!("No vehicle found: {name} has no 169.254.x.x address (see below)")
        }
        CableState::Waiting(label) => {
            return format!(
                "No vehicle found: {label} has no 169.254.x.x address yet; \
                 the system assigns one within a minute, then scan again"
            )
        }
        CableState::FixedAddress(label) => {
            return format!("No vehicle found: {label} has a fixed IP address (see below)")
        }
        CableState::NotSetUp(label) => {
            return format!(
                "No vehicle found: {label} isn't set up in the network settings (see below)"
            )
        }
        CableState::NoAdapter => {
            return "No vehicle found: no wired Ethernet port (plug in the Ethernet adapter)"
                .to_string()
        }
        CableState::OtherNetwork(names) => {
            return format!(
                "No vehicle found: {} is connected to another network",
                names[0]
            )
        }
        CableState::NoLink(names) => {
            return format!(
                "No vehicle found: {} has no link (cable not in the car, or the car isn't awake)",
                names[0]
            )
        }
        CableState::Fine | CableState::Ready { .. } => {}
    }
    if cfg!(target_os = "macos") {
        "No vehicle found (check the cable, accessory mode and Local Network permission)"
            .to_string()
    } else {
        "No vehicle found (check the cable and that the car is in accessory mode)".to_string()
    }
}

fn set_status(state: &Arc<Mutex<AppState>>, ctx: &egui::Context, msg: &str) {
    {
        let mut s = state.lock().unwrap();
        if s.status != msg {
            push_log(&mut s.log, msg);
        }
        s.status = msg.to_string();
    }
    ctx.request_repaint();
}

/// Lines kept in [`AppState::log`].
pub const LOG_LINES: usize = 200;

/// Add a line to the log (not the status line), e.g. a raw error.
fn log(state: &Arc<Mutex<AppState>>, ctx: &egui::Context, msg: &str) {
    push_log(&mut state.lock().unwrap().log, msg);
    ctx.request_repaint();
}

/// Append `msg` with the time since the app started, dropping the oldest
/// line past [`LOG_LINES`] and skipping a repeat of the last message.
pub fn push_log(log: &mut Vec<String>, msg: &str) {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(Instant::now).elapsed().as_secs_f64();
    let last_msg = log
        .last()
        .and_then(|l| l.trim_start().split_once("  "))
        .map(|(_, m)| m);
    if last_msg == Some(msg) {
        return;
    }
    log.push(format!("{t:8.3}  {msg}"));
    if log.len() > LOG_LINES {
        log.remove(0);
    }
}

fn read_battery(
    conn: &mut Connection,
    state: &Arc<Mutex<AppState>>,
    ctx: &egui::Context,
) -> BatteryData {
    let total = 37u32; // approximate step count
    let mut step = 0u32;
    let progress = |s: &Arc<Mutex<AppState>>, c: &egui::Context, st: &mut u32| {
        *st += 1;
        s.lock().unwrap().scan_progress = Some((*st, total));
        c.request_repaint();
    };

    let read_u16_becm = |conn: &mut Connection, did: u16| -> Option<u16> {
        read_data_by_identifier(conn, BECM, did).ok().and_then(|d| {
            if d.len() >= 2 {
                Some(u16::from_be_bytes([d[0], d[1]]))
            } else {
                None
            }
        })
    };

    let pack_voltage = read_u16_becm(conn, 0x4803).map(|v| v as f32);
    progress(state, ctx, &mut step);
    let pack_current = read_data_by_identifier(conn, BECM, 0x4802)
        .ok()
        .and_then(|d| {
            if d.len() >= 2 {
                Some(i16::from_be_bytes([d[0], d[1]]) as f32 * 0.1)
            } else {
                None
            }
        });
    progress(state, ctx, &mut step);
    let soc = read_u16_becm(conn, 0x4A89).map(|raw| raw as f32 / 14.75);
    progress(state, ctx, &mut step);
    let soh = read_data_by_identifier(conn, BECM, 0x496D)
        .ok()
        .and_then(|d| decode::decode_hvsoh(&d).ok());
    progress(state, ctx, &mut step);
    let capacity_remaining_kwh = None;
    let capacity_total_kwh = None;
    // Charging sessions live on the OBC (0xEE20 AC, 0xEE24 DC); the
    // community catalog's 0x450F/0x4510 return NRC 0x31 on 2022 CMA.
    let charge = Some(cma::charging::read_charge_stats(conn))
        .filter(|c| *c != cma::charging::ChargeStats::default());
    let coolant_in_c = read_u16_becm(conn, 0x4804).map(|v| (v as f32 * 0.1) as i8);
    progress(state, ctx, &mut step);
    let coolant_out_c = read_u16_becm(conn, 0x4990).map(|v| (v as f32 * 0.1) as i8);
    progress(state, ctx, &mut step);

    // Module temperature sensors: 27 DIDs x 2 sensors. (0x480E, once
    // tried for this, is not temperatures.) A failed
    // read keeps its slot as [None, None] so the pairs stay in DID order.
    // Batched: the 4-byte length is known, so 27 DIDs take 4 requests.
    let temp_values = decode::MODULE_TEMP_DIDS
        .iter()
        .fold(
            cma::fastread::BatchReader::new(decode::MODULE_TEMP_DIDS.map(|d| (BECM, d))),
            |r, &d| r.with_len(BECM, d, 4),
        )
        .read(conn);
    let mut temps = PackModuleTemps::default();
    for did in decode::MODULE_TEMP_DIDS {
        let pair = temp_values
            .get(&(BECM, did))
            .and_then(|d| decode::decode_module_temps(d).ok())
            .unwrap_or([None, None]);
        temps.pairs.push(pair);
    }
    progress(state, ctx, &mut step);
    let module_temps = (temps.count() > 0).then_some(temps);
    let to_i8 = |t: f32| t.round().clamp(i8::MIN as f32, i8::MAX as f32) as i8;
    let temp_min_c = module_temps.as_ref().and_then(|t| t.min()).map(to_i8);
    let temp_max_c = module_temps.as_ref().and_then(|t| t.max()).map(to_i8);
    let temp_avg_c = module_temps.as_ref().and_then(|t| t.mean()).map(to_i8);

    // CEM 12V values in one batched read (two of them share the composite
    // 0xEDC1, so it is read once for both).
    let cem_12v = cma::fastread::BatchReader::new([
        (CEM, 0x4028),
        (CEM, 0x4025),
        (CEM, 0x414B),
        (CEM, 0x40D7),
    ])
    .read(conn);
    let cem = |did: u16| cem_12v.get(&(CEM, did));
    let aux_charge = cem(0x4028).and_then(|d| decode::decode_accucharge(d).ok());
    let quiescent_ma = cem(0x4025).and_then(|d| decode::decode_quiescent_avg_ma(d).ok());

    // Per-module cell voltages (positional), then the per-cell series,
    // checked against each other so another pack layout can't produce
    // wrong per-cell numbers.
    let module_read = cma::battery::read_module_voltages(conn);
    progress(state, ctx, &mut step);
    let (cells, cell_layout) = cma::battery::read_cells(conn, module_read.module_cells());
    progress(state, ctx, &mut step);
    let pack = (module_read.pack.read_count() > 0).then_some(module_read.pack);

    // Cell min/mean/max from the 0.1 mV series when it was read.
    let fine_stats = cells.voltages_mv.as_deref().and_then(CellStats::of);
    let to_mv = |v: f32| v.round() as u16;
    let cell_max_mv = fine_stats
        .map(|s| to_mv(s.max))
        .or_else(|| read_u16_becm(conn, 0xD928));
    let cell_min_mv = fine_stats.map(|s| to_mv(s.min));
    let cell_avg_mv = fine_stats.map(|s| to_mv(s.mean));
    let cell_delta_mv = fine_stats.map(|s| to_mv(s.spread()));

    let temp_hist = cem(0x414B).and_then(|d| decode::decode_temperature_histogram(d).ok());
    let quiescent_hist = cem(0x40D7).and_then(|d| decode::decode_quiescent_histogram(d).ok());

    // Pack temperature from BECM 0x4980: 3 × u16, Kelvin × 100
    let pack_temp_c = read_data_by_identifier(conn, BECM, 0x4980)
        .ok()
        .and_then(|d| {
            if d.len() >= 2 {
                let raw = u16::from_be_bytes([d[0], d[1]]);
                Some(raw as f32 / 100.0 - 273.15)
            } else {
                None
            }
        });

    BatteryData {
        soh,
        soc,
        pack_voltage,
        pack_current,
        cell_max_mv,
        cell_min_mv,
        cell_avg_mv,
        cell_delta_mv,
        temp_max_c,
        temp_min_c,
        temp_avg_c,
        capacity_remaining_kwh,
        capacity_total_kwh,
        charge,
        coolant_in_c,
        coolant_out_c,
        module_count: pack.as_ref().map(|p| p.modules.len() as u8),
        // 12 physical cells per module (4 groups × 3 in parallel) is only
        // known for the verified 108-group pack.
        cells_per_module: cell_layout.is_verified_108().then_some(12u8),
        module_temps,
        cells,
        cell_layout,
        aux_charge,
        quiescent_ma,
        pack,
        temp_hist,
        quiescent_hist,
        pack_temp_c,
    }
}

/// Steps of [`read_vehicle`], for the progress bar.
const VEHICLE_STEPS: [&str; 13] = [
    "identity",
    "service intervals",
    "trip computer",
    "clock",
    "learned consumption",
    "drive units",
    "finding ECUs",
    "odometer copies",
    "GNSS",
    "software versions (skipped)",
    "factory options",
    "infotainment unit",
    "telematics",
];

/// Progress of a multi-step read: shows "Reading vehicle info: `<step>`"
/// with a bar, and times each step so the slowest can be reported.
struct StepProgress<'a> {
    state: &'a Arc<Mutex<AppState>>,
    ctx: &'a egui::Context,
    started: std::time::Instant,
    step_started: std::time::Instant,
    current: Option<&'static str>,
    done: u32,
    times: Vec<(&'static str, f32)>,
}

impl<'a> StepProgress<'a> {
    fn new(state: &'a Arc<Mutex<AppState>>, ctx: &'a egui::Context) -> Self {
        let now = std::time::Instant::now();
        StepProgress {
            state,
            ctx,
            started: now,
            step_started: now,
            current: None,
            done: 0,
            times: Vec::new(),
        }
    }

    /// Finish the previous step (if any) and start `name`.
    fn step(&mut self, name: &'static str) {
        self.finish_current();
        self.current = Some(name);
        let mut s = self.state.lock().unwrap();
        s.status = format!("Reading vehicle info: {name}…");
        s.scan_progress = Some((self.done, VEHICLE_STEPS.len() as u32));
        drop(s);
        self.ctx.request_repaint();
    }

    fn finish_current(&mut self) {
        if let Some(prev) = self.current.take() {
            self.times
                .push((prev, self.step_started.elapsed().as_secs_f32()));
            self.done += 1;
        }
        self.step_started = std::time::Instant::now();
    }

    /// "in 14.2 s (slowest: software versions 6.1 s)".
    fn summary(mut self) -> String {
        self.finish_current();
        let total = self.started.elapsed().as_secs_f32();
        match self.times.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
            Some((name, t)) => format!("in {total:.1} s (slowest: {name} {t:.1} s)"),
            None => format!("in {total:.1} s"),
        }
    }
}

fn read_vehicle(
    conn: &mut Connection,
    state: &Arc<Mutex<AppState>>,
    ctx: &egui::Context,
) -> (VehicleData, String) {
    let mut progress = StepProgress::new(state, ctx);
    progress.step(VEHICLE_STEPS[0]);
    let vin = read_data_by_identifier(conn, CEM, 0xF190)
        .ok()
        .map(|d| String::from_utf8_lossy(&d).to_string());

    let factory_fields = read_data_by_identifier(conn, CEM, 0xF114)
        .ok()
        .and_then(|d| decode::decode_factory_record(&d).ok())
        .map(|r| r.fields())
        .unwrap_or_default();

    let key_pos = read_data_by_identifier(conn, CEM, 0xDD0A)
        .ok()
        .and_then(|d| decode::decode_keypos_raw(&d).ok());

    let uptime_secs = read_data_by_identifier(conn, CEM, 0xDD00)
        .ok()
        .and_then(|d| decode::decode_time_seconds(&d).ok());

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
        if let Ok(data) = read_data_by_identifier(conn, *ecu, *did) {
            if let Ok(km) = decode::decode_tamper_km(&data) {
                tamper.push((name.to_string(), km));
            }
        }
    }

    progress.step(VEHICLE_STEPS[1]);
    let service_interval_km = read_data_by_identifier(conn, DIM, 0xDCC5)
        .ok()
        .and_then(|d| decode::decode_km_service_interval(&d).ok());
    let service_interval_days = read_data_by_identifier(conn, DIM, 0xDCC6)
        .ok()
        .and_then(|d| decode::decode_days_service_interval(&d).ok());
    let service_interval_hours = read_data_by_identifier(conn, DIM, 0xDCC7)
        .ok()
        .and_then(|d| decode::decode_motor_hours_service_interval(&d).ok());

    let (service_since_km, service_since_days, service_since_hours) =
        read_data_by_identifier(conn, DIM, 0xD906)
            .ok()
            .and_then(|d| decode::decode_service_since(&d).ok())
            .map(|s| (Some(s.km), Some(s.days()), Some(s.motor_hours)))
            .unwrap_or((None, None, None));

    let (service_used_km, service_used_days, service_used_hours) =
        read_data_by_identifier(conn, DIM, 0xD903)
            .ok()
            .and_then(|d| decode::decode_service_used(&d).ok())
            .map(|u| (Some(u.km), Some(u.days), Some(u.motor_hours)))
            .unwrap_or((None, None, None));

    progress.step(VEHICLE_STEPS[2]);
    let trip = Some(read_trip_computer(conn)).filter(|t| *t != TripComputer::default());
    progress.step(VEHICLE_STEPS[3]);
    let clock = read_dim_clock(conn);
    progress.step(VEHICLE_STEPS[4]);
    let learned = cma::consumption::read_learned_consumption(conn);
    progress.step(VEHICLE_STEPS[5]);
    let drive_usage = cma::drive_usage::read_drive_usage(conn);
    // Only ECUs that answer a one-at-a-time probe, so nothing is sent to
    // addresses that aren't there.
    progress.step(VEHICLE_STEPS[6]);
    let addresses = cma::probe::present_addresses(conn);
    progress.step(VEHICLE_STEPS[7]);
    let odometer_check =
        Some(cma::odometer::read_odometers(conn, &addresses)).filter(|c| !c.readings.is_empty());
    progress.step(VEHICLE_STEPS[8]);
    let gnss = cma::gnss::read_gnss(conn);
    let position = cma::gnss::read_position(conn);
    // All registry ECUs in parallel; ECUs that don't answer are left out.
    // Software versions are not read here; they have their own guarded,
    // one-at-a-time read (`polestar-diag software`).
    progress.step(VEHICLE_STEPS[9]);
    let software: Vec<EcuSoftware> = Vec::new();
    progress.step(VEHICLE_STEPS[10]);
    let build_options = cma::build_options::read_build_options(conn);
    progress.step(VEHICLE_STEPS[11]);
    let ihu = cma::ihu::read_ihu(conn);
    progress.step(VEHICLE_STEPS[12]);
    let tcam = cma::tcam::read_tcam(conn);
    let timing = progress.summary();

    (
        VehicleData {
            vin,
            factory_fields,
            key_pos,
            uptime_secs,
            odometer_km,
            tamper,
            service_interval_km,
            service_interval_days,
            service_interval_hours,
            service_since_km,
            service_since_days,
            service_since_hours,
            service_used_km,
            service_used_days,
            service_used_hours,
            trip,
            clock,
            software,
            gnss,
            position,
            learned,
            drive_usage,
            odometer_check,
            build_options,
            ihu,
            tcam,
        },
        timing,
    )
}

fn scan_dtcs(conn: &mut Connection, state: &Arc<Mutex<AppState>>, ctx: &egui::Context) -> DtcData {
    let cem_uptime_secs = read_data_by_identifier(conn, CEM, 0xDD00)
        .ok()
        .and_then(|d| decode::decode_time_seconds(&d).ok());

    let total_ecus = cma::ecu::ECUS.len() as u32;
    let mut probe_count = 0u32;
    let mut probe_results = Vec::new();
    probe_each(conn, |r| {
        probe_count += 1;
        state.lock().unwrap().scan_progress = Some((probe_count, total_ecus));
        ctx.request_repaint();
        probe_results.push(r);
    });

    let mut dtcs = Vec::new();
    for r in probe_results
        .iter()
        .filter(|r| r.present && r.ecu.supports_dtc)
    {
        if let Ok(reports) = read_dtc_by_status_mask(conn, r.ecu.address, 0x20) {
            for d in reports {
                let resolved = resolve(d.raw, d.status, Some(r.ecu));

                let snapshot_raw = read_dtc_snapshot(conn, r.ecu.address, d.raw, 0xFF).ok();
                let snapshot = snapshot_raw
                    .as_ref()
                    .and_then(|data| decode::decode_dtc_snapshot(data).ok());

                let extended = read_dtc_extended_data(conn, r.ecu.address, d.raw, 0xFF)
                    .ok()
                    .and_then(|data| decode::decode_dtc_extended(&data).ok());

                let large_snapshot = snapshot_raw.as_ref().filter(|d| d.len() > 100).cloned();

                dtcs.push(DtcDetail {
                    resolved,
                    snapshot,
                    extended,
                    snapshot_raw: large_snapshot,
                });
            }
        }
    }

    DtcData {
        probe_results,
        dtcs,
        cem_uptime_secs,
    }
}

use eframe::egui;

/// Demo software versions (invented part numbers), as the guarded read would
/// return them.
pub fn demo_software() -> Vec<EcuSoftware> {
    cma::demo::software()
}

/// Synthetic state with made-up sample data, used by `--demo` to show the UI
/// without a car. The values come from [`cma::demo`], shared with the mobile
/// apps' demo mode.
pub fn demo_state() -> AppState {
    use cma::demo;
    let pack = demo::pack();
    let module_temps = demo::module_temps();
    let to_i8 = |t: f32| t.round() as i8;

    let battery = BatteryData {
        soh: Some(91.14),
        soc: Some(37.0),
        pack_voltage: Some(392.5),
        pack_current: Some(0.3),
        cell_max_mv: Some(3637),
        cell_min_mv: Some(3629),
        cell_avg_mv: Some(3634),
        cell_delta_mv: Some(8),
        temp_max_c: module_temps.max().map(to_i8),
        temp_min_c: module_temps.min().map(to_i8),
        temp_avg_c: module_temps.mean().map(to_i8),
        capacity_remaining_kwh: Some(49.4),
        capacity_total_kwh: Some(71.1),
        charge: Some(demo::charge()),
        coolant_in_c: Some(20),
        coolant_out_c: Some(19),
        module_count: Some(pack.modules.len() as u8),
        cells_per_module: Some(12),
        module_temps: Some(module_temps),
        cells: demo::cells(),
        cell_layout: CellLayout::Cells(decode::CELL_COUNT),
        aux_charge: Some(79.9),
        quiescent_ma: Some(47.8),
        pack: Some(pack),
        temp_hist: Some(demo::temp_histogram()),
        quiescent_hist: Some(demo::quiescent_histogram()),
        pack_temp_c: Some(26.85),
    };

    let km = demo::ODOMETER_KM;
    let vehicle = VehicleData {
        vin: Some(demo::VIN.to_string()),
        factory_fields: demo::factory_fields(),
        key_pos: Some(0x02),
        uptime_secs: Some(138_565_085.8),
        odometer_km: Some(km),
        tamper: ["DIM", "CEM", "SRS", "BCM2"]
            .iter()
            .map(|n| (n.to_string(), km))
            .collect(),
        service_interval_km: Some(30_000),
        service_interval_days: Some(720),
        service_interval_hours: Some(1300),
        service_since_km: Some(52897),
        service_since_days: Some(1585),
        service_since_hours: Some(1131),
        service_used_km: Some(1272),
        service_used_days: Some(17),
        service_used_hours: Some(19),
        trip: Some(demo::trip()),
        clock: Some(demo::clock()),
        // Empty until "Read software versions" (like the real car); the
        // demo command handler fills it with demo_software().
        software: Vec::new(),
        gnss: Some(demo::gnss()),
        position: None,
        odometer_check: Some(demo::odometer_check()),
        build_options: demo::build_options(),
        ihu: Some(demo::ihu()),
        tcam: Some(demo::tcam()),
        drive_usage: demo::drive_usage(),
        learned: demo::learned(),
    };

    let dtc_entries: &[(u16, [u8; 3], u8)] = &[
        (0x1002, [0xD0, 0x5E, 0x00], 0x68),
        (0x1401, [0xEC, 0x72, 0x92], 0x6C),
        (0x1431, [0x50, 0xC0, 0x54], 0x2F),
        (0x1602, [0x12, 0xA2, 0x68], 0x64),
        (0x1616, [0xEC, 0x36, 0x81], 0x20),
        (0x1801, [0xED, 0x6B, 0x83], 0x28),
        (0x1A01, [0x97, 0x1D, 0x57], 0x2F),
        (0x1A11, [0x95, 0x73, 0x15], 0x2F),
    ];
    let mut dtcs = Vec::new();
    for &(addr, raw, status) in dtc_entries {
        let ecu = cma::lookup_ecu(addr);
        let resolved = resolve(raw, status, ecu);
        dtcs.push(DtcDetail {
            resolved,
            snapshot_raw: None,
            snapshot: Some(decode::DtcSnapshot {
                uptime_secs: Some(113_148_031.3),
                odometer_km: Some(42660),
                supply_voltage: Some(13.25),
                key_pos: Some(0x01),
                num_dids: 5,
                raw_len: 27,
            }),
            extended: Some(decode::DtcExtended {
                occurrence_count: Some(5),
                aging_count: Some(80),
                failed_since_clear: Some(2),
                first_occurrence_secs: Some(113_124_350.7),
                last_occurrence_secs: Some(134_500_474.3),
                priority: Some(0x84),
            }),
        });
    }

    let mut probe_results = Vec::new();
    for ecu in cma::ecu::ECUS {
        let absent = ecu.address == 0x1B31;
        probe_results.push(EcuProbeResult {
            ecu,
            present: !absent,
            identification: None,
            raw_response: None,
            failure: if absent {
                Some(cma::probe::ProbeFailure::NoResponse)
            } else {
                None
            },
        });
    }

    let dtc_data = DtcData {
        probe_results,
        dtcs,
        cem_uptime_secs: Some(138_565_085.8),
    };

    let did_scan = DidScanData {
        ecu_name: "BECM".to_string(),
        hits: vec![
            (0x4907, vec![0x6A, 0x0E, 0x36]),
            (0x4908, vec![0x2A, 0x0E, 0x30]),
            (0x491A, vec![0xCB]),
            (0x4921, vec![0x05, 0x1B]),
            (0x4922, vec![0x04, 0xFD]),
            (0x4923, vec![0x08, 0x84]),
            (0x4924, vec![0x05, 0x0B]),
            (0x4930, vec![0x00, 0x38]),
            (0x4947, vec![0x37, 0xF9]),
            (0x496D, vec![0x00, 0x00, 0x23, 0x9A]),
            (0x496F, vec![0x00]),
            (0x4972, vec![0x00, 0x0A]),
            (0x4973, vec![0x27, 0x10]),
            (0x4980, vec![0x75, 0x30, 0x75, 0x30, 0x75, 0x30]),
            (
                0x4982,
                vec![
                    0x46, 0xB9, 0x46, 0x6D, 0x47, 0x5B, 0x47, 0x33, 0x46, 0xE7, 0x46, 0xDA, 0x47,
                    0x01, 0x47, 0x17, 0x47, 0x37, 0x46, 0xC2, 0x46, 0xB9, 0x46, 0x6D,
                ],
            ),
            (0x4996, vec![0x03, 0x84, 0x03, 0x83]),
            (0x4997, vec![0x03, 0x84, 0x03, 0x85]),
            (0x49A0, vec![0x09, 0xE7, 0x09, 0x99]),
            (0x49F8, vec![0x22, 0xEC]),
            (0x49FA, vec![0x01]),
        ],
    };

    AppState {
        status: "Demo mode".to_string(),
        connected: true,
        vin: Some("LPSVSEDEXXXXXXXXX".to_string()),
        battery: Some(battery),
        vehicle: Some(vehicle),
        dtcs: Some(dtc_data),
        did_scan: Some(did_scan),
        did_scan_progress: None,
        scan_progress: None,
        live: None,
        abort: None,
        discovered: None,
        discovering: false,
        stop_scan: false,
        log: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn announced(last: u8, vin: &[u8; 17]) -> discovery::DiscoveredVehicle {
        discovery::DiscoveredVehicle {
            ip: IpAddr::V4(Ipv4Addr::new(169, 254, 4, last)),
            vin: *vin,
            logical_address: 0x1021,
            eid: [0; 6],
        }
    }

    #[test]
    fn log_skips_repeats_and_keeps_the_newest_lines() {
        let mut log = Vec::new();
        push_log(&mut log, "Scanning the network…");
        push_log(&mut log, "Scanning the network…");
        push_log(&mut log, "TCP connect to 169.254.1.2:13400: timed out");
        assert_eq!(log.len(), 2);
        assert!(log[1].ends_with("  TCP connect to 169.254.1.2:13400: timed out"));
        for i in 0..LOG_LINES + 5 {
            push_log(&mut log, &format!("line {i}"));
        }
        assert_eq!(log.len(), LOG_LINES);
        assert!(log
            .last()
            .unwrap()
            .ends_with(&format!("line {}", LOG_LINES + 4)));
    }

    #[test]
    fn scan_results_list_each_address_once() {
        let a = announced(10, b"LPSVSEDEXXXXXXXXX");
        let b = announced(11, &[0xFF; 17]);
        let found = unique_vehicles(&[a.clone(), b, a]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].vin.as_deref(), Some("LPSVSEDEXXXXXXXXX"));
        assert_eq!(found[1].vin, None);
    }
}
