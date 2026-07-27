use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cma::decode::{self, DtcExtended, DtcSnapshot, PackCellVoltages, TemperatureHistogram, QuiescentHistogram};
use cma::lookup::{resolve, ResolvedDtc};
use cma::probe::{probe_each, EcuProbeResult};
use transport::connection::Connection;
use transport::discovery;
use transport::uds::{
    read_data_by_identifier, read_dtc_by_status_mask, read_dtc_extended_data, read_dtc_snapshot,
};

const BECM: u16 = 0x1635;
const CEM: u16 = 0x1A01;
const DIM: u16 = 0x1801;

#[derive(Default)]
pub struct AppState {
    pub status: String,
    pub connected: bool,
    pub vin: Option<String>,

    pub battery: Option<BatteryData>,
    pub vehicle: Option<VehicleData>,
    pub dtcs: Option<DtcData>,
    pub did_scan: Option<DidScanData>,
    pub did_scan_progress: Option<(u32, u32)>,
    pub scan_progress: Option<(u32, u32)>,
    pub live: Option<LiveData>,
}

/// Per-module temperature readings (4 NTC sensors per module).
#[derive(Debug, Clone)]
pub struct ModuleTemps {
    pub temps: Vec<[f32; 4]>,
}

pub struct BatteryData {
    pub soh: Option<f32>,
    pub soc: Option<f32>,
    pub pack_voltage: Option<f32>,
    pub pack_current: Option<f32>,
    pub cell_max_mv: Option<u16>,
    pub cell_min_mv: Option<u16>,
    pub cell_avg_mv: Option<u16>,
    pub cell_delta_mv: Option<u16>,
    pub temp_max_c: Option<i8>,
    pub temp_min_c: Option<i8>,
    pub temp_avg_c: Option<i8>,
    pub capacity_remaining_kwh: Option<f32>,
    pub capacity_total_kwh: Option<f32>,
    pub charge_count: Option<u32>,
    pub dc_charge_count: Option<u16>,
    pub coolant_in_c: Option<i8>,
    pub coolant_out_c: Option<i8>,
    pub module_count: Option<u8>,
    pub cells_per_module: Option<u8>,
    pub module_temps: Option<ModuleTemps>,
    pub aux_charge: Option<f32>,
    pub quiescent_ma: Option<f32>,
    pub pack: Option<PackCellVoltages>,
    pub temp_hist: Option<TemperatureHistogram>,
    pub quiescent_hist: Option<QuiescentHistogram>,
    pub pack_temp_c: Option<f32>,
}

pub struct VehicleData {
    pub vin: Option<String>,
    pub factory_lines: Vec<String>,
    pub key_pos: Option<u8>,
    pub uptime_secs: Option<f32>,
    pub odometer_km: Option<u32>,
    pub tamper: Vec<(String, u32)>,
    pub service_interval_km: Option<u32>,
    pub service_interval_days: Option<u32>,
    pub service_interval_hours: Option<u32>,
    pub service_since_km: Option<u32>,
    pub service_since_days: Option<u32>,
    pub service_since_hours: Option<u16>,
    pub service_used_km: Option<u16>,
    pub service_used_days: Option<u16>,
    pub service_used_hours: Option<u16>,
}

pub struct DtcDetail {
    pub resolved: ResolvedDtc,
    pub ecu_address: u16,
    pub snapshot: Option<DtcSnapshot>,
    pub extended: Option<DtcExtended>,
    /// Raw snapshot bytes — large snapshots (like VCU1's battery dump)
    /// are preserved for detailed rendering.
    pub snapshot_raw: Option<Vec<u8>>,
}

pub struct DtcData {
    pub probe_results: Vec<EcuProbeResult>,
    pub dtcs: Vec<DtcDetail>,
    /// Current CEM uptime in seconds, used to compute DTC ages.
    pub cem_uptime_secs: Option<f32>,
}

pub struct DidScanData {
    pub ecu_name: String,
    pub hits: Vec<(u16, Vec<u8>)>,
}

pub enum Command {
    Connect { ip: Option<String> },
    ReadBattery,
    ReadVehicle,
    ScanDtcs,
    SweepDids { ecu: u16, start: u16, end: u16 },
    StartLive { selected: Vec<usize> },
    StopLive,
    Disconnect,
}

// ── Live data types ──

// The live PID catalogue, decoders, and presets now live in `cma::live` so
// the FFI / native apps can share them. Re-exported here for the egui tabs.
pub use cma::live::{
    preset_all, preset_battery, preset_drivetrain, preset_thermal, LivePid, LIVE_PIDS,
};

#[derive(Clone)]
pub struct LiveValue {
    pub current: f64,
    pub min: f64,
    pub max: f64,
}

pub struct LiveData {
    pub values: std::collections::HashMap<usize, LiveValue>,
    pub rate_hz: f32,
    pub running: bool,
    pub cycle_count: u64,
}


pub fn spawn_worker(
    state: Arc<Mutex<AppState>>,
    rx: Receiver<Command>,
    ctx: egui::Context,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut conn: Option<Connection> = None;
        let mut live_active = false;
        let mut live_selected: Vec<usize> = Vec::new();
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
                Command::Connect { ip } => {
                    set_status(&state, &ctx, "Discovering...");
                    let car_ip = match ip {
                        Some(s) => match s.parse::<IpAddr>() {
                            Ok(a) => a,
                            Err(e) => {
                                set_status(&state, &ctx, &format!("Bad IP: {}", e));
                                continue;
                            }
                        },
                        None => {
                            let bind = discovery::find_doip_interface()
                                .unwrap_or(Ipv4Addr::UNSPECIFIED);
                            // On macOS the first discovery trips the Local Network
                            // permission prompt, and the broadcast fails until the
                            // user clicks Allow. There's no API to await that grant,
                            // so retry within a window instead of erroring out
                            // immediately — once permission lands a retry succeeds.
                            let deadline = Instant::now() + Duration::from_secs(60);
                            let mut found: Option<(IpAddr, Option<String>)> = None;
                            loop {
                                match discovery::probe(bind, Duration::from_secs(3)) {
                                    Ok(v) if !v.is_empty() => {
                                        found = Some((
                                            v[0].ip,
                                            v[0].vin_str().map(|s| s.to_string()),
                                        ));
                                        break;
                                    }
                                    Ok(_) => set_status(
                                        &state,
                                        &ctx,
                                        "Discovering… (allow Local Network access if prompted)",
                                    ),
                                    Err(_) => set_status(
                                        &state,
                                        &ctx,
                                        "Waiting for Local Network permission…",
                                    ),
                                }
                                if Instant::now() >= deadline {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(500));
                            }
                            match found {
                                Some((ip, vin)) => {
                                    if let Some(vin) = vin {
                                        state.lock().unwrap().vin = Some(vin);
                                    }
                                    ip
                                }
                                None => {
                                    set_status(
                                        &state,
                                        &ctx,
                                        "No vehicle found (check cable and Local Network permission)",
                                    );
                                    continue;
                                }
                            }
                        }
                    };

                    set_status(&state, &ctx, &format!("Connecting to {}...", car_ip));
                    match Connection::open(car_ip) {
                        Ok(unact) => match unact.activate_routing() {
                            Ok(mut c) => {
                                c.start_keepalive();
                                conn = Some(c);
                                let mut s = state.lock().unwrap();
                                s.connected = true;
                                s.status = "Connected".to_string();
                                ctx.request_repaint();
                            }
                            Err(e) => set_status(&state, &ctx, &format!("Routing: {}", e)),
                        },
                        Err(e) => set_status(&state, &ctx, &format!("TCP: {}", e)),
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

                Command::ReadVehicle => {
                    if let Some(ref mut c) = conn {
                        set_status(&state, &ctx, "Reading vehicle info...");
                        let data = read_vehicle(c);
                        let mut s = state.lock().unwrap();
                        s.vehicle = Some(data);
                        s.status = "Vehicle info loaded".to_string();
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
                        let ecu_name = cma::lookup_ecu(ecu)
                            .map_or_else(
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

                            match read_data_by_identifier(c, ecu, did) {
                                Ok(data) => hits.push((did, data)),
                                Err(_) => {}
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
                if let Some(ref mut c) = conn {
                    for &pid_idx in &live_selected {
                        if pid_idx >= LIVE_PIDS.len() { continue; }
                        let pid = &LIVE_PIDS[pid_idx];
                        if let Ok(data) = read_data_by_identifier(c, pid.ecu, pid.did) {
                            if let Some(v) = (pid.decode)(&data) {
                                let mut s = state.lock().unwrap();
                                if let Some(ref mut live) = s.live {
                                    let entry = live.values.entry(pid_idx)
                                        .or_insert(LiveValue { current: v, min: v, max: v });
                                    entry.current = v;
                                    if v < entry.min { entry.min = v; }
                                    if v > entry.max { entry.max = v; }
                                }
                            }
                        }
                    }
                    live_cycles += 1;
                    let elapsed = live_start.elapsed().as_secs_f32();
                    let rate = if elapsed > 0.1 { live_cycles as f32 / elapsed } else { 0.0 };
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

fn set_status(state: &Arc<Mutex<AppState>>, ctx: &egui::Context, msg: &str) {
    state.lock().unwrap().status = msg.to_string();
    ctx.request_repaint();
}

fn read_battery(conn: &mut Connection, state: &Arc<Mutex<AppState>>, ctx: &egui::Context) -> BatteryData {
    let total = 37u32; // approximate step count
    let mut step = 0u32;
    let progress = |s: &Arc<Mutex<AppState>>, c: &egui::Context, st: &mut u32| {
        *st += 1;
        s.lock().unwrap().scan_progress = Some((*st, total));
        c.request_repaint();
    };

    let read_u16_becm = |conn: &mut Connection, did: u16| -> Option<u16> {
        read_data_by_identifier(conn, BECM, did).ok().and_then(|d| {
            if d.len() >= 2 { Some(u16::from_be_bytes([d[0], d[1]])) } else { None }
        })
    };

    let pack_voltage = read_u16_becm(conn, 0x4803).map(|v| v as f32);
    progress(state, ctx, &mut step);
    let pack_current = read_data_by_identifier(conn, BECM, 0x4802).ok().and_then(|d| {
        if d.len() >= 2 { Some(i16::from_be_bytes([d[0], d[1]]) as f32 * 0.1) } else { None }
    });
    progress(state, ctx, &mut step);
    let soc = read_u16_becm(conn, 0x4A89).map(|raw| raw as f32 / 14.75);
    progress(state, ctx, &mut step);
    let soh = read_data_by_identifier(conn, BECM, 0x496D)
        .ok().and_then(|d| decode::decode_hvsoh(&d).ok());
    progress(state, ctx, &mut step);
    let cell_max_mv = read_u16_becm(conn, 0xD928);
    progress(state, ctx, &mut step);
    let cell_min_mv = None;
    let cell_avg_mv = None;
    let cell_delta_mv = None;
    let temp_max_c = None;
    let temp_min_c = None;
    let temp_avg_c = None;
    let capacity_remaining_kwh = None;
    let capacity_total_kwh = None;
    // Community catalog 0x450F/0x4510 (charge counts) returns NRC 0x31 on 2022 CMA.
    let charge_count = None;
    let dc_charge_count = None;
    let coolant_in_c = read_u16_becm(conn, 0x4804).map(|v| (v as f32 * 0.1) as i8);
    progress(state, ctx, &mut step);
    let coolant_out_c = read_u16_becm(conn, 0x4990).map(|v| (v as f32 * 0.1) as i8);
    progress(state, ctx, &mut step);

    // 0x480E (217 bytes) is static calibration data, not live module temperatures.
    // Correct module temp DID is still unknown — hiding from UI.
    let module_temps: Option<ModuleTemps> = None;
    progress(state, ctx, &mut step);

    let aux_charge = read_data_by_identifier(conn, CEM, 0x4028)
        .ok()
        .and_then(|d| decode::decode_accucharge(&d).ok());

    let quiescent_ma = read_data_by_identifier(conn, CEM, 0x4025)
        .ok()
        .and_then(|d| decode::decode_quiescent_avg_ma(&d).ok());

    let mut pack = PackCellVoltages {
        modules: Vec::with_capacity(decode::MODULE_COUNT),
    };
    for did in decode::MODULE_VOLTAGE_DID_START..=decode::MODULE_VOLTAGE_DID_END {
        if let Ok(data) = read_data_by_identifier(conn, BECM, did) {
            if let Ok(mv) = decode::decode_module_cell_voltages(&data) {
                pack.modules.push(mv);
            }
        }
        progress(state, ctx, &mut step);
    }
    let pack = if pack.modules.is_empty() { None } else { Some(pack) };

    let temp_hist = read_data_by_identifier(conn, CEM, 0x414B)
        .ok()
        .and_then(|d| decode::decode_temperature_histogram(&d).ok());

    let quiescent_hist = read_data_by_identifier(conn, CEM, 0x40D7)
        .ok()
        .and_then(|d| decode::decode_quiescent_histogram(&d).ok());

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
        soh, soc, pack_voltage, pack_current,
        cell_max_mv, cell_min_mv, cell_avg_mv, cell_delta_mv,
        temp_max_c, temp_min_c, temp_avg_c,
        capacity_remaining_kwh, capacity_total_kwh,
        charge_count, dc_charge_count,
        coolant_in_c, coolant_out_c,
        module_count: pack.as_ref().map(|p| p.modules.len() as u8),
        cells_per_module: pack.as_ref().map(|_| 12u8),
        module_temps,
        aux_charge, quiescent_ma, pack, temp_hist, quiescent_hist, pack_temp_c,
    }
}

fn read_vehicle(conn: &mut Connection) -> VehicleData {
    let vin = read_data_by_identifier(conn, CEM, 0xF190)
        .ok()
        .map(|d| String::from_utf8_lossy(&d).to_string());

    let factory_lines = read_data_by_identifier(conn, CEM, 0xF114)
        .ok()
        .and_then(|d| decode::decode_factory_record(&d).ok())
        .map(|r| r.records)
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

    let service_interval_km = read_data_by_identifier(conn, DIM, 0xDCC5)
        .ok().and_then(|d| decode::decode_km_service_interval(&d).ok());
    let service_interval_days = read_data_by_identifier(conn, DIM, 0xDCC6)
        .ok().and_then(|d| decode::decode_days_service_interval(&d).ok());
    let service_interval_hours = read_data_by_identifier(conn, DIM, 0xDCC7)
        .ok().and_then(|d| decode::decode_motor_hours_service_interval(&d).ok());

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

    VehicleData {
        vin, factory_lines, key_pos, uptime_secs, odometer_km, tamper,
        service_interval_km, service_interval_days, service_interval_hours,
        service_since_km, service_since_days, service_since_hours,
        service_used_km, service_used_days, service_used_hours,
    }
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
    for r in probe_results.iter().filter(|r| r.present && r.ecu.supports_dtc) {
        if let Ok(reports) = read_dtc_by_status_mask(conn, r.ecu.address, 0x20) {
            for d in reports {
                let resolved = resolve(d.raw, d.status, Some(r.ecu));

                let snapshot_raw = read_dtc_snapshot(conn, r.ecu.address, d.raw, 0xFF).ok();
                let snapshot = snapshot_raw.as_ref()
                    .and_then(|data| decode::decode_dtc_snapshot(data).ok());

                let extended = read_dtc_extended_data(conn, r.ecu.address, d.raw, 0xFF)
                    .ok()
                    .and_then(|data| decode::decode_dtc_extended(&data).ok());

                let large_snapshot = snapshot_raw.as_ref()
                    .filter(|d| d.len() > 100)
                    .cloned();

                dtcs.push(DtcDetail {
                    resolved,
                    ecu_address: r.ecu.address,
                    snapshot,
                    extended,
                    snapshot_raw: large_snapshot,
                });
            }
        }
    }

    DtcData { probe_results, dtcs, cem_uptime_secs }
}

use eframe::egui;

pub fn demo_state() -> AppState {
    let mut modules = Vec::with_capacity(27);
    let base_voltages: [u16; 27] = [
        3634, 3635, 3637, 3635, 3633, 3631, 3631, 3633, 3632,
        3631, 3631, 3630, 3630, 3630, 3634, 3634, 3634, 3635,
        3632, 3635, 3632, 3630, 3633, 3632, 3634, 3635, 3636,
    ];
    for &base in &base_voltages {
        modules.push(decode::ModuleCellVoltages {
            cells_mv: [base, base + 1, base + 2, base + 3],
        });
    }
    let pack = PackCellVoltages { modules };

    let temp_hist = decode::TemperatureHistogram {
        total: 9992,
        bins: [0, 0, 0, 30, 878, 3482, 3871, 1584, 145, 2, 0, 0],
    };

    let quiescent_hist = decode::QuiescentHistogram {
        bins: [19, 17, 713, 2660, 510, 18, 3],
    };

    let battery = BatteryData {
        soh: Some(91.14),
        soc: Some(37.0),
        pack_voltage: Some(392.5),
        pack_current: Some(0.3),
        cell_max_mv: Some(3637),
        cell_min_mv: Some(3629),
        cell_avg_mv: Some(3634),
        cell_delta_mv: Some(8),
        temp_max_c: Some(22),
        temp_min_c: Some(19),
        temp_avg_c: Some(21),
        capacity_remaining_kwh: Some(49.4),
        capacity_total_kwh: Some(71.1),
        charge_count: Some(412),
        dc_charge_count: Some(28),
        coolant_in_c: Some(20),
        coolant_out_c: Some(19),
        module_count: Some(27),
        cells_per_module: Some(12),
        module_temps: None,
        aux_charge: Some(79.9),
        quiescent_ma: Some(47.8),
        pack: Some(pack),
        temp_hist: Some(temp_hist),
        quiescent_hist: Some(quiescent_hist),
        pack_temp_c: Some(26.85),
    };

    let vehicle = VehicleData {
        vin: Some("LPSVSEDEXXXXXXXXX".to_string()),
        factory_lines: vec![
            "LPSVSEDEXXXXXXXXX".to_string(),
            "000000000".to_string(),
            "534".to_string(),
            "000000".to_string(),
            "RF80".to_string(),
        ],
        key_pos: Some(0x02),
        uptime_secs: Some(138_565_085.8),
        odometer_km: Some(54244),
        tamper: vec![
            ("DIM".to_string(), 54244),
            ("CEM".to_string(), 54244),
            ("SRS".to_string(), 54244),
            ("BCM2".to_string(), 54244),
        ],
        service_interval_km: Some(30_000),
        service_interval_days: Some(720),
        service_interval_hours: Some(1300),
        service_since_km: Some(52897),
        service_since_days: Some(1585),
        service_since_hours: Some(1131),
        service_used_km: Some(1272),
        service_used_days: Some(17),
        service_used_hours: Some(19),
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
            ecu_address: addr,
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

    let dtc_data = DtcData { probe_results, dtcs, cem_uptime_secs: Some(138_565_085.8) };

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
            (0x4982, vec![
                0x46, 0xB9, 0x46, 0x6D, 0x47, 0x5B, 0x47, 0x33,
                0x46, 0xE7, 0x46, 0xDA, 0x47, 0x01, 0x47, 0x17,
                0x47, 0x37, 0x46, 0xC2, 0x46, 0xB9, 0x46, 0x6D,
            ]),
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
    }
}
