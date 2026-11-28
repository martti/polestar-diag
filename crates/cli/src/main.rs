//! Command-line interface for polestar-diag.
//!
//! Subcommands:
//!
//! - `show` — decode DTCs given on the command line (offline).
//! - `scan` — enumerate ECUs and read their DTCs.
//! - `probe` — list which ECUs are present on the bus.
//! - `did-scan` — sweep a range of DIDs on a target ECU, reporting which
//!   ones return data. Used for discovering undocumented battery/EV DIDs.
//! - `sweep` — read every DID in a range on many ECUs and save a labelled
//!   JSON file (identifying payloads redacted by default).
//! - `sweep-diff` — compare two sweeps to find DIDs that change with the
//!   car's state.

use std::env;
use std::net::{IpAddr, Ipv4Addr};
use std::process::ExitCode;
use std::time::Duration;

use cma::decode::{self, PackCellVoltages, PackModuleTemps, TEMP_BAND_CENTRES_C};
use cma::lookup::{format_line, resolve, ResolvedDtc};
use cma::lookup_ecu;
use cma::probe::{probe_each, EcuProbeResult, ProbeFailure};
use transport::connection::Connection;
use transport::discovery;
use transport::mock::{Corpus, MockTransport};
use transport::uds::{
    read_data_by_identifier, read_dtc_by_status_mask, read_dtc_extended_data, read_dtc_snapshot,
};
use transport::DiagnosticTransport;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        return ExitCode::FAILURE;
    }

    match args[0].as_str() {
        "show" => cmd_show(&args[1..]),
        "scan" => cmd_scan(&args[1..]),
        "probe" => cmd_probe(&args[1..]),
        "did-scan" => cmd_did_scan(&args[1..]),
        "sweep" => cmd_sweep(&args[1..]),
        "sweep-diff" => cmd_sweep_diff(&args[1..]),
        "software" => cmd_software(&args[1..]),
        "report" => cmd_report(&args[1..]),
        "gps" => cmd_gps(&args[1..]),
        "dtc-detail" => cmd_dtc_detail(&args[1..]),
        "battery" => cmd_battery(&args[1..]),
        "live" => cmd_live(&args[1..]),
        "log" => cmd_log(&args[1..]),
        "log-torque" => cmd_log_torque(&args[1..]),
        "snapshot" => cmd_snapshot(&args[1..]),
        "vehicle" => cmd_vehicle(&args[1..]),
        "--help" | "-h" | "help" => {
            usage();
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("Unknown subcommand: {}", other);
            usage();
            ExitCode::FAILURE
        }
    }
}

fn usage() {
    eprintln!("polestar-diag — open Polestar 2 / Volvo CMA diagnostic tool");
    eprintln!();
    eprintln!("USAGE:");
    eprintln!("    polestar-diag show <ecu_address> <code_hex> <status_hex> [...]");
    eprintln!("    polestar-diag scan     --replay <corpus.bin> | --ip <addr> | --discover");
    eprintln!("    polestar-diag probe    --replay <corpus.bin> | --ip <addr> | --discover");
    eprintln!("    polestar-diag battery  --ip <addr> | --discover");
    eprintln!("    polestar-diag vehicle  --ip <addr> | --discover");
    eprintln!("    polestar-diag did-scan <ecu> <start_did> <end_did> --ip <addr> | --discover");
    eprintln!(
        "    polestar-diag sweep    --label <state> [--ecu <list>] [--range <list>] [--out <file>]"
    );
    eprintln!(
        "                           [--from <baseline.json>] [--notes <text>] [--include-private]"
    );
    eprintln!("                           [--parallel <n>]   (ECUs swept at once, 1-4, default 4; 1 = one by one)");
    eprintln!("                           [--batch <n>]      (DIDs per request on ECUs that pass a check, default 8; 1 = off)");
    eprintln!("                           [--extended-session] (switch the --ecu ECUs to the extended session and back)");
    eprintln!("                           --ip <addr> | --discover");
    eprintln!("    polestar-diag sweep-diff <a.json> <b.json> [--ecu <name|addr>] [--unknown]");
    eprintln!("    polestar-diag software [--serials] --ip <addr> | --discover");
    eprintln!("    polestar-diag report   [--out <file.md>] [--show-vin] [--no-faults] --ip <addr> | --discover");
    eprintln!("    polestar-diag log      [--preset battery|drivetrain|thermal|charging|heating|all] [--pids <key,key>]");
    eprintln!("                           [--extended-session] (BECM in the extended session, switched back at the end)");
    eprintln!(
        "                           --ip <addr> | --discover   (live values to CSV until Ctrl-C)"
    );
    eprintln!("    polestar-diag gps      --ip <addr> | --discover   (prints the car's location)");
    eprintln!();
    eprintln!("EXAMPLES:");
    eprintln!("    # Decode a single captured DTC:");
    eprintln!("    polestar-diag show 0x1A01 97 1D 57 2F");
    eprintln!();
    eprintln!("    # Walk a captured corpus end-to-end (no car needed):");
    eprintln!("    polestar-diag scan --replay crates/transport/tests/fixtures/replay_corpus.bin");
    eprintln!();
    eprintln!("    # Live scan (requires DoIP cable + car):");
    eprintln!("    polestar-diag scan --ip 169.254.4.10");
    eprintln!();
    eprintln!("    # Auto-discover car on the network and scan:");
    eprintln!("    polestar-diag scan --discover");
    eprintln!();
    eprintln!("    # Sweep BECM battery DIDs (0x4900-0x49FF):");
    eprintln!("    polestar-diag did-scan 0x1635 0x4900 0x49FF --discover");
    eprintln!();
    eprintln!("    # Sweep wider ranges on BECM for EV data:");
    eprintln!("    polestar-diag did-scan 0x1635 0x4A00 0x4BFF --discover");
    eprintln!("    polestar-diag did-scan 0x1635 0xD800 0xD9FF --discover");
    eprintln!("    polestar-diag did-scan 0x1635 0xE000 0xE0FF --discover");
    eprintln!();
    eprintln!("    # Sweep every DID on BECM and CEM while AC charging, then compare to parked:");
    eprintln!("    polestar-diag sweep --label ac-charging --ecu BECM,CEM --discover");
    eprintln!(
        "    polestar-diag sweep-diff sweep-parked-*.json sweep-ac-charging-*.json --unknown"
    );
    eprintln!();
    eprintln!("OPTIONS:");
    eprintln!("    --interface <ip>   Bind discovery to this IP (default: auto-detect");
    eprintln!("                       link-local 169.254.x.x interface)");
}

/// `show` subcommand — decode DTCs given on the command line.
fn cmd_show(args: &[String]) -> ExitCode {
    if args.len() < 5 || !(args.len() - 1).is_multiple_of(4) {
        eprintln!(
            "show: expected <ecu_address> followed by groups of 4 hex bytes \
             (3 DTC bytes + 1 status byte); got {} args",
            args.len()
        );
        return ExitCode::FAILURE;
    }

    let ecu_addr = match parse_hex_u16(&args[0]) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("show: bad ECU address '{}': {}", args[0], e);
            return ExitCode::FAILURE;
        }
    };
    let ecu = lookup_ecu(ecu_addr);

    let mut resolved: Vec<ResolvedDtc> = Vec::new();
    for chunk in args[1..].chunks(4) {
        let bytes: Result<Vec<u8>, _> = chunk.iter().map(|s| parse_hex_u8(s)).collect();
        let bytes = match bytes {
            Ok(b) => b,
            Err(e) => {
                eprintln!("show: bad hex byte: {}", e);
                return ExitCode::FAILURE;
            }
        };
        let raw = [bytes[0], bytes[1], bytes[2]];
        let status = bytes[3];
        resolved.push(resolve(raw, status, ecu));
    }

    print_dtc_report(&resolved);
    ExitCode::SUCCESS
}

/// `scan` subcommand — enumerate ECUs and read DTCs from each.
fn cmd_scan(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("scan: {}", msg);
            return ExitCode::FAILURE;
        }
    };

    match mode {
        TransportMode::Replay(corpus_path) => {
            let bytes = match std::fs::read(&corpus_path) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("scan: failed to read {}: {}", corpus_path, e);
                    return ExitCode::FAILURE;
                }
            };
            let corpus = match Corpus::from_bytes(&bytes) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("scan: failed to parse corpus: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            eprintln!("scan: replay mode, {} entries in corpus", corpus.len());
            let mut transport = MockTransport::new(corpus);
            run_scan(&mut transport)
        }
        TransportMode::Live(_) | TransportMode::Discover { .. } => {
            let ip = match resolve_car_ip(&mode) {
                Ok(ip) => ip,
                Err(e) => {
                    eprintln!("scan: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            let mut conn = match connect_to_car(ip) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("scan: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            conn.start_keepalive();
            let result = run_scan(&mut conn);
            conn.stop_keepalive();
            result
        }
    }
}

/// `probe` subcommand — list which ECUs are present, no DTC reads.
fn cmd_probe(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("probe: {}", msg);
            return ExitCode::FAILURE;
        }
    };

    match mode {
        TransportMode::Replay(corpus_path) => {
            let bytes = match std::fs::read(&corpus_path) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("probe: failed to read {}: {}", corpus_path, e);
                    return ExitCode::FAILURE;
                }
            };
            let corpus = match Corpus::from_bytes(&bytes) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("probe: failed to parse corpus: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            let mut transport = MockTransport::new(corpus);
            run_probe(&mut transport)
        }
        TransportMode::Live(_) | TransportMode::Discover { .. } => {
            let ip = match resolve_car_ip(&mode) {
                Ok(ip) => ip,
                Err(e) => {
                    eprintln!("probe: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            let mut conn = match connect_to_car(ip) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("probe: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            conn.start_keepalive();
            let result = run_probe(&mut conn);
            conn.stop_keepalive();
            result
        }
    }
}

/// Run a probe pass and print a per-ECU presence table.
fn run_probe<T: DiagnosticTransport>(transport: &mut T) -> ExitCode {
    let mut results: Vec<EcuProbeResult> = Vec::new();
    probe_each(transport, |r| results.push(r));

    let present = results.iter().filter(|r| r.present).count();
    let absent = results.iter().filter(|r| !r.present).count();

    println!(
        "Probed {} ECUs: {} present, {} absent",
        results.len(),
        present,
        absent
    );
    println!();
    println!("  Status   ECU     Address  Notes");
    println!("  -------  ------  -------  --------------------------------------");
    for r in &results {
        let status = if r.present {
            "PRESENT"
        } else {
            match r.failure {
                Some(ProbeFailure::NotSupported { .. }) => "ABSENT ",
                Some(ProbeFailure::OtherNegative { .. }) => "REFUSED",
                Some(ProbeFailure::NoResponse) => "NO-RESP",
                None => "       ",
            }
        };
        let note = match (r.present, r.failure) {
            (true, _) => String::new(),
            (false, Some(ProbeFailure::NotSupported { nrc })) => format!("NRC 0x{:02X}", nrc),
            (false, Some(ProbeFailure::OtherNegative { nrc })) => format!("NRC 0x{:02X}", nrc),
            (false, Some(ProbeFailure::NoResponse)) => "no reply".to_string(),
            (false, None) => String::new(),
        };
        println!(
            "  {}  {:6}  0x{:04X}   {}",
            status, r.ecu.short_name, r.ecu.address, note
        );
    }
    ExitCode::SUCCESS
}

/// Run a scan: probe all ECUs, then read DTCs from each present one.
fn run_scan<T: DiagnosticTransport>(transport: &mut T) -> ExitCode {
    // Step 1: probe to find present ECUs.
    let mut probe_results: Vec<EcuProbeResult> = Vec::new();
    probe_each(transport, |r| probe_results.push(r));
    let present: Vec<_> = probe_results.iter().filter(|r| r.present).collect();
    println!(
        "Probed {} ECUs: {} present.",
        probe_results.len(),
        present.len()
    );
    println!();

    // Step 2: for each present ECU that supports DTCs, read them.
    let mut all_resolved: Vec<ResolvedDtc> = Vec::new();
    let mut ecus_queried = 0;
    let mut ecus_with_dtcs = 0;
    for r in &present {
        if !r.ecu.supports_dtc {
            continue;
        }
        ecus_queried += 1;
        match read_dtc_by_status_mask(transport, r.ecu.address, 0x20) {
            Ok(dtcs) => {
                if !dtcs.is_empty() {
                    ecus_with_dtcs += 1;
                    for d in dtcs {
                        let resolved = resolve(d.raw, d.status, Some(r.ecu));
                        all_resolved.push(resolved);
                    }
                }
            }
            Err(_) => {
                // Skip ECUs that refuse the DTC service silently —
                // we already know which ECUs are listed as not
                // supporting it in cma::ecu.
            }
        }
    }
    println!(
        "Queried {} DTC-capable ECU(s), {} had at least one DTC.",
        ecus_queried, ecus_with_dtcs
    );
    println!();

    print_dtc_report(&all_resolved);
    ExitCode::SUCCESS
}

/// Selected transport mode for `scan` / `probe`.
enum TransportMode {
    Replay(String),
    Live(String),
    Discover { interface: Option<Ipv4Addr> },
}

fn parse_transport_mode(args: &[String]) -> Result<TransportMode, String> {
    let mut i = 0;
    let mut mode: Option<TransportMode> = None;
    let mut interface: Option<Ipv4Addr> = None;

    while i < args.len() {
        match args[i].as_str() {
            "--replay" => {
                let val = args.get(i + 1).ok_or("--replay requires a path")?;
                mode = Some(TransportMode::Replay(val.clone()));
                i += 2;
            }
            "--ip" => {
                let val = args.get(i + 1).ok_or("--ip requires an address")?;
                mode = Some(TransportMode::Live(val.clone()));
                i += 2;
            }
            "--discover" => {
                mode = Some(TransportMode::Discover { interface: None });
                i += 1;
            }
            "--interface" => {
                let val = args
                    .get(i + 1)
                    .ok_or("--interface requires an IP address")?;
                interface = Some(
                    val.parse::<Ipv4Addr>()
                        .map_err(|e| format!("bad --interface address '{}': {}", val, e))?,
                );
                i += 2;
            }
            other => return Err(format!("unexpected argument: {}", other)),
        }
    }

    match mode {
        Some(TransportMode::Discover { .. }) => Ok(TransportMode::Discover { interface }),
        Some(other) => {
            if interface.is_some() {
                return Err("--interface is only valid with --discover".to_string());
            }
            Ok(other)
        }
        None => {
            Err("expected --replay <corpus.bin>, --ip <car-address>, or --discover".to_string())
        }
    }
}

/// Connect to a DoIP entity by IP, activate routing.
fn connect_to_car(addr: IpAddr) -> Result<Connection, String> {
    eprintln!("Connecting to {}...", addr);
    let unactivated = Connection::open(addr).map_err(|e| format!("TCP connect failed: {}", e))?;
    eprintln!("Activating routing...");
    let conn = unactivated
        .activate_routing()
        .map_err(|e| format!("routing activation failed: {}", e))?;
    eprintln!(
        "Connected. Tester 0x{:04X}, entity 0x{:04X}.",
        conn.tester_address, conn.entity_address
    );
    Ok(conn)
}

/// Resolve the bind address for discovery — use explicit `--interface` if
/// given, otherwise auto-detect a 169.254.x.x link-local interface.
fn resolve_bind_addr(explicit: Option<Ipv4Addr>) -> Result<Ipv4Addr, String> {
    if let Some(addr) = explicit {
        eprintln!("Using interface: {}", addr);
        return Ok(addr);
    }
    match discovery::find_doip_interface() {
        Some(addr) => {
            eprintln!("Auto-detected DoIP interface: {}", addr);
            Ok(addr)
        }
        None => {
            eprintln!("No link-local (169.254.x.x) interface found.");
            eprintln!("Is the DoIP cable plugged in? Falling back to all interfaces.");
            Ok(Ipv4Addr::UNSPECIFIED)
        }
    }
}

/// Resolve the car's IP address — either from a direct `--ip` argument or
/// by broadcasting a discovery probe.
fn resolve_car_ip(mode: &TransportMode) -> Result<IpAddr, String> {
    match mode {
        TransportMode::Live(addr_str) => addr_str
            .parse::<IpAddr>()
            .map_err(|e| format!("bad IP address '{}': {}", addr_str, e)),
        TransportMode::Discover { interface } => {
            let bind = resolve_bind_addr(*interface)?;
            eprintln!("Sending Vehicle Identification Request (broadcast)...");
            let vehicles = discovery::probe(bind, Duration::from_secs(5))
                .map_err(|e| format!("discovery failed: {}", e))?;
            if vehicles.is_empty() {
                return Err("no vehicles found on the network".to_string());
            }
            for v in &vehicles {
                eprintln!(
                    "  Found: {} at {} (logical 0x{:04X})",
                    v.vin_str().unwrap_or("?"),
                    v.ip,
                    v.logical_address,
                );
            }
            Ok(vehicles[0].ip)
        }
        TransportMode::Replay(_) => unreachable!(),
    }
}

/// BECM DoIP logical address.
const BECM: u16 = 0x1635;
/// CEM DoIP logical address.
const CEM: u16 = 0x1A01;

/// `battery` subcommand — read HV battery state from BECM and CEM.
fn cmd_battery(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("battery: {}", msg);
            return ExitCode::FAILURE;
        }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("battery: requires a live connection (--ip or --discover)");
        return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("battery: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("battery: {}", e);
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    // -- HV State of Health --
    println!("=== HV Battery Report ===");
    println!();
    match read_data_by_identifier(&mut conn, BECM, 0x496D) {
        Ok(data) => match decode::decode_hvsoh(&data) {
            Ok(pct) => println!("  State of Health:    {:.2}%", pct),
            Err(e) => println!("  State of Health:    decode error: {}", e),
        },
        Err(e) => println!("  State of Health:    read error: {}", e),
    }

    // -- 12V auxiliary battery --
    match read_data_by_identifier(&mut conn, CEM, 0x4028) {
        Ok(data) => match decode::decode_accucharge(&data) {
            Ok(pct) => println!("  12V Aux charge:     {:.1}%", pct),
            Err(e) => println!("  12V Aux charge:     decode error: {}", e),
        },
        Err(e) => println!("  12V Aux charge:     read error: {}", e),
    }

    // -- Quiescent current --
    match read_data_by_identifier(&mut conn, CEM, 0x4025) {
        Ok(data) => match decode::decode_quiescent_avg_ma(&data) {
            Ok(ma) => println!("  12V quiescent avg:  {:.1} mA", ma),
            Err(e) => println!("  12V quiescent avg:  decode error: {}", e),
        },
        Err(e) => println!("  12V quiescent avg:  read error: {}", e),
    }

    println!();

    // -- Per-module cell voltages --
    println!("--- Cell Voltages (per module, 4 cell groups each) ---");
    println!();
    let module_read = cma::battery::read_module_voltages(&mut conn);
    for (module, did, e) in &module_read.errors {
        eprintln!("  Module {} (0x{:04X}): {}", module, did, e);
    }
    let read_errors = module_read.errors.len();
    let module_cells = module_read.module_cells();
    let pack: PackCellVoltages = module_read.pack;

    if pack.read_count() > 0 {
        println!(
            "  {:>6}  {:>7}  {:>7}  {:>7}  {:>7}  {:>5}",
            "Module", "Cell 1", "Cell 2", "Cell 3", "Cell 4", "Delta"
        );
        println!(
            "  {:>6}  {:>7}  {:>7}  {:>7}  {:>7}  {:>5}",
            "------", "------", "------", "------", "------", "-----"
        );
        for (i, m) in pack.modules.iter().enumerate() {
            match m {
                Some(m) => println!(
                    "  {:>6}  {:>5} mV {:>5} mV {:>5} mV {:>5} mV {:>3} mV",
                    i + 1,
                    m.cells_mv[0],
                    m.cells_mv[1],
                    m.cells_mv[2],
                    m.cells_mv[3],
                    m.delta_mv(),
                ),
                None => println!("  {:>6}  not read", i + 1),
            }
        }
        println!();
        println!("  Pack summary:");
        println!(
            "    Cells read:     {} of {}",
            pack.read_count() * 4,
            pack.modules.len() * 4
        );
        println!("    Min cell:       {} mV", pack.pack_min_mv());
        println!("    Max cell:       {} mV", pack.pack_max_mv());
        println!("    Average:        {} mV", pack.pack_avg_mv());
        println!("    Pack delta:     {} mV", pack.pack_delta_mv());
        println!("    Est. pack V:    {:.1} V", pack.estimated_pack_voltage());
    }
    if read_errors > 0 {
        println!("    Read errors:    {}", read_errors);
    }

    // -- Module temperatures --
    println!();
    println!("--- Module Temperatures (27 modules x 2 sensors) ---");
    println!();
    let mut temps = PackModuleTemps::default();
    let mut temp_errors = 0u32;
    for did in decode::MODULE_TEMP_DIDS {
        let pair = match read_data_by_identifier(&mut conn, BECM, did) {
            Ok(data) => decode::decode_module_temps(&data).unwrap_or_else(|e| {
                eprintln!("  0x{:04X}: decode error: {}", did, e);
                temp_errors += 1;
                [None, None]
            }),
            Err(e) => {
                eprintln!("  0x{:04X}: read error: {}", did, e);
                temp_errors += 1;
                [None, None]
            }
        };
        temps.pairs.push(pair);
    }
    let fmt_t = |t: Option<f32>| t.map_or_else(|| "   —".to_string(), |t| format!("{:5.1}", t));
    for (row, chunk) in temps.pairs.chunks(3).enumerate() {
        let cells: Vec<String> = chunk
            .iter()
            .enumerate()
            .map(|(i, p)| format!("{:02}: {} {}", row * 3 + i + 1, fmt_t(p[0]), fmt_t(p[1])))
            .collect();
        println!("  {}", cells.join("    "));
    }
    match (temps.min(), temps.max(), temps.mean(), temps.spread()) {
        (Some(min), Some(max), Some(mean), Some(spread)) => {
            println!();
            println!("    Sensors read:   {} of 54", temps.count());
            println!("    Coldest:        {:.1} °C", min);
            println!("    Warmest:        {:.1} °C", max);
            println!("    Mean:           {:.1} °C", mean);
            println!("    Spread:         {:.1} °C", spread);
        }
        _ => println!("  No module temperatures read."),
    }
    if temp_errors > 0 {
        println!("    Read errors:    {}", temp_errors);
    }
    // The cell-data layout decides how the temperatures are labelled.
    let (cells, layout) = cma::battery::read_cells(&mut conn, module_cells);
    if layout.is_verified_108() {
        println!("    Modules numbered as the cell voltages (confirmed per group of 3).");
    } else {
        println!(
            "    Numbers are sensor pairs in DID order; module mapping not verified for this pack."
        );
    }

    // -- Cell health --
    println!();
    println!("--- Cell Health (per cell group) ---");
    println!();
    match &layout {
        decode::CellLayout::Mismatch(why) => {
            println!("  Per-cell data hidden: the sources disagree ({}).", why);
            println!("  This pack layout isn't recognised.");
        }
        decode::CellLayout::Cells(n) if !layout.is_verified_108() => {
            println!("  Pack with {} cell groups: read consistently, but only the 108-group pack is verified.", n);
            println!();
        }
        _ => {}
    }
    let (soh, cap, fine) = (&cells.soh_pct, &cells.capacity_ah, &cells.voltages_mv);
    if let Some(s) = soh.as_deref().and_then(decode::CellStats::of) {
        println!("    SoH weakest:    {:.2} % (cell {})", s.min, s.min_cell);
        println!("    SoH strongest:  {:.2} % (cell {})", s.max, s.max_cell);
        println!(
            "    SoH mean:       {:.2} %  (spread {:.2} %)",
            s.mean,
            s.spread()
        );
    }
    if let Some(c) = cap.as_deref().and_then(decode::CellStats::of) {
        println!(
            "    Capacity:       {:.2} / {:.2} / {:.2} Ah (min / mean / max)",
            c.min, c.mean, c.max
        );
    }
    if let Some(n) = cells.nominal_capacity_ah() {
        println!(
            "    Nominal:        {:.2} Ah per cell group (capacity / SoH)",
            n
        );
    }
    if let Some(v) = fine.as_deref().and_then(decode::CellStats::of) {
        println!(
            "    Cells (0.1 mV): {:.1} .. {:.1} mV, spread {:.1} mV (lowest cell {}, highest {})",
            v.min,
            v.max,
            v.spread(),
            v.min_cell,
            v.max_cell
        );
    }
    if soh.is_none()
        && cap.is_none()
        && fine.is_none()
        && !matches!(layout, decode::CellLayout::Mismatch(_))
    {
        println!("  No per-cell data read.");
    }

    // -- Charging statistics (OBC) --
    println!();
    println!("--- Charging (lifetime, OBC) ---");
    println!();
    let c = cma::charging::read_charge_stats(&mut conn);
    let or_dash = |v: Option<u16>| v.map_or("—".to_string(), |n| n.to_string());
    println!("    AC sessions:    {}", or_dash(c.ac_sessions));
    println!("    DC sessions:    {}", or_dash(c.dc_sessions));
    if let (Some(ac), Some(dc)) = (c.ac_total_raw, c.dc_total_raw) {
        println!(
            "    Totals (0xEE2E): AC {} (kWh?), DC {} (~2 kWh steps?) - units unconfirmed",
            ac, dc
        );
    }
    println!("    Sessions include short automatic restarts.");

    // -- Temperature histogram --
    println!();
    println!("--- HV Battery Temperature Histogram ---");
    println!();
    match read_data_by_identifier(&mut conn, CEM, 0x414B) {
        Ok(data) => match decode::decode_temperature_histogram(&data) {
            Ok(h) => {
                println!("  {:>6}  {:>6}  {:>5}", "Band", "Count", "  Bar");
                println!("  {:>6}  {:>6}  {:>5}", "------", "------", "-----");
                let max_count = *h.bins.iter().max().unwrap_or(&1);
                for (i, &count) in h.bins.iter().enumerate() {
                    let bar_len = if max_count > 0 {
                        (count as u32 * 30 / max_count as u32) as usize
                    } else {
                        0
                    };
                    let bar: String = "#".repeat(bar_len);
                    println!("  {:>4}°C  {:>6}  {}", TEMP_BAND_CENTRES_C[i], count, bar,);
                }
                println!();
                println!("  Total: {} (unit likely hours)", h.total);
            }
            Err(e) => println!("  Decode error: {}", e),
        },
        Err(e) => println!("  Read error: {}", e),
    }

    // -- Quiescent current histogram --
    println!();
    println!("--- 12V Quiescent Current Histogram ---");
    println!();
    match read_data_by_identifier(&mut conn, CEM, 0x40D7) {
        Ok(data) => match decode::decode_quiescent_histogram(&data) {
            Ok(h) => {
                let labels = ["0-9", "10-19", "20-29", "30-39", "40-79", "80-119", "120+"];
                let max_count = *h.bins.iter().max().unwrap_or(&1);
                println!("  {:>8}  {:>6}  {:>5}", "Band mA", "Count", "  Bar");
                println!("  {:>8}  {:>6}  {:>5}", "--------", "------", "-----");
                for (i, &count) in h.bins.iter().enumerate() {
                    let bar_len = if max_count > 0 {
                        (count as u32 * 30 / max_count as u32) as usize
                    } else {
                        0
                    };
                    let bar: String = "#".repeat(bar_len);
                    println!("  {:>6} mA {:>6}  {}", labels[i], count, bar);
                }
                println!();
                println!("  Total samples: {}", h.total());
            }
            Err(e) => println!("  Decode error: {}", e),
        },
        Err(e) => println!("  Read error: {}", e),
    }

    println!();
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// DIM (Driver Information Module) DoIP logical address.
const DIM: u16 = 0x1801;

/// `vehicle` subcommand — read vehicle info: odometer, service, uptime, VIN.
fn cmd_vehicle(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("vehicle: {}", msg);
            return ExitCode::FAILURE;
        }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("vehicle: requires a live connection (--ip or --discover)");
        return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("vehicle: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("vehicle: {}", e);
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    println!("=== Vehicle Info ===");
    println!();

    // -- VIN --
    match read_data_by_identifier(&mut conn, CEM, 0xF190) {
        Ok(data) => {
            let vin = String::from_utf8_lossy(&data);
            println!("  VIN:                {}", vin);
        }
        Err(e) => println!("  VIN:                read error: {}", e),
    }

    // -- Factory record --
    match read_data_by_identifier(&mut conn, CEM, 0xF114) {
        Ok(data) => match decode::decode_factory_record(&data) {
            Ok(rec) => {
                println!("  Build record (CEM 0xF114):");
                for f in rec.fields().iter().filter(|f| f.label != "VIN") {
                    println!("    {:<26}{}", format!("{}:", f.label), f.value);
                }
            }
            Err(e) => println!("  Build record:       decode error: {}", e),
        },
        Err(e) => println!("  Build record:       read error: {}", e),
    }

    // -- Key position --
    match read_data_by_identifier(&mut conn, CEM, 0xDD0A) {
        Ok(data) => match decode::decode_keypos_raw(&data) {
            Ok(pos) => {
                let label = match pos {
                    0x00 => "Off",
                    0x01 => "Accessory",
                    0x02 => "Active",
                    0x0B => "Convenience",
                    _ => "Unknown",
                };
                println!("  Key position:       0x{:02X} ({})", pos, label);
            }
            Err(e) => println!("  Key position:       decode error: {}", e),
        },
        Err(e) => println!("  Key position:       read error: {}", e),
    }

    // -- CEM uptime --
    match read_data_by_identifier(&mut conn, CEM, 0xDD00) {
        Ok(data) => match decode::decode_time_seconds(&data) {
            Ok(secs) => {
                let days = (secs / 86400.0) as u32;
                let hours = ((secs % 86400.0) / 3600.0) as u32;
                let mins = ((secs % 3600.0) / 60.0) as u32;
                println!(
                    "  CEM uptime:         {}d {}h {}m ({:.0}s total)",
                    days, hours, mins, secs
                );
            }
            Err(e) => println!("  CEM uptime:         decode error: {}", e),
        },
        Err(e) => println!("  CEM uptime:         read error: {}", e),
    }

    // -- Odometer --
    println!();
    println!("--- Odometer ---");
    println!();
    match read_data_by_identifier(&mut conn, DIM, 0xDD01) {
        Ok(data) => match decode::decode_tamper_km(&data) {
            Ok(km) => println!("  Canonical (DIM):    {} km", km),
            Err(e) => println!("  Canonical (DIM):    decode error: {}", e),
        },
        Err(e) => println!("  Canonical (DIM):    read error: {}", e),
    }

    // -- Tamper cross-check: DIM stores its copy at 0xEE98; CEM, SRS,
    //    and BCM2 each store theirs at the standard 0xDD01. --
    println!();
    println!("  Tamper cross-check (should agree within ~20 km):");
    let tamper_sources: &[(&str, u16, u16)] = &[
        ("DIM ", DIM, 0xEE98),
        ("CEM ", CEM, 0xDD01),
        ("SRS ", 0x1C01, 0xDD01),
        ("BCM2", 0x16A1, 0xDD01),
    ];
    let mut tamper_values: Vec<(String, u32)> = Vec::new();
    for (name, ecu, did) in tamper_sources {
        match read_data_by_identifier(&mut conn, *ecu, *did) {
            Ok(data) => match decode::decode_tamper_km(&data) {
                Ok(km) => {
                    println!("    {}:            {} km", name, km);
                    tamper_values.push((name.to_string(), km));
                }
                Err(e) => println!("    {}:            decode error: {}", name, e),
            },
            Err(e) => println!("    {}:            read error: {}", name, e),
        }
    }
    if tamper_values.len() >= 2 {
        let max = tamper_values.iter().map(|(_, v)| *v).max().unwrap();
        let min = tamper_values.iter().map(|(_, v)| *v).min().unwrap();
        let spread = max - min;
        let verdict = if spread <= 20 {
            "OK"
        } else if spread <= 100 {
            "MINOR SPREAD — may indicate recent ECU swap"
        } else {
            "WARNING — large spread, possible tampering or ECU swap"
        };
        println!();
        println!("    Spread: {} km — {}", spread, verdict);
    }

    // -- Service intervals --
    println!();
    println!("--- Service Intervals ---");
    println!();

    // Interval definitions
    match read_data_by_identifier(&mut conn, DIM, 0xDCC5) {
        Ok(data) => match decode::decode_km_service_interval(&data) {
            Ok(km) => println!("  Interval (km):      {} km", km),
            Err(e) => println!("  Interval (km):      decode error: {}", e),
        },
        Err(e) => println!("  Interval (km):      read error: {}", e),
    }
    match read_data_by_identifier(&mut conn, DIM, 0xDCC6) {
        Ok(data) => match decode::decode_days_service_interval(&data) {
            Ok(days) => println!("  Interval (time):    {} days", days),
            Err(e) => println!("  Interval (time):    decode error: {}", e),
        },
        Err(e) => println!("  Interval (time):    read error: {}", e),
    }
    match read_data_by_identifier(&mut conn, DIM, 0xDCC7) {
        Ok(data) => match decode::decode_motor_hours_service_interval(&data) {
            Ok(hours) => println!("  Interval (motor):   {} hours", hours),
            Err(e) => println!("  Interval (motor):   decode error: {}", e),
        },
        Err(e) => println!("  Interval (motor):   read error: {}", e),
    }

    // Since last service
    println!();
    match read_data_by_identifier(&mut conn, DIM, 0xD906) {
        Ok(data) => match decode::decode_service_since(&data) {
            Ok(s) => {
                println!("  Since last service:");
                println!("    Distance:         {} km", s.km);
                println!("    Time:             {} days", s.days());
                println!("    Motor hours:      {}", s.motor_hours);
            }
            Err(e) => println!("  Since last service: decode error: {}", e),
        },
        Err(e) => println!("  Since last service: read error: {}", e),
    }

    // Used toward next
    match read_data_by_identifier(&mut conn, DIM, 0xD903) {
        Ok(data) => match decode::decode_service_used(&data) {
            Ok(u) => {
                println!();
                println!("  Used toward next:");
                println!("    Distance:         {} km", u.km);
                println!("    Time:             {} days", u.days);
                println!("    Motor hours:      {}", u.motor_hours);
            }
            Err(e) => println!("  Used toward next:   decode error: {}", e),
        },
        Err(e) => println!("  Used toward next:   read error: {}", e),
    }

    // -- Odometer copies from every ECU --
    println!();
    println!("--- Odometer (all ECUs) ---");
    println!();
    // Only ECUs that answer a one-at-a-time probe (not the whole registry).
    let addresses = cma::probe::present_addresses(&mut conn);
    let oc = cma::odometer::read_odometers(&mut conn, &addresses);
    if oc.readings.is_empty() {
        println!("  No ECU answered 0xDD01.");
    } else {
        println!(
            "  {} of {} ECUs agree within {} km (reference {} km)",
            oc.agreeing(),
            oc.readings.len(),
            cma::odometer::TOLERANCE_KM,
            oc.reference_km().unwrap_or(0)
        );
        for r in oc.outliers() {
            println!("    {:8} {} km  <- differs", r.name, r.km);
        }
    }

    // -- Trip computer (DIM) --
    println!();
    println!("--- Trip Computer ---");
    println!();
    let tc = cma::trip::read_trip_computer(&mut conn);
    let or_dash = |s: Option<String>| s.unwrap_or_else(|| "—".to_string());
    println!(
        "  Car clock:          {}",
        or_dash(cma::trip::read_dim_clock(&mut conn).map(|c| c.to_string()))
    );
    println!(
        "  Range shown:        {}",
        or_dash(tc.range_km.map(|r| format!("{} km", r)))
    );
    println!(
        "  Displayed SoC:      {}",
        or_dash(tc.displayed_soc_pct.map(|s| format!("{:.1} %", s)))
    );
    for (name, t) in [("TM (long-term)", &tc.tm), ("TA (automatic)", &tc.ta)] {
        println!();
        println!("  {}:", name);
        println!(
            "    Distance:         {}",
            or_dash(t.distance_km.map(|d| format!("{:.1} km", d)))
        );
        println!(
            "    Consumption:      {}",
            or_dash(
                t.consumption_kwh_per_100km
                    .map(|c| format!("{:.1} kWh/100 km", c))
            )
        );
        println!(
            "    Average speed:    {}",
            or_dash(t.avg_speed_kmh.map(|s| format!("{} km/h", s)))
        );
        println!("    Driving time:     {}", or_dash(t.duration_hhmm()));
    }

    // -- Drive units and learned consumption --
    println!();
    println!("--- Drive Units & Learned Consumption ---");
    for u in cma::drive_usage::read_drive_usage(&mut conn) {
        println!();
        println!("  {} drive unit, recorded usage:", u.name);
        if let Some(op) = u.operating_s() {
            println!("    Operating time:   {} h", op / 3600);
        }
        if let Some(p) = u.powered_s {
            println!("    Powered time:     {} h", p / 3600);
        }
        if u.consistent() {
            let shares = cma::drive_usage::DriveUnitUsage::shares;
            println!("    Torque (share of operating time):");
            let n = u.torque_bands.len();
            for (i, s) in shares(&u.torque_bands)
                .iter()
                .enumerate()
                .filter(|(_, &s)| s >= 0.05)
            {
                println!(
                    "      {:>12}  {s:5.1} %",
                    cma::drive_usage::torque_band_label(i, n)
                );
            }
            if let Some(r) = u.regen_share() {
                println!("    Regenerating:     {r:.1} % of operating time");
            }
            let thermal = shares(&u.thermal_bands)
                .iter()
                .enumerate()
                .filter(|(_, &s)| s >= 0.05)
                .map(|(i, s)| format!("{i}:{s:.1}%"))
                .collect::<Vec<_>>()
                .join(" ");
            println!("    Inverter temperature bands (estimated, ranges unknown): {thermal}");
        }
    }
    if let Some(lc) = cma::consumption::read_learned_consumption(&mut conn) {
        println!();
        println!("  Learned consumption (VCU1), bands with samples:");
        for b in lc.learned() {
            println!(
                "    {:>3}-{:<3} km/h  {:5.1} kWh/100 km  ({} samples)",
                b.from_kmh, b.to_kmh, b.kwh_per_100km, b.samples
            );
        }
        if let Some(a) = lc.weighted_average() {
            println!(
                "    {} samples, weighted average {:.1} kWh/100 km",
                lc.total_samples(),
                a
            );
        }
    }

    // -- Infotainment unit --
    if let Some(ihu) = cma::ihu::read_ihu(&mut conn) {
        use cma::ihu::{format_utc, OrderOutcome};
        println!();
        println!("--- Infotainment Unit ---");
        let row = |label: &str, v: Option<String>| {
            println!("  {:<24}{}", label, v.unwrap_or_else(|| "—".into()))
        };
        row("Software build:", ihu.build.clone());
        row("Android:", ihu.android_release());
        row("Security patch level:", ihu.patch_level.clone());
        row("Hardware type:", ihu.hardware_type.clone());
        row("Version (0xDA05):", ihu.version_da05.clone());
        row(
            "Storage wear A (prob.):",
            ihu.storage_wear_a.and_then(cma::ihu::wear_text),
        );
        for o in ihu.orders().iter().rev() {
            let outcome = match o.outcome() {
                OrderOutcome::Installed => "installed",
                OrderOutcome::InstallFailed => "installation failed",
                OrderOutcome::EndedWithoutInstall => "ended without installation",
                OrderOutcome::InProgress => "in progress",
            };
            println!(
                "  Update order {}: {} ({} … {}, {} steps, {} failed)",
                o.number,
                outcome,
                format_utc(o.first_unix()),
                format_utc(o.last_unix()),
                o.entries.len(),
                o.failures()
            );
        }
    }

    // -- Telematics --
    if let Some(t) = cma::tcam::read_tcam(&mut conn) {
        println!();
        println!("--- Telematics (TCAM) ---");
        if let Some(e) = &t.backend.entry_point {
            println!(
                "  Backend entry point:    {} {}",
                e.status,
                e.time.as_deref().unwrap_or("")
            );
        }
        if let Some(st) = &t.broker.state {
            println!(
                "  Message broker:         {st} ({}/{} topics)",
                t.broker.topics_subscribed, t.broker.topics_total
            );
        }
        println!(
            "  Enabled features:       {}",
            t.backend.features.join(", ")
        );
        for p in &t.pings {
            println!("  Ping {:<18} {}", p.apn, p.result_text());
        }
        for f in &t.failsafe {
            println!(
                "  Logged failsafe:        {} {}",
                f.concern,
                f.unix.map(cma::ihu::format_utc).unwrap_or_default()
            );
        }
    }

    // -- Factory options --
    if let Some(o) = cma::build_options::read_build_options(&mut conn) {
        let c = o.counts();
        println!();
        println!("--- Factory Options (CEM 0xC010) ---");
        println!(
            "  Fitted {}, supported but not fitted {}, not offered {}{}",
            c.fitted,
            c.supported,
            c.absent,
            if c.unknown > 0 {
                format!(", unknown codes {}", c.unknown)
            } else {
                String::new()
            }
        );
        let fitted: Vec<String> = o
            .indexes(cma::build_options::OptionState::Fitted)
            .iter()
            .map(|i| format!("{i:02X}"))
            .collect();
        println!("  Fitted indexes: {}", fitted.join(" "));
    }

    println!();
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// `dtc-detail` subcommand — read snapshot and extended data for every DTC.
fn cmd_dtc_detail(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("dtc-detail: {}", msg);
            return ExitCode::FAILURE;
        }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("dtc-detail: requires a live connection (--ip or --discover)");
        return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("dtc-detail: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("dtc-detail: {}", e);
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    // Step 1: find all DTCs
    eprintln!("Probing ECUs and reading DTCs...");
    let mut probe_results: Vec<EcuProbeResult> = Vec::new();
    probe_each(&mut conn, |r| probe_results.push(r));
    let present: Vec<_> = probe_results.iter().filter(|r| r.present).collect();

    let mut dtc_list: Vec<(u16, &str, [u8; 3], u8)> = Vec::new();
    for r in &present {
        if !r.ecu.supports_dtc {
            continue;
        }
        if let Ok(dtcs) = read_dtc_by_status_mask(&mut conn, r.ecu.address, 0x20) {
            for d in dtcs {
                dtc_list.push((r.ecu.address, r.ecu.short_name, d.raw, d.status));
            }
        }
    }

    if dtc_list.is_empty() {
        println!("No DTCs found.");
        conn.stop_keepalive();
        return ExitCode::SUCCESS;
    }

    println!(
        "Found {} DTC(s). Reading snapshot and extended data...\n",
        dtc_list.len()
    );

    // Step 2: for each DTC, read snapshot (0x04) and extended data (0x06)
    for (ecu_addr, ecu_name, raw, status) in &dtc_list {
        let dtc = uds_dtc::Dtc::from_bytes(*raw);
        println!("=== {}-{} (status 0x{:02X}) ===", ecu_name, dtc, status);
        println!("  ECU: {} (0x{:04X})", ecu_name, ecu_addr);
        println!();

        // Snapshot — record 0xFF = all records
        print!("  Snapshot (0x04): ");
        match read_dtc_snapshot(&mut conn, *ecu_addr, *raw, 0xFF) {
            Ok(data) => {
                if data.is_empty() {
                    println!("empty");
                } else {
                    println!("{} bytes", data.len());
                    print_hex_dump("    ", &data);
                    try_parse_snapshot(&data);
                }
            }
            Err(e) => println!("{}", e),
        }
        println!();

        // Extended data — record 0xFF = all records
        print!("  Extended (0x06): ");
        match read_dtc_extended_data(&mut conn, *ecu_addr, *raw, 0xFF) {
            Ok(data) => {
                if data.is_empty() {
                    println!("empty");
                } else {
                    println!("{} bytes", data.len());
                    print_hex_dump("    ", &data);
                    try_parse_extended(&data);
                }
            }
            Err(e) => println!("{}", e),
        }
        println!();
    }

    conn.stop_keepalive();
    ExitCode::SUCCESS
}

fn print_hex_dump(prefix: &str, data: &[u8]) {
    for chunk in data.chunks(16) {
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
        println!("{}{:<48}  {}", prefix, hex, ascii);
    }
}

fn try_parse_snapshot(data: &[u8]) {
    // ISO 14229-1: snapshot response starts with [subfunction_echo,
    // dtc[3], status, snapshot_record_number, snapshot_record_count,
    // then DID-tagged data: [did_hi, did_lo, data...]* ]
    // We don't know the exact layout yet — just try to spot DID tags.
    if data.len() < 6 {
        return;
    }
    println!("    Parsed header:");
    println!("      Subfunction echo: 0x{:02X}", data[0]);
    println!(
        "      DTC echo: {:02X} {:02X} {:02X}",
        data[1], data[2], data[3]
    );
    println!("      Status: 0x{:02X}", data[4]);
    if data.len() > 5 {
        println!("      Record number: 0x{:02X}", data[5]);
    }
    if data.len() > 6 {
        println!("      Num DIDs: {}", data[6]);
    }
    // Try to extract DID-tagged fields from offset 7 onward
    if data.len() > 7 {
        println!("    Snapshot payload ({} bytes):", data.len() - 7);
        let payload = &data[7..];
        // Attempt to find 2-byte DID tags — look for known patterns
        let mut offset = 0;
        while offset + 2 <= payload.len() {
            let did = u16::from_be_bytes([payload[offset], payload[offset + 1]]);
            let known = cma::did::lookup(did);
            if let Some(d) = known {
                println!(
                    "      DID 0x{:04X} ({}) at offset {}",
                    did, d.symbol, offset
                );
            }
            offset += 1;
        }
    }
}

fn try_parse_extended(data: &[u8]) {
    if data.len() < 5 {
        return;
    }
    println!("    Parsed header:");
    println!("      Subfunction echo: 0x{:02X}", data[0]);
    println!(
        "      DTC echo: {:02X} {:02X} {:02X}",
        data[1], data[2], data[3]
    );
    println!("      Status: 0x{:02X}", data[4]);
    if data.len() > 5 {
        println!("    Extended records ({} bytes):", data.len() - 5);
        let payload = &data[5..];
        // Each extended record: [record_number, data...]
        // Common records: 0x01 = occurrence counter, 0x02 = aging counter
        if !payload.is_empty() {
            println!(
                "      Record 0x{:02X}: {} bytes",
                payload[0],
                payload.len() - 1
            );
            // If first record is 1 byte, it's likely the occurrence counter
            if payload.len() >= 2 {
                println!(
                    "      First data byte: {} (0x{:02X})",
                    payload[1], payload[1]
                );
            }
        }
    }
}

/// `live` subcommand — read all key DIDs from the community catalog.
/// Read a DID and decode as u16 BE
fn read_u16_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<u16> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 2 {
            Some(u16::from_be_bytes([d[0], d[1]]))
        } else {
            None
        }
    })
}
/// Read a DID and decode as i16 BE
fn read_i16_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<i16> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 2 {
            Some(i16::from_be_bytes([d[0], d[1]]))
        } else {
            None
        }
    })
}
/// Read a DID and decode as i32 BE
fn read_i32_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<i32> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 4 {
            Some(i32::from_be_bytes([d[0], d[1], d[2], d[3]]))
        } else {
            None
        }
    })
}
/// Read a DID and decode as f32 BE (IEEE 754)
fn read_f32_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<f32> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 4 {
            Some(f32::from_be_bytes([d[0], d[1], d[2], d[3]]))
        } else {
            None
        }
    })
}
/// Read a DID and return raw u8
fn read_u8_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<u8> {
    read_data_by_identifier(conn, ecu, did)
        .ok()
        .and_then(|d| d.first().copied())
}

fn cmd_live(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("live: {}", msg);
            return ExitCode::FAILURE;
        }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("live: requires a live connection (--ip or --discover)");
        return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("live: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("live: {}", e);
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    // Helper closures
    let _read_u16 =
        |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<u16> {
            read_data_by_identifier(c, ecu, did).ok().and_then(|d| {
                if d.len() >= 2 {
                    Some(u16::from_be_bytes([d[0], d[1]]))
                } else {
                    None
                }
            })
        };
    let _read_i16 =
        |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<i16> {
            read_data_by_identifier(c, ecu, did).ok().and_then(|d| {
                if d.len() >= 2 {
                    Some(i16::from_be_bytes([d[0], d[1]]))
                } else {
                    None
                }
            })
        };
    let _read_u32 =
        |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<u32> {
            read_data_by_identifier(c, ecu, did).ok().and_then(|d| {
                if d.len() >= 4 {
                    Some(u32::from_be_bytes([d[0], d[1], d[2], d[3]]))
                } else {
                    None
                }
            })
        };
    let _read_i8 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<i8> {
        read_data_by_identifier(c, ecu, did)
            .ok()
            .and_then(|d| d.first().map(|&b| b as i8))
    };
    let _read_u8 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<u8> {
        read_data_by_identifier(c, ecu, did)
            .ok()
            .and_then(|d| d.first().copied())
    };

    println!("=== Live Data ===");
    println!();

    // Scalings verified against community PID references and physics cross-checks.

    // --- BECM (0x1635) — HV Battery ---
    println!("--- BECM · HV Battery (0x1635) ---");
    let fmt = |label: &str, val: Option<String>| {
        println!("  {:<28} {}", label, val.unwrap_or_else(|| "—".into()));
    };

    fmt(
        "HV Battery voltage",
        read_u16_from(&mut conn, BECM, 0x4803).map(|v| format!("{} V", v)),
    );
    fmt(
        "HV Battery current",
        read_u16_from(&mut conn, BECM, 0x4802).map(|v| format!("{:.1} A", v as f32 * 0.1)),
    );
    fmt(
        "HV Battery SoC (0x4028)",
        read_u16_from(&mut conn, BECM, 0x4028)
            .map(|v| format!("{:.1} %", v as f32 * 656.02 / 1000.0)),
    );
    fmt(
        "HV Battery SoC (0x4A89)",
        read_u16_from(&mut conn, BECM, 0x4A89).map(|v| format!("{:.1} %", v as f32 / 14.75)),
    );
    fmt(
        "HV Battery SoH",
        read_data_by_identifier(&mut conn, BECM, 0x496D)
            .ok()
            .and_then(|d| {
                if d.len() >= 4 {
                    Some(format!(
                        "{:.2} %",
                        u16::from_be_bytes([d[2], d[3]]) as f32 * 0.01
                    ))
                } else {
                    None
                }
            }),
    );
    fmt(
        "Cell voltages sum",
        read_u16_from(&mut conn, BECM, 0x497C).map(|v| format!("{:.2} V", v as f32 * 0.01)),
    );
    fmt(
        "Actual power",
        read_i16_from(&mut conn, BECM, 0x4A88).map(|v| format!("{} kW", v)),
    );
    fmt(
        "Coolant inlet temp",
        read_u16_from(&mut conn, BECM, 0x4804).map(|v| format!("{:.1} °C", v as f32 * 0.1)),
    );
    fmt(
        "Coolant outlet temp",
        read_u16_from(&mut conn, BECM, 0x4990).map(|v| format!("{:.1} °C", v as f32 * 0.1)),
    );
    fmt(
        "Contactor voltage",
        read_u16_from(&mut conn, BECM, 0x4857).map(|v| format!("{:.1} V", v as f32 * 0.1)),
    );
    fmt(
        "Voltage at IHFA fuse",
        read_u16_from(&mut conn, BECM, 0x4858).map(|v| format!("{:.1} V", v as f32 * 0.1)),
    );
    fmt(
        "Voltage at IEM fuse",
        read_u16_from(&mut conn, BECM, 0x4859).map(|v| format!("{:.1} V", v as f32 * 0.1)),
    );
    fmt(
        "Neg contactor voltage",
        read_i16_from(&mut conn, BECM, 0x4A58).map(|v| format!("{:.1} V", v as f32 * 0.1)),
    );
    fmt(
        "Fuse DC charging voltage",
        read_u16_from(&mut conn, BECM, 0x498B).map(|v| format!("{:.1} V", v as f32 * 0.1)),
    );
    fmt(
        "Charge power limit",
        read_data_by_identifier(&mut conn, BECM, 0x489C)
            .ok()
            .and_then(|d| {
                if d.len() >= 3 {
                    Some(format!(
                        "{:.1} kW",
                        u32::from_be_bytes([0, d[0], d[1], d[2]]) as f32 * 2.56 / 10000.0
                    ))
                } else {
                    None
                }
            }),
    );
    fmt(
        "Discharge power limit",
        read_data_by_identifier(&mut conn, BECM, 0x489E)
            .ok()
            .and_then(|d| {
                if d.len() >= 3 {
                    Some(format!(
                        "{:.1} kW",
                        u32::from_be_bytes([0, d[0], d[1], d[2]]) as f32 * 2.56 / 10000.0
                    ))
                } else {
                    None
                }
            }),
    );
    fmt(
        "12V supply voltage",
        read_u16_from(&mut conn, BECM, 0xF442).map(|v| format!("{:.3} V", v as f32 / 1000.0)),
    );

    // --- IEM (0x1637) — ERAD Inverter ---
    println!();
    println!("--- IEM · ERAD Inverter (0x1637) ---");
    fmt(
        "Winding temp #1",
        read_i32_from(&mut conn, 0x1637, 0x4A00).map(|v| format!("{:.1} °C", v as f32 * 0.1)),
    );
    fmt(
        "Winding temp #2",
        read_i32_from(&mut conn, 0x1637, 0x4A01).map(|v| format!("{:.1} °C", v as f32 * 0.1)),
    );
    fmt(
        "ERAD motor speed",
        read_i32_from(&mut conn, 0x1637, 0x4A0E).map(|v| format!("{:.1} rpm", v as f32 * 0.1)),
    );
    fmt(
        "HV System voltage",
        read_u16_from(&mut conn, 0x1637, 0x985C).map(|v| format!("{:.1} V", v as f32 * 0.25)),
    );
    // Signed, 0.1 A (the two inverters add up to the pack current).
    fmt(
        "HV System current",
        read_i16_from(&mut conn, 0x1637, 0x9861).map(|v| format!("{:.1} A", v as f32 * 0.1)),
    );
    fmt(
        "Drivetrain coolant",
        read_data_by_identifier(&mut conn, 0x1637, 0x985E)
            .ok()
            .and_then(|d| {
                if d.len() >= 8 {
                    let t_in = i32::from_be_bytes([d[0], d[1], d[2], d[3]]) - 40;
                    let t_out = i32::from_be_bytes([d[4], d[5], d[6], d[7]]) - 40;
                    Some(format!("{} / {} °C (in/out)", t_in, t_out))
                } else {
                    None
                }
            }),
    );
    fmt(
        "Vehicle speed",
        read_u8_from(&mut conn, 0x1637, 0xF40D).map(|v| format!("{} km/h", v)),
    );
    fmt(
        "Total distance",
        read_data_by_identifier(&mut conn, 0x1637, 0xDD01)
            .ok()
            .and_then(|d| {
                if d.len() >= 3 {
                    Some(format!("{} km", u32::from_be_bytes([0, d[0], d[1], d[2]])))
                } else {
                    None
                }
            }),
    );

    // --- IHFA (0x1692) — HV Front Axle ---
    println!();
    println!("--- IHFA · HV Front Axle (0x1692) ---");
    fmt(
        "EFAD Torque",
        read_i32_from(&mut conn, 0x1692, 0x49D4)
            .map(|v| format!("{:.1} Nm", (v - 1024) as f64 * 0.1)),
    );
    fmt(
        "HV System voltage",
        read_u16_from(&mut conn, 0x1692, 0x985C).map(|v| format!("{:.1} V", v as f32 * 0.25)),
    );
    // Signed, 0.1 A (the two inverters add up to the pack current).
    fmt(
        "HV System current",
        read_i16_from(&mut conn, 0x1692, 0x9861).map(|v| format!("{:.1} A", v as f32 * 0.1)),
    );
    fmt(
        "Drivetrain coolant",
        read_data_by_identifier(&mut conn, 0x1692, 0x985E)
            .ok()
            .and_then(|d| {
                if d.len() >= 8 {
                    let t_in = i32::from_be_bytes([d[0], d[1], d[2], d[3]]) - 40;
                    let t_out = i32::from_be_bytes([d[4], d[5], d[6], d[7]]) - 40;
                    Some(format!("{} / {} °C (in/out)", t_in, t_out))
                } else {
                    None
                }
            }),
    );

    // --- ECM (0x1630) — Thermal Management ---
    println!();
    println!("--- ECM · Thermal Management (0x1630) ---");
    fmt(
        "Compressor inlet temp",
        read_u16_from(&mut conn, 0x1630, 0xEE36)
            .map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)),
    );
    fmt(
        "Compressor outlet temp",
        read_u16_from(&mut conn, 0x1630, 0xEE38)
            .map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)),
    );
    fmt(
        "Condenser outlet temp",
        read_u16_from(&mut conn, 0x1630, 0xEE40)
            .map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)),
    );
    fmt(
        "Battery cooling temp",
        read_u16_from(&mut conn, 0x1630, 0xEE46)
            .map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)),
    );
    fmt(
        "Heat exchanger outlet",
        read_u16_from(&mut conn, 0x1630, 0xEE47)
            .map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)),
    );
    fmt(
        "Compressor inlet P",
        read_f32_from(&mut conn, 0x1630, 0xEE30).map(|v| format!("{:.1} hPa", v)),
    );
    fmt(
        "Compressor outlet P",
        read_f32_from(&mut conn, 0x1630, 0xEE37).map(|v| format!("{:.1} hPa", v)),
    );
    fmt(
        "A/C coolant temp",
        read_f32_from(&mut conn, 0x1630, 0xEE6F).map(|v| format!("{:.1} °C", v)),
    );
    fmt(
        "Cooling fan #1 speed",
        read_u16_from(&mut conn, 0x1630, 0xEE62).map(|v| format!("{:.1} %", v as f32 * 0.01)),
    );

    // --- VCU1 (0x1602) — Climate / Pumps ---
    println!();
    println!("--- VCU1 · Climate (0x1602) ---");
    fmt(
        "A/C compressor speed",
        read_data_by_identifier(&mut conn, 0x1602, 0x032F)
            .ok()
            .and_then(|d| {
                if d.len() > 2 {
                    Some(format!("{} rpm", d[2] as u16 * 50))
                } else {
                    None
                }
            }),
    );
    fmt(
        "A/C compressor status",
        read_data_by_identifier(&mut conn, 0x1602, 0x032F)
            .ok()
            .and_then(|d| {
                if d.len() > 3 {
                    Some(format!("{}", d[3]))
                } else {
                    None
                }
            }),
    );
    fmt(
        "A/C compressor voltage",
        read_data_by_identifier(&mut conn, 0x1602, 0x0331)
            .ok()
            .and_then(|d| {
                if !d.is_empty() {
                    Some(format!("{} V", d[0] as u16 * 2))
                } else {
                    None
                }
            }),
    );
    fmt(
        "Compressor inlet",
        read_data_by_identifier(&mut conn, 0x1602, 0x0303)
            .ok()
            .and_then(|d| {
                if d.len() >= 4 {
                    let p = u16::from_be_bytes([d[0], d[1]]) as f32 * 0.001;
                    let t = u16::from_be_bytes([d[2], d[3]]) as f32 * 0.01 - 40.0;
                    Some(format!("{:.3} bar / {:.1} °C", p, t))
                } else {
                    None
                }
            }),
    );
    fmt(
        "Compressor outlet",
        read_data_by_identifier(&mut conn, 0x1602, 0x0329)
            .ok()
            .and_then(|d| {
                if d.len() >= 4 {
                    let p = u16::from_be_bytes([d[0], d[1]]) as f32 * 0.001;
                    let t = u16::from_be_bytes([d[2], d[3]]) as f32 * 0.01 - 40.0;
                    Some(format!("{:.3} bar / {:.1} °C", p, t))
                } else {
                    None
                }
            }),
    );
    fmt(
        "HV coolant heater",
        read_data_by_identifier(&mut conn, 0x1602, 0x032B)
            .ok()
            .and_then(|d| {
                if d.len() >= 4 {
                    let t_in = u16::from_be_bytes([d[0], d[1]]) as f32 * 0.01 - 40.0;
                    let t_out = u16::from_be_bytes([d[2], d[3]]) as f32 * 0.01 - 40.0;
                    Some(format!("{:.1} / {:.1} °C (in/out)", t_in, t_out))
                } else {
                    None
                }
            }),
    );
    fmt(
        "Battery pump speed",
        read_f32_from(&mut conn, 0x1602, 0xEEA6).map(|v| format!("{:.0} rpm", v)),
    );
    fmt(
        "Drivetrain pump speed",
        read_f32_from(&mut conn, 0x1602, 0xEEA7).map(|v| format!("{:.0} rpm", v)),
    );

    // --- CEM (0x1A01) — 12V System ---
    println!();
    println!("--- CEM · 12V System (0x1A01) ---");
    fmt(
        "12V Battery SoC",
        read_u16_from(&mut conn, CEM, 0x4028).map(|v| format!("{:.1} %", v as f32 * 0.1)),
    );
    fmt(
        "12V Battery voltage",
        read_u16_from(&mut conn, CEM, 0x40CD).map(|v| format!("{:.2} V", v as f32 * 0.025 + 5.0)),
    );
    fmt(
        "12V Battery current",
        read_u16_from(&mut conn, CEM, 0x4090)
            .map(|v| format!("{:.2} A", v as f32 * 6.25 / 100.0 - 512.0)),
    );
    fmt(
        "Quiescent current avg",
        read_u16_from(&mut conn, CEM, 0x4025).map(|v| format!("{} mA", v as i32 - 511)),
    );

    // --- CCM (0x1A11) — Cabin Climate ---
    println!();
    println!("--- CCM · Cabin (0x1A11) ---");
    fmt(
        "Interior temp",
        read_u8_from(&mut conn, 0x1A11, 0x9843).map(|v| format!("{:.1} °C", v as f32 * 0.8 - 60.0)),
    );
    fmt(
        "Evaporator temp",
        read_u16_from(&mut conn, 0x1A11, 0x984F).map(|v| format!("{:.1} °C", v as f32 * 0.1)),
    );

    // --- OBC (0x1634) — Charger ---
    println!();
    println!("--- OBC · Charger (0x1634) ---");
    fmt(
        "Socket lock status",
        read_u8_from(&mut conn, 0x1634, 0xEE8C).map(|v| match v {
            1 => "Unlocked".into(),
            2 => "Locked".into(),
            _ => format!("0x{:02X}", v),
        }),
    );
    fmt(
        "Cable selected current",
        read_u16_from(&mut conn, 0x1634, 0xEE8D)
            .map(|v| format!("{:.1} A", v as f32 * 0.1 - 410.0)),
    );

    // --- VIN ---
    println!();
    fmt(
        "VIN",
        read_data_by_identifier(&mut conn, CEM, 0xF190)
            .ok()
            .map(|d| String::from_utf8_lossy(&d).trim().to_string()),
    );
    fmt(
        "Odometer",
        read_data_by_identifier(&mut conn, DIM, 0x61BB)
            .ok()
            .and_then(|d| {
                if d.len() >= 3 {
                    Some(format!("{} km", u32::from_be_bytes([0, d[0], d[1], d[2]])))
                } else {
                    None
                }
            }),
    );

    println!();
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// Switch the BECM to the extended diagnostic session (volatile state, lost
/// at the session timeout or power cycle). Only with `--extended-session`.
/// Returns whether the switch was accepted.
fn becm_extended_session(conn: &mut transport::connection::Connection, cmd: &str) -> bool {
    match transport::uds::diagnostic_session_control(
        conn,
        BECM,
        transport::uds::SessionType::Extended,
    ) {
        Ok(_) => true,
        Err(e) => {
            eprintln!(
                "{cmd}: BECM refused the extended session ({e}); continuing in the default session"
            );
            false
        }
    }
}

/// Switch the BECM back to the default session and report a failure.
fn becm_default_session(conn: &mut transport::connection::Connection, cmd: &str) {
    if let Err(e) =
        transport::uds::diagnostic_session_control(conn, BECM, transport::uds::SessionType::Default)
    {
        eprintln!(
            "{cmd}: CLEANUP FAILED: couldn't switch the BECM back to the default session ({e}); \
             it returns there by itself a few seconds after the connection closes"
        );
    }
}

/// A flag set by Ctrl-C, so loops can stop and clean up instead of the
/// process being killed.
fn ctrlc_flag(cmd: &str) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let f = std::sync::Arc::clone(&flag);
    if let Err(e) = ctrlc::set_handler(move || f.store(true, std::sync::atomic::Ordering::SeqCst)) {
        eprintln!("{cmd}: warning: can't install Ctrl-C handler ({e})");
    }
    flag
}

/// `log` subcommand — continuously log live data to CSV while driving.
fn cmd_log(args: &[String]) -> ExitCode {
    // Which PIDs: --preset NAME or --pids key1,key2 (default: all), the same
    // presets as the GUI live view.
    let mut selection: Option<Vec<usize>> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    let mut extended = false;
    while i < args.len() {
        match args[i].as_str() {
            "--extended-session" => {
                extended = true;
                i += 1;
            }
            "--preset" => {
                let name = args.get(i + 1).map(String::as_str).unwrap_or("");
                match cma::live::preset(name) {
                    Some(sel) => selection = Some(sel),
                    None => {
                        eprintln!("log: unknown preset '{name}' (battery, drivetrain, thermal, charging, heating, all)");
                        return ExitCode::FAILURE;
                    }
                }
                i += 2;
            }
            "--pids" => {
                let keys: Vec<&str> = args
                    .get(i + 1)
                    .map(String::as_str)
                    .unwrap_or("")
                    .split(',')
                    .collect();
                match cma::live::select_keys(&keys) {
                    Ok(sel) => selection = Some(sel),
                    Err(e) => {
                        eprintln!("log: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                i += 2;
            }
            other => {
                rest.push(other.to_string());
                i += 1;
            }
        }
    }
    let args = &rest[..];
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("log: {}", msg);
            return ExitCode::FAILURE;
        }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("log: requires a live connection");
        return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("log: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("log: {}", e);
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    // Extended session only on request, switched back at the end.
    let extended = extended && becm_extended_session(&mut conn, "log");
    let stop = ctrlc_flag("log");

    // Create output file
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let filename = format!("polestar-log-{}.csv", timestamp);
    let mut file = match std::fs::File::create(&filename) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("log: cannot create {}: {}", filename, e);
            return ExitCode::FAILURE;
        }
    };

    use std::io::Write;

    use cma::live::LIVE_PIDS;

    // CSV header: timestamp + one column per live PID. The stable `key` names
    // come from cma::live (the single source of truth shared with the GUI/app),
    // so existing log columns and parsing scripts keep working.
    let selected: Vec<&cma::live::LivePid> = match &selection {
        Some(sel) => sel.iter().filter_map(|&i| LIVE_PIDS.get(i)).collect(),
        None => LIVE_PIDS.iter().collect(),
    };
    let header: String = std::iter::once("timestamp_ms".to_string())
        .chain(selected.iter().map(|p| p.key.to_string()))
        .collect::<Vec<_>>()
        .join(",");
    writeln!(file, "{}", header).unwrap();

    eprintln!(
        "Logging {} live PIDs to {} — press Ctrl+C to stop",
        selected.len(),
        filename
    );
    eprintln!();

    let start = std::time::Instant::now();
    let mut sample = 0u64;
    // Batched reads: several DIDs per request, all ECUs at once.
    let mut reader = cma::fastread::BatchReader::new(selected.iter().map(|p| (p.ecu, p.did)));

    while !stop.load(std::sync::atomic::Ordering::SeqCst) {
        let mut line = format!("{}", start.elapsed().as_millis());
        let values = reader.read(&mut conn);

        for pid in &selected {
            let val = values
                .get(&(pid.ecu, pid.did))
                .and_then(|d| (pid.decode)(d))
                .map(|v| format!("{:.*}", pid.decimals as usize, v))
                .unwrap_or_default();
            line.push(',');
            line.push_str(&val);
        }

        if writeln!(file, "{}", line).is_err() {
            eprintln!("Write error, stopping.");
            break;
        }

        sample += 1;
        if sample.is_multiple_of(10) {
            let elapsed = start.elapsed().as_secs_f32();
            let rate = sample as f32 / elapsed;
            eprint!(
                "\r  {} samples, {:.1}s, {:.1} samples/s",
                sample, elapsed, rate
            );
        }
    }

    eprintln!();
    if extended {
        becm_default_session(&mut conn, "log");
    }
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// `log-torque` — fast torque-only logger for acceleration profiling.
fn cmd_log_torque(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("log-torque: {}", msg);
            return ExitCode::FAILURE;
        }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("log-torque: requires a live connection");
        return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("log-torque: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("log-torque: {}", e);
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let filename = format!("torque-log-{}.csv", timestamp);
    let mut file = match std::fs::File::create(&filename) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Cannot create {}: {}", filename, e);
            return ExitCode::FAILURE;
        }
    };

    use std::io::Write;

    writeln!(file, "ms,ihfa_torque_tgt,ihfa_torque_act,ihfa_speed,iem_torque_tgt,iem_torque_act,iem_speed,pack_v").unwrap();

    eprintln!("Fast torque logger → {} — Ctrl+C to stop", filename);
    eprintln!("Polling 7 DIDs per cycle (IHFA + IEM torque/speed + pack V)");
    eprintln!();

    let start = std::time::Instant::now();
    let mut sample = 0u64;

    let read_i32 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> String {
        read_data_by_identifier(c, ecu, did)
            .ok()
            .map(|d| {
                if d.len() >= 4 {
                    format!("{}", i32::from_be_bytes([d[0], d[1], d[2], d[3]]))
                } else if d.len() >= 2 {
                    format!("{}", i16::from_be_bytes([d[0], d[1]]))
                } else {
                    String::new()
                }
            })
            .unwrap_or_default()
    };

    loop {
        let ts = start.elapsed().as_millis();

        let ihfa_tgt = read_i32(&mut conn, 0x1692, 0x4A00);
        let ihfa_act = read_i32(&mut conn, 0x1692, 0x4A01);
        let ihfa_spd = read_i32(&mut conn, 0x1692, 0x4A02);
        let iem_tgt = read_i32(&mut conn, 0x1637, 0x4A00);
        let iem_act = read_i32(&mut conn, 0x1637, 0x4A01);
        let iem_spd = read_i32(&mut conn, 0x1637, 0x4A02);
        let pack_v = read_i32(&mut conn, BECM, 0xD929);

        if writeln!(
            file,
            "{},{},{},{},{},{},{},{}",
            ts, ihfa_tgt, ihfa_act, ihfa_spd, iem_tgt, iem_act, iem_spd, pack_v
        )
        .is_err()
        {
            break;
        }

        sample += 1;
        let elapsed = start.elapsed().as_secs_f32();
        if sample.is_multiple_of(5) {
            let rate = sample as f32 / elapsed;
            eprint!(
                "\r  {} samples, {:.1}s, {:.1} Hz  |  IHFA={} IEM={} V={}    ",
                sample, elapsed, rate, ihfa_act, iem_act, pack_v
            );
        }
    }

    eprintln!();
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// `snapshot` — capture all interesting values to a JSON file for before/after comparison.
fn cmd_snapshot(args: &[String]) -> ExitCode {
    let extended = args.iter().any(|a| a == "--extended-session");
    let args: Vec<String> = args
        .iter()
        .filter(|a| *a != "--extended-session")
        .cloned()
        .collect();
    let args = &args[..];
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("snapshot: {}", msg);
            return ExitCode::FAILURE;
        }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("snapshot: requires a live connection");
        return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("snapshot: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("snapshot: {}", e);
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    // Extended session only on request, switched back at the end.
    let extended = extended && becm_extended_session(&mut conn, "snapshot");

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let filename = format!("snapshot-{}.txt", timestamp);

    let mut out = String::new();

    let read_hex = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> String {
        read_data_by_identifier(c, ecu, did)
            .ok()
            .map(|d| {
                d.iter()
                    .map(|b| format!("{:02X}", b))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|| "—".to_string())
    };

    out.push_str(&format!("=== Polestar 2 Snapshot — {} ===\n\n", filename));

    // BECM Battery
    out.push_str("--- BECM Battery ---\n");
    let becm_dids: &[(u16, &str)] = &[
        (0x4A89, "SoC (raw, /14.75=%)"),
        (0x496D, "SoH (u32/100=%)"),
        (0xD929, "Pack voltage (V)"),
        (0xD928, "Cell peak voltage (mV)"),
        (0x4930, "0x4930 (BCD counter)"),
        (0xD901, "0xD901"),
        (0x4921, "0x4921"),
        (0x4922, "0x4922"),
        (0x4923, "0x4923"),
        (0x4924, "0x4924"),
        (0x4927, "0x4927"),
        (0x4928, "0x4928"),
        (0x4947, "0x4947 (power corr.)"),
        (0x497C, "0x497C"),
        (0x49F8, "0x49F8"),
        (0x4803, "0x4803"),
        (0x4804, "0x4804 (energy counter?)"),
        (0x4990, "0x4990"),
        (0x4A8A, "0x4A8A (energy used?)"),
        (0x4A89, "0x4A89 (SoC)"),
        (0x4856, "0x4856"),
        (0x4857, "0x4857"),
        (0x4858, "0x4858"),
        (0x4859, "0x4859"),
        (0x48AE, "0x48AE"),
        (0x48B4, "0x48B4"),
        (0x48B5, "0x48B5"),
        (0x4969, "0x4969 (energy lifetime?)"),
        (0x496A, "0x496A"),
        (0x4980, "Pack temps (Kelvin×100)"),
        (0x4802, "0x4802"),
    ];
    for &(did, label) in becm_dids {
        let hex = read_hex(&mut conn, BECM, did);
        out.push_str(&format!("  0x{:04X} {:<30} {}\n", did, label, hex));
        eprintln!("  0x{:04X} {}", did, hex);
    }

    // Per-module cell voltages
    out.push_str("\n--- Cell Voltages (0x4B10-0x4B2A) ---\n");
    for did in 0x4B10..=0x4B2Au16 {
        let hex = read_hex(&mut conn, BECM, did);
        let module = did - 0x4B10 + 1;
        out.push_str(&format!("  Mod {:02}: {}\n", module, hex));
    }

    // Module temp candidate
    out.push_str("\n--- 0x480E (217-byte block) ---\n");
    let raw_480e = read_hex(&mut conn, BECM, 0x480E);
    out.push_str(&format!("  {}\n", raw_480e));

    // Cell data 0x4806
    out.push_str("\n--- 0x4806 (216-byte cell data) ---\n");
    let raw_4806 = read_hex(&mut conn, BECM, 0x4806);
    out.push_str(&format!("  {}\n", raw_4806));

    // BECM per-module extended (0x4A30-0x4A52)
    out.push_str("\n--- Per-module min/max (0x4A30-0x4A45) ---\n");
    for did in 0x4A30..=0x4A45u16 {
        let hex = read_hex(&mut conn, BECM, did);
        out.push_str(&format!("  0x{:04X}: {}\n", did, hex));
    }

    // OBC charger status
    out.push_str("\n--- OBC Charger (0x1634) ---\n");
    for &(did, label) in &[
        (0x4803u16, "charge time?"),
        (0xD03C, "charge stats (128B)"),
        (0xD134, "flag"),
        (0xD225, "session log (50B)"),
    ] {
        let hex = read_hex(&mut conn, 0x1634, did);
        out.push_str(&format!("  0x{:04X} {:<25} {}\n", did, label, hex));
    }

    // IEM counters
    out.push_str("\n--- IEM (0x1637) ---\n");
    for &(did, label) in &[
        (0x4A00u16, "torque_tgt (counter)"),
        (0x4A01, "torque_act (counter)"),
        (0x4A02, "speed/status"),
        (0x49DB, "0x49DB"),
        (0x49E2, "0x49E2"),
        (0x49E3, "0x49E3"),
        (0x4A80, "0x4A80 (float)"),
        (0x4A81, "0x4A81 (float)"),
        (0x4A82, "0x4A82 (float)"),
        (0x49C7, "0x49C7"),
    ] {
        let hex = read_hex(&mut conn, 0x1637, did);
        out.push_str(&format!("  0x{:04X} {:<25} {}\n", did, label, hex));
    }

    // IHFA counters
    out.push_str("\n--- IHFA (0x1692) ---\n");
    for &(did, label) in &[
        (0x4A00u16, "torque_tgt (counter)"),
        (0x4A01, "torque_act (counter)"),
        (0x4A02, "speed/status"),
    ] {
        let hex = read_hex(&mut conn, 0x1692, did);
        out.push_str(&format!("  0x{:04X} {:<25} {}\n", did, label, hex));
    }

    // CEM
    out.push_str("\n--- CEM (0x1A01) ---\n");
    for &(did, label) in &[
        (0xF190u16, "VIN"),
        (0x4028, "12V aux charge"),
        (0x4025, "Quiescent current"),
        (0xDD00, "CEM uptime"),
        (0xDD0A, "Key position"),
    ] {
        let hex = read_hex(&mut conn, CEM, did);
        out.push_str(&format!("  0x{:04X} {:<25} {}\n", did, label, hex));
    }

    // DIM
    out.push_str("\n--- DIM (0x1801) ---\n");
    let hex = read_hex(&mut conn, DIM, 0xDD01);
    out.push_str(&format!("  0xDD01 Odometer              {}\n", hex));

    // Save
    std::fs::write(&filename, &out).expect("Failed to write snapshot");
    println!("{}", out);
    eprintln!("\nSaved to {}", filename);

    if extended {
        becm_default_session(&mut conn, "snapshot");
    }
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// `did-scan` subcommand — sweep a range of DIDs on a target ECU.
fn cmd_did_scan(args: &[String]) -> ExitCode {
    let parsed = match parse_did_scan_args(args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("did-scan: {}", msg);
            return ExitCode::FAILURE;
        }
    };

    let ip = match resolve_car_ip(&parsed.mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("did-scan: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("did-scan: {}", e);
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    let ecu = lookup_ecu(parsed.ecu_address);
    let ecu_name = ecu.map_or_else(
        || format!("0x{:04X}", parsed.ecu_address),
        |e| e.short_name.to_string(),
    );
    let range_size = (parsed.end_did as u32) - (parsed.start_did as u32) + 1;
    eprintln!(
        "Scanning {} DIDs on {} (0x{:04X}..=0x{:04X})...",
        range_size, ecu_name, parsed.start_did, parsed.end_did,
    );

    let mut hits: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut errors = 0u32;
    let mut no_data = 0u32;

    for did in parsed.start_did..=parsed.end_did {
        if (did as u32 - parsed.start_did as u32).is_multiple_of(64) && did != parsed.start_did {
            eprint!("\r  progress: 0x{:04X}  ({} hits so far)", did, hits.len());
        }
        match read_data_by_identifier(&mut conn, parsed.ecu_address, did) {
            Ok(data) => {
                hits.push((did, data));
            }
            Err(transport::Error::UdsNegative { nrc, .. }) => {
                // 0x31 requestOutOfRange = DID doesn't exist (expected)
                // 0x33 securityAccessDenied = exists but locked
                // 0x14 responseTooLong = exists but can't read in current session
                if nrc == 0x33 || nrc == 0x14 {
                    eprintln!(
                        "\r  0x{:04X}: NRC 0x{:02X} ({}) — DID exists but access restricted",
                        did,
                        nrc,
                        transport::uds::nrc_name(nrc),
                    );
                }
                no_data += 1;
            }
            Err(_) => {
                errors += 1;
                if errors > 10 {
                    eprintln!("\r  Too many I/O errors, aborting.");
                    break;
                }
            }
        }
    }
    eprintln!(
        "\r  Done. {} hits, {} empty, {} errors.        ",
        hits.len(),
        no_data,
        errors
    );

    conn.stop_keepalive();

    if hits.is_empty() {
        println!(
            "No DIDs responded in range 0x{:04X}..=0x{:04X} on {}.",
            parsed.start_did, parsed.end_did, ecu_name
        );
        return ExitCode::SUCCESS;
    }

    println!();
    println!("  DID     Size  Shape hint                    First bytes");
    println!(
        "  ------  ----  ----------------------------  ----------------------------------------"
    );
    for (did, data) in &hits {
        let known = cma::did::lookup(*did);
        let did_label = known.map_or_else(
            || format!("0x{:04X}", did),
            |d| format!("0x{:04X} ({})", did, d.symbol),
        );
        let shape = classify_response_shape(data.len());
        let hex_preview: String = data
            .iter()
            .take(20)
            .map(|b| format!("{:02X}", b))
            .collect::<Vec<_>>()
            .join(" ");
        let truncated = if data.len() > 20 { "..." } else { "" };
        println!(
            "  {:30}  {:4}  {:28}  {}{}",
            did_label,
            data.len(),
            shape,
            hex_preview,
            truncated,
        );
    }
    println!();
    println!("{} DID(s) responded on {}.", hits.len(), ecu_name);

    ExitCode::SUCCESS
}

/// Classify a response by size into likely data shape for battery DIDs.
fn classify_response_shape(len: usize) -> &'static str {
    match len {
        1 => "single byte (flag/status)",
        2 => "u16 (aggregate value)",
        3..=4 => "u24/u32 (counter/value)",
        5..=8 => "multi-field or timestamp",
        // 27 modules * 2 bytes = 54
        48..=56 => "~27 modules (per-module u16)",
        // 27 modules * 4 bytes = 108 or 24 modules * 2-4 bytes
        96..=112 => "~27 modules (per-module u32)",
        // 288 cells * 2 bytes = 576, 324 cells * 2 bytes = 648
        540..=700 => "~288-324 cells (per-cell u16)",
        // 324 cells * 4 bytes = 1296
        1100..=1400 => "~324 cells (per-cell u32)",
        2000.. => "full pack snapshot",
        _ => "",
    }
}

struct DidScanArgs {
    ecu_address: u16,
    start_did: u16,
    end_did: u16,
    mode: TransportMode,
}

fn parse_did_scan_args(args: &[String]) -> Result<DidScanArgs, String> {
    if args.len() < 4 {
        return Err(
            "expected: <ecu_address> <start_did> <end_did> --ip <addr> | --discover".to_string(),
        );
    }
    let ecu_address =
        parse_hex_u16(&args[0]).map_err(|e| format!("bad ECU address '{}': {}", args[0], e))?;
    let start_did =
        parse_hex_u16(&args[1]).map_err(|e| format!("bad start DID '{}': {}", args[1], e))?;
    let end_did =
        parse_hex_u16(&args[2]).map_err(|e| format!("bad end DID '{}': {}", args[2], e))?;
    if start_did > end_did {
        return Err(format!(
            "start DID 0x{:04X} is greater than end DID 0x{:04X}",
            start_did, end_did
        ));
    }
    let mode = parse_transport_mode(&args[3..])?;
    if let TransportMode::Replay(_) = mode {
        return Err("did-scan requires a live connection (--ip or --discover)".to_string());
    }
    Ok(DidScanArgs {
        ecu_address,
        start_did,
        end_did,
        mode,
    })
}

/// Print a list of resolved DTCs.
fn print_dtc_report(items: &[ResolvedDtc]) {
    if items.is_empty() {
        println!("No DTCs.");
        return;
    }
    println!("Found {} DTC(s):", items.len());
    println!();
    for r in items {
        println!("  {}", format_line(r));
    }
    println!();
    let dict = items
        .iter()
        .filter(|r| r.source == cma::lookup::ResolutionSource::Dictionary)
        .count();
    let cat = items
        .iter()
        .filter(|r| r.source == cma::lookup::ResolutionSource::StandardCategory)
        .count();
    let raw = items
        .iter()
        .filter(|r| r.source == cma::lookup::ResolutionSource::RawOnly)
        .count();
    println!(
        "Descriptions: {} from community dictionary, {} from standard-category fallback, {} unknown.",
        dict, cat, raw
    );
    if cat > 0 {
        println!();
        println!("Codes without specific descriptions can be contributed at");
        println!("docs/dtc-dictionary/ — see CONTRIBUTING.md for the workflow.");
    }
}

fn parse_hex_u8(s: &str) -> Result<u8, String> {
    let s = s.trim_start_matches("0x").trim_start_matches("0X");
    u8::from_str_radix(s, 16).map_err(|e| format!("'{}': {}", s, e))
}

fn parse_hex_u16(s: &str) -> Result<u16, String> {
    let s = s.trim_start_matches("0x").trim_start_matches("0X");
    u16::from_str_radix(s, 16).map_err(|e| format!("'{}': {}", s, e))
}

// ---------------------------------------------------------------------------
// sweep / sweep-diff
// ---------------------------------------------------------------------------

struct SweepArgs {
    ecus: Option<Vec<u16>>,
    ranges: Vec<cma::sweep::DidRange>,
    label: String,
    notes: Option<String>,
    out: Option<String>,
    include_private: bool,
    from: Option<String>,
    parallel: usize,
    batch: usize,
    extended_session: bool,
    mode: TransportMode,
}

/// Parse an ECU given by short name (`BECM`) or hex address (`0x1635`).
fn parse_ecu_ref(s: &str) -> Result<u16, String> {
    match cma::ecu::lookup_by_name(s.trim()) {
        Some(e) => Ok(e.address),
        None => cma::sweep::parse_hex_u16(s),
    }
}

fn parse_sweep_args(args: &[String]) -> Result<SweepArgs, String> {
    let mut ecus = None;
    let mut ranges = Vec::new();
    let mut label = None;
    let mut notes = None;
    let mut out = None;
    let mut include_private = false;
    let mut from = None;
    let mut parallel = cma::sweep::DEFAULT_PARALLEL;
    let mut batch = cma::sweep::DEFAULT_BATCH;
    let mut extended_session = false;
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let val = || {
            args.get(i + 1)
                .ok_or_else(|| format!("{} requires a value", args[i]))
        };
        match args[i].as_str() {
            "--ecu" => {
                let list = val()?
                    .split(',')
                    .map(parse_ecu_ref)
                    .collect::<Result<Vec<u16>, String>>()?;
                ecus = Some(list);
                i += 2;
            }
            "--range" => {
                for r in val()?.split(',') {
                    ranges.push(cma::sweep::DidRange::parse(r.trim())?);
                }
                i += 2;
            }
            "--label" => {
                label = Some(val()?.clone());
                i += 2;
            }
            "--notes" => {
                notes = Some(val()?.clone());
                i += 2;
            }
            "--out" => {
                out = Some(val()?.clone());
                i += 2;
            }
            "--include-private" => {
                include_private = true;
                i += 1;
            }
            "--from" => {
                from = Some(val()?.clone());
                i += 2;
            }
            "--extended-session" => {
                extended_session = true;
                i += 1;
            }
            "--batch" => {
                let v = val()?;
                batch = v.parse().map_err(|e| format!("bad --batch '{v}': {e}"))?;
                if !(1..=16).contains(&batch) {
                    return Err("--batch must be 1-16".to_string());
                }
                i += 2;
            }
            "--parallel" => {
                let v = val()?;
                parallel = v
                    .parse()
                    .map_err(|e| format!("bad --parallel '{v}': {e}"))?;
                if parallel == 0 {
                    return Err("--parallel must be at least 1".to_string());
                }
                if parallel > cma::bus::SAFE_MAX_IN_FLIGHT {
                    return Err(format!(
                        "--parallel is at most {}",
                        cma::bus::SAFE_MAX_IN_FLIGHT
                    ));
                }
                i += 2;
            }
            _ => {
                rest.push(args[i].clone());
                i += 1;
            }
        }
    }
    let label =
        label.ok_or("--label is required (the car's state, e.g. parked, ac-charging, driving)")?;
    if label.is_empty()
        || !label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("--label may only contain letters, digits, '-' and '_'".to_string());
    }
    if from.is_some() && !ranges.is_empty() {
        return Err(
            "--range can't be combined with --from (the baseline decides the DIDs)".to_string(),
        );
    }
    if ranges.is_empty() {
        ranges.push(cma::sweep::DidRange::FULL);
    }
    let mode = parse_transport_mode(&rest)?;
    if matches!(mode, TransportMode::Replay(_)) {
        return Err("sweep requires a live connection (--ip or --discover)".to_string());
    }
    if extended_session && ecus.is_none() {
        return Err(
            "--extended-session needs --ecu, so the ECUs switched are named explicitly".to_string(),
        );
    }
    Ok(SweepArgs {
        ecus,
        ranges,
        label,
        notes,
        out,
        include_private,
        from,
        parallel,
        batch,
        extended_session,
        mode,
    })
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Write atomically (temp file + rename) so an interrupt never leaves a
/// half-written JSON file behind.
fn write_sweep(path: &str, file: &cma::sweep::SweepFile) -> Result<(), String> {
    let json = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    let tmp = format!("{path}.partial");
    std::fs::write(&tmp, json).map_err(|e| format!("writing {tmp}: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("renaming {tmp} to {path}: {e}"))
}

/// `sweep` subcommand — read every DID in a range on every ECU, save as JSON.
fn cmd_sweep(args: &[String]) -> ExitCode {
    use cma::sweep::{self, Flow, SweepFile, SweepOptions};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let parsed = match parse_sweep_args(args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("sweep: {msg}");
            return ExitCode::FAILURE;
        }
    };
    let baseline_plan = match &parsed.from {
        Some(path) => match read_sweep(path) {
            Ok(b) => Some(sweep::ranges_from(&b)),
            Err(e) => {
                eprintln!("sweep: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let created = unix_now();
    let out_path = parsed
        .out
        .clone()
        .unwrap_or_else(|| format!("sweep-{}-{}.json", parsed.label, created));

    let ip = match resolve_car_ip(&parsed.mode) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("sweep: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sweep: {e}");
            return ExitCode::FAILURE;
        }
    };
    conn.start_keepalive();

    let interrupted = Arc::new(AtomicBool::new(false));
    {
        let flag = Arc::clone(&interrupted);
        if let Err(e) = ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst)) {
            eprintln!(
                "sweep: warning: can't install Ctrl-C handler ({e}); \
                 an interrupt will lose the ECU in progress"
            );
        }
    }

    let plan: Vec<(u16, Vec<sweep::DidRange>)> = if let Some(plan) = baseline_plan {
        plan.into_iter()
            .filter(|(ecu, _)| parsed.ecus.as_ref().is_none_or(|l| l.contains(ecu)))
            .collect()
    } else {
        let ecus: Vec<u16> = match &parsed.ecus {
            Some(list) => list.clone(),
            None => {
                eprintln!("Probing ECUs...");
                let mut present = Vec::new();
                probe_each(&mut conn, |r| {
                    if r.present {
                        present.push(r.ecu.address);
                    }
                });
                eprintln!("  {} ECUs present.", present.len());
                present
            }
        };
        ecus.into_iter()
            .map(|e| (e, parsed.ranges.clone()))
            .collect()
    };

    let opts = SweepOptions {
        include_private: parsed.include_private,
        vin: if parsed.include_private {
            None
        } else {
            sweep::read_vin(&mut conn, &[CEM])
        },
    };
    if !parsed.include_private && opts.vin.is_none() {
        eprintln!("  Note: couldn't read the VIN, so VIN-containing payloads can't be detected.");
        eprintln!("        The fixed list of private DIDs is still redacted.");
    }

    let total: u32 = plan.iter().flat_map(|(_, r)| r).map(|r| r.len()).sum();
    eprintln!(
        "Sweeping {} DIDs across {} ECUs{}, saving to {}",
        total,
        plan.len(),
        if parsed.from.is_some() {
            " (DIDs from baseline)"
        } else {
            ""
        },
        out_path
    );
    eprintln!("  Keep the car awake (ignition on). Ctrl-C stops and keeps what was collected.");

    // Optional extended session (opt-in, explicit ECUs only). Every ECU
    // switched here is switched back below, whatever happens in between.
    let mut switched: Vec<u16> = Vec::new();
    if parsed.extended_session {
        for (ecu, _) in &plan {
            let name = lookup_ecu(*ecu)
                .map_or_else(|| format!("0x{ecu:04X}"), |e| e.short_name.to_string());
            match sweep::set_session(&mut conn, *ecu, sweep::SESSION_EXTENDED) {
                Ok(()) => {
                    eprintln!("  {name}: extended session");
                    switched.push(*ecu);
                }
                Err(e) => eprintln!(
                    "  {name}: extended session refused ({e}); sweeping in the default session"
                ),
            }
        }
    }
    let mut notes = parsed.notes.clone();
    if !switched.is_empty() {
        let names: Vec<String> = switched
            .iter()
            .map(|&a| {
                lookup_ecu(a).map_or_else(|| format!("0x{a:04X}"), |e| e.short_name.to_string())
            })
            .collect();
        let tag = format!("extended session on {}", names.join(", "));
        notes = Some(notes.map_or(tag.clone(), |n| format!("{n}; {tag}")));
    }

    let mut file = SweepFile {
        format: sweep::SWEEP_FORMAT_VERSION,
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        created_unix: created,
        label: parsed.label.clone(),
        notes,
        redacted: !parsed.include_private,
        ecus: Vec::new(),
    };
    let mut failure: Option<String> = None;

    if parsed.parallel > 1 || parsed.batch > 1 {
        // Several ECUs at once, one request in flight per ECU.
        eprintln!("  Up to {} ECUs at a time.", parsed.parallel);
        // Batched discovery only on ECUs that pass the check.
        let mut batch_sizes = std::collections::HashMap::new();
        if parsed.batch > 1 {
            let ecus: Vec<u16> = plan.iter().map(|(e, _)| *e).collect();
            let ok = sweep::check_batch_support(&mut conn, &ecus);
            let (yes, no): (Vec<u16>, Vec<u16>) =
                ecus.iter().partition(|e| ok.get(e) == Some(&true));
            let names = |l: &[u16]| {
                l.iter()
                    .map(|&a| {
                        lookup_ecu(a)
                            .map_or_else(|| format!("0x{a:04X}"), |e| e.short_name.to_string())
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            eprintln!(
                "  Batches of {}: {}",
                parsed.batch,
                if yes.is_empty() {
                    "none".into()
                } else {
                    names(&yes)
                }
            );
            if !no.is_empty() {
                eprintln!("  One by one (failed the batch check): {}", names(&no));
            }
            batch_sizes = yes.into_iter().map(|e| (e, parsed.batch)).collect();
        }
        let started = std::time::Instant::now();
        let mut write_err: Option<String> = None;
        sweep::sweep_parallel(
            &mut conn,
            &plan,
            &opts,
            parsed.parallel,
            &batch_sizes,
            |p| {
                let rate = p.done as f64 / started.elapsed().as_secs_f64().max(0.001);
                let eta = if rate > 0.0 {
                    (p.total - p.done.min(p.total)) as f64 / rate
                } else {
                    0.0
                };
                eprint!(
                    "\r  {}/{} ECUs done, {} active  {:5.1} %  {:5} hits  {:5.0} DID/s  ~{:4.0} min left   ",
                    p.finished,
                    p.total_ecus,
                    p.active.len(),
                    100.0 * p.done as f64 / p.total.max(1) as f64,
                    p.hits,
                    rate,
                    eta / 60.0
                );
                if interrupted.load(Ordering::SeqCst) {
                    Flow::Stop
                } else {
                    Flow::Continue
                }
            },
            |e| {
                eprintln!(
                    "\r  {:8} {:5} hits, {:4} restricted, {:3} errors, {:5.1} min{}                              ",
                    e.name,
                    e.hits.len(),
                    e.restricted.len(),
                    e.errors,
                    e.elapsed_ms as f64 / 60000.0,
                    if e.complete { "" } else { "  (incomplete)" },
                );
                file.ecus.push(e);
                if let Err(err) = write_sweep(&out_path, &file) {
                    write_err = Some(err);
                }
            },
        );
        failure = write_err;
    } else {
        for (n, (ecu, ranges)) in plan.iter().enumerate() {
            let ecu = *ecu;
            let per_ecu: u32 = ranges.iter().map(|r| r.len()).sum();
            if interrupted.load(Ordering::SeqCst) {
                break;
            }
            let name = lookup_ecu(ecu)
                .map_or_else(|| format!("0x{ecu:04X}"), |e| e.short_name.to_string());
            let started = std::time::Instant::now();
            let mut done = 0u32;
            let result = sweep::sweep_ecu(&mut conn, ecu, ranges, &opts, |did, hits| {
                if done.is_multiple_of(256) {
                    let rate = done as f64 / started.elapsed().as_secs_f64().max(0.001);
                    let eta = if rate > 0.0 {
                        per_ecu.saturating_sub(done) as f64 / rate
                    } else {
                        0.0
                    };
                    eprint!(
                        "\r  [{}/{}] {:8} 0x{:04X}  {:5} hits  {:4.0} DID/s  ~{:3.0} min left   ",
                        n + 1,
                        plan.len(),
                        name,
                        did,
                        hits,
                        rate,
                        eta / 60.0
                    );
                }
                done += 1;
                if interrupted.load(Ordering::SeqCst) {
                    Flow::Stop
                } else {
                    Flow::Continue
                }
            });
            eprintln!(
                "\r  [{}/{}] {:8} {:5} hits, {:4} restricted, {:3} errors, {:5.1} min{}          ",
                n + 1,
                plan.len(),
                name,
                result.hits.len(),
                result.restricted.len(),
                result.errors,
                result.elapsed_ms as f64 / 60000.0,
                if result.complete {
                    ""
                } else {
                    "  (incomplete)"
                },
            );
            file.ecus.push(result);
            if let Err(e) = write_sweep(&out_path, &file) {
                failure = Some(e);
                break;
            }
        }
    }
    // Back to the default session on every ECU switched above.
    for ecu in &switched {
        let name =
            lookup_ecu(*ecu).map_or_else(|| format!("0x{ecu:04X}"), |e| e.short_name.to_string());
        match sweep::set_session(&mut conn, *ecu, sweep::SESSION_DEFAULT) {
            Ok(()) => eprintln!("  {name}: back to the default session"),
            Err(e) => eprintln!(
                "  {name}: WARNING couldn't switch back ({e}); it returns to the default session by itself shortly"
            ),
        }
    }
    conn.stop_keepalive();
    if let Some(err) = failure {
        eprintln!("sweep: {err}");
        return ExitCode::FAILURE;
    }
    let hits: usize = file.ecus.iter().map(|e| e.hits.len()).sum();
    let known = file
        .ecus
        .iter()
        .flat_map(|e| &e.hits)
        .filter(|h| cma::did::lookup(h.did).is_some())
        .count();
    println!(
        "Saved {} ({} ECUs, {} DIDs answered, {} already in the catalogue).",
        out_path,
        file.ecus.len(),
        hits,
        known
    );
    if interrupted.load(Ordering::SeqCst) {
        println!("Interrupted: the last ECU is marked incomplete.");
    }
    ExitCode::SUCCESS
}

fn read_sweep(path: &str) -> Result<cma::sweep::SweepFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("reading {path}: {e}"))?;
    let file: cma::sweep::SweepFile =
        serde_json::from_str(&text).map_err(|e| format!("parsing {path}: {e}"))?;
    if file.format > cma::sweep::SWEEP_FORMAT_VERSION {
        return Err(format!(
            "{path} uses sweep format {}, this build understands up to {}",
            file.format,
            cma::sweep::SWEEP_FORMAT_VERSION
        ));
    }
    Ok(file)
}

/// Hex with changed bytes wrapped in brackets, e.g. `01 [9A] 00`.
fn hex_marked(data: &[u8], offsets: &[usize], max: usize) -> String {
    let mut s: Vec<String> = data
        .iter()
        .take(max)
        .enumerate()
        .map(|(i, b)| {
            if offsets.contains(&i) {
                format!("[{b:02X}]")
            } else {
                format!("{b:02X}")
            }
        })
        .collect();
    if data.len() > max {
        s.push(format!("… (+{} bytes)", data.len() - max));
    }
    s.join(" ")
}

/// Show the 16-bit big-endian words that changed, as unsigned and signed
/// values — the usual starting point for guessing a scaling.
fn word_hints(a: &[u8], b: &[u8], offsets: &[usize]) -> String {
    let mut words: Vec<usize> = offsets.iter().map(|&o| o & !1).collect();
    words.dedup();
    words
        .iter()
        .filter(|&&w| w + 1 < a.len())
        .take(4)
        .map(|&w| {
            let va = u16::from_be_bytes([a[w], a[w + 1]]);
            let vb = u16::from_be_bytes([b[w], b[w + 1]]);
            format!("@{w}: {va} → {vb} (i16 {} → {})", va as i16, vb as i16)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `sweep-diff` subcommand — compare two sweep files.
fn cmd_sweep_diff(args: &[String]) -> ExitCode {
    use cma::sweep::ChangeKind;

    let mut paths = Vec::new();
    let mut ecu_filter: Option<u16> = None;
    let mut only_unknown = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ecu" => {
                let parsed = args
                    .get(i + 1)
                    .ok_or_else(|| "--ecu requires a value".to_string())
                    .and_then(|v| parse_ecu_ref(v));
                match parsed {
                    Ok(a) => ecu_filter = Some(a),
                    Err(e) => {
                        eprintln!("sweep-diff: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                i += 2;
            }
            "--unknown" => {
                only_unknown = true;
                i += 1;
            }
            p => {
                paths.push(p.to_string());
                i += 1;
            }
        }
    }
    if paths.len() != 2 {
        eprintln!(
            "sweep-diff: expected two sweep files: <a.json> <b.json> [--ecu <name|addr>] [--unknown]"
        );
        return ExitCode::FAILURE;
    }
    let (a, b) = match (read_sweep(&paths[0]), read_sweep(&paths[1])) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("sweep-diff: {e}");
            return ExitCode::FAILURE;
        }
    };

    let (changes, summary) = cma::sweep::diff(&a, &b);
    let changes: Vec<_> = changes
        .into_iter()
        .filter(|c| ecu_filter.is_none_or(|f| c.ecu == f))
        .filter(|c| !only_unknown || cma::did::lookup(c.did).is_none())
        .collect();

    println!(
        "A: {} ({})   B: {} ({})",
        paths[0], a.label, paths[1], b.label
    );
    println!(
        "{} ECUs in common, {} DIDs unchanged, {} not comparable (redacted), {} differ.",
        summary.common_ecus,
        summary.unchanged,
        summary.redacted,
        changes.len()
    );

    let mut current_ecu = None;
    for c in &changes {
        if current_ecu != Some(c.ecu) {
            println!();
            println!("{} (0x{:04X})", c.ecu_name, c.ecu);
            current_ecu = Some(c.ecu);
        }
        let name = cma::did::lookup(c.did).map_or(String::new(), |d| format!(" ({})", d.symbol));
        match &c.kind {
            ChangeKind::Changed { offsets } => {
                let pa = c.a.as_deref().unwrap_or(&[]);
                let pb = c.b.as_deref().unwrap_or(&[]);
                println!(
                    "  0x{:04X}{}  {} of {} bytes changed",
                    c.did,
                    name,
                    offsets.len(),
                    pa.len()
                );
                println!("      A: {}", hex_marked(pa, offsets, 32));
                println!("      B: {}", hex_marked(pb, offsets, 32));
                let hints = word_hints(pa, pb, offsets);
                if !hints.is_empty() {
                    println!("      u16: {hints}");
                }
            }
            ChangeKind::LengthChanged => {
                let la = c.a.as_ref().map_or(0, Vec::len);
                let lb = c.b.as_ref().map_or(0, Vec::len);
                println!("  0x{:04X}{}  length {} → {}", c.did, name, la, lb);
            }
            ChangeKind::OnlyInA => {
                println!(
                    "  0x{:04X}{}  answered only in A ({})",
                    c.did, name, a.label
                )
            }
            ChangeKind::OnlyInB => {
                println!(
                    "  0x{:04X}{}  answered only in B ({})",
                    c.did, name, b.label
                )
            }
        }
    }
    ExitCode::SUCCESS
}

// ---------------------------------------------------------------------------
// software / gps
// ---------------------------------------------------------------------------

/// Connect for a simple live command; prints errors with `cmd:` prefix.
fn connect_live(cmd: &str, args: &[String]) -> Option<transport::connection::Connection> {
    let mode = match parse_transport_mode(args) {
        Ok(TransportMode::Replay(_)) => {
            eprintln!("{cmd}: requires a live connection (--ip or --discover)");
            return None;
        }
        Ok(m) => m,
        Err(e) => {
            eprintln!("{cmd}: {e}");
            return None;
        }
    };
    let ip = resolve_car_ip(&mode)
        .map_err(|e| eprintln!("{cmd}: {e}"))
        .ok()?;
    let mut conn = connect_to_car(ip)
        .map_err(|e| eprintln!("{cmd}: {e}"))
        .ok()?;
    conn.start_keepalive();
    Some(conn)
}

/// `software` subcommand — part numbers and version strings for every ECU.
fn cmd_software(args: &[String]) -> ExitCode {
    let show_serials = args.iter().any(|a| a == "--serials");
    let rest: Vec<String> = args.iter().filter(|a| *a != "--serials").cloned().collect();
    let Some(mut conn) = connect_live("software", &rest) else {
        return ExitCode::FAILURE;
    };

    eprintln!("Finding ECUs (one at a time)...");
    // Only ECUs that answer a one-at-a-time probe (not the whole registry).
    let addresses = cma::probe::present_addresses(&mut conn);
    // One request at a time, CEM and VGM checked before each ECU, stops at
    // the first request that gets no answer (see read_software_guarded).
    let guarded = cma::ident::read_software_guarded(&mut conn, &addresses, |done, total, ecu| {
        let name = cma::ecu::lookup(ecu).map_or("?", |e| e.short_name);
        eprint!("\r  {done}/{total} ECUs, reading {name}...      ");
    });
    eprintln!();
    conn.stop_keepalive();
    if let Some(ref why) = guarded.aborted {
        eprintln!(
            "STOPPED after {} of {} ECUs: {why}.",
            guarded.ecus_done,
            addresses.len()
        );
        eprintln!("Nothing more was sent. Check the car before reading again.");
    }
    let software = guarded.software;

    println!("=== ECU Software ({} ECUs answered) ===", software.len());
    for e in &software {
        println!();
        match &e.description {
            Some(desc) => println!("{} (0x{:04X}) — {}", e.name, e.address, desc),
            None => println!("{} (0x{:04X})", e.name, e.address),
        }
        if let Some(ref d) = e.diag_part {
            println!("  Diagnostic part:  {}", d);
        }
        if let Some(ref h) = e.hw_part {
            println!("  Hardware part:    {}", h);
        }
        for (i, p) in e.sw_parts.iter().enumerate() {
            println!(
                "  {}  {}",
                if i == 0 {
                    "Software parts:"
                } else {
                    "               "
                },
                p
            );
        }
        if show_serials {
            if let Some(ref s) = e.serial {
                println!("  Serial:           {}", s);
            }
        }
        for v in &e.versions {
            println!("  0x{:04X} {:<26} {}", v.did, v.label, v.text);
        }
    }
    if !show_serials {
        println!();
        println!("Serial numbers hidden; add --serials to show them.");
    }
    ExitCode::SUCCESS
}

/// `gps` subcommand — GNSS status and the car's position (TCAM).
fn cmd_gps(args: &[String]) -> ExitCode {
    let Some(mut conn) = connect_live("gps", args) else {
        return ExitCode::FAILURE;
    };
    let gnss = cma::gnss::read_gnss(&mut conn);
    let position = cma::gnss::read_position(&mut conn);
    conn.stop_keepalive();

    println!("=== GNSS (TCAM) ===");
    println!("  This is the car's location: don't share this output.");
    println!();
    match &gnss {
        Some(g) => {
            println!("  Fix:              {}", g.fix_text());
            if let Some(n) = g.satellites_used {
                println!("  Satellites used:  {}", n);
            }
            let systems: Vec<String> = g
                .satellites_in_view
                .iter()
                .map(|s| format!("{} {}", s.system, s.count))
                .collect();
            println!(
                "  In view:          {} ({})",
                g.total_in_view(),
                systems.join(", ")
            );
            if let (Some(h), Some(p), Some(v)) = (g.hdop, g.pdop, g.vdop) {
                println!("  HDOP/PDOP/VDOP:   {:.1} / {:.1} / {:.1}", h, p, v);
            }
            if let Some(ref t) = g.utc {
                println!("  Time (UTC):       {}", t);
            }
            if let (Some(lat), Some(lon)) = (g.lat, g.lon) {
                println!("  Position (NMEA):  {:.6}, {:.6}", lat, lon);
            }
            if let Some(a) = g.altitude_m {
                println!("  Altitude (NMEA):  {:.0} m", a);
            }
            if let Some(s) = g.speed_kmh {
                println!("  Speed:            {:.1} km/h", s);
            }
            println!(
                "  Sentences:        {} valid, {} bad checksum",
                g.valid_sentences, g.checksum_errors
            );
        }
        None => println!("  NMEA buffer (0xFD44): no answer"),
    }
    match &position {
        Some(p) => {
            println!();
            println!(
                "  Position (0xFD45): {:.6}, {:.6}, {:.0} m, at {}",
                p.lat, p.lon, p.asl_m, p.timestamp
            );
        }
        None => println!("  Position (0xFD45): no answer"),
    }
    ExitCode::SUCCESS
}

/// `report` subcommand — read everything and write a Markdown data report.
fn cmd_report(args: &[String]) -> ExitCode {
    use cma::report::{mask_vin, BatterySection, FaultSection, VehicleReport};

    let mut out: Option<String> = None;
    let mut show_vin = false;
    let mut faults = true;
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                out = args.get(i + 1).cloned();
                i += 2;
            }
            "--show-vin" => {
                show_vin = true;
                i += 1;
            }
            "--no-faults" => {
                faults = false;
                i += 1;
            }
            other => {
                rest.push(other.to_string());
                i += 1;
            }
        }
    }
    let Some(mut conn) = connect_live("report", &rest) else {
        return ExitCode::FAILURE;
    };
    // Only ECUs that answer a one-at-a-time probe (not the whole registry).
    let addresses = cma::probe::present_addresses(&mut conn);

    eprintln!("Reading vehicle data...");
    let vin = read_data_by_identifier(&mut conn, CEM, 0xF190)
        .ok()
        .map(|d| String::from_utf8_lossy(&d).trim().to_string())
        .filter(|v| !v.is_empty())
        .map(|v| if show_vin { v } else { mask_vin(&v) });
    let clock = cma::trip::read_dim_clock(&mut conn);
    let trip = Some(cma::trip::read_trip_computer(&mut conn))
        .filter(|t| *t != cma::trip::TripComputer::default());
    let odometer = Some(cma::odometer::read_odometers(&mut conn, &addresses))
        .filter(|o| !o.readings.is_empty());

    eprintln!("Reading battery...");
    let module_read = cma::battery::read_module_voltages(&mut conn);
    let (cells, layout) = cma::battery::read_cells(&mut conn, module_read.module_cells());
    let temps_raw = cma::fastread::BatchReader::new(decode::MODULE_TEMP_DIDS.map(|d| (BECM, d)))
        .read(&mut conn);
    let mut module_temps = decode::PackModuleTemps::default();
    for did in decode::MODULE_TEMP_DIDS {
        module_temps.pairs.push(
            temps_raw
                .get(&(BECM, did))
                .and_then(|d| decode::decode_module_temps(d).ok())
                .unwrap_or([None, None]),
        );
    }
    let soh_pct = read_data_by_identifier(&mut conn, BECM, 0x496D)
        .ok()
        .and_then(|d| decode::decode_hvsoh(&d).ok());
    let soc_pct = read_u16_from(&mut conn, BECM, 0x4A89).map(|v| v as f32 / 14.75);
    let battery = BatterySection {
        soh_pct,
        soc_pct,
        cells,
        layout: Some(layout),
        module_temps: (module_temps.count() > 0).then_some(module_temps),
    };

    eprintln!("Reading charging, drive units, consumption...");
    let charging = Some(cma::charging::read_charge_stats(&mut conn))
        .filter(|c| *c != cma::charging::ChargeStats::default());
    let drive_units = cma::drive_usage::read_drive_usage(&mut conn);
    let learned = cma::consumption::read_learned_consumption(&mut conn);

    eprintln!("Reading software versions (one at a time, stops on trouble)...");
    let guarded = cma::ident::read_software_guarded(&mut conn, &addresses, |_, _, _| {});
    if let Some(ref why) = guarded.aborted {
        eprintln!("STOPPED: {why}. Nothing more is read; check the car.");
        conn.stop_keepalive();
        return ExitCode::FAILURE;
    }
    let software = guarded.software;
    let ihu = cma::ihu::read_ihu(&mut conn);
    let build_options = cma::build_options::read_build_options(&mut conn);
    let tcam = cma::tcam::read_tcam(&mut conn);

    let faults = if faults {
        eprintln!("Reading fault codes...");
        let mut probe_results = Vec::new();
        probe_each(&mut conn, |r| probe_results.push(r));
        let mut section = FaultSection::default();
        for r in probe_results
            .iter()
            .filter(|r| r.present && r.ecu.supports_dtc)
        {
            if let Ok(dtcs) = read_dtc_by_status_mask(&mut conn, r.ecu.address, 0x20) {
                section.ecus_read += 1;
                section.codes.extend(
                    dtcs.into_iter()
                        .map(|d| resolve(d.raw, d.status, Some(r.ecu))),
                );
            }
        }
        Some(section)
    } else {
        None
    };
    conn.stop_keepalive();

    let created = clock.map_or_else(|| format!("unix time {}", unix_now()), |c| c.to_string());
    let report = VehicleReport {
        created,
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        vin,
        clock,
        odometer,
        trip,
        battery: Some(battery),
        charging,
        drive_units,
        learned,
        software,
        ihu,
        build_options,
        tcam,
        faults,
    };
    let path = out.unwrap_or_else(|| format!("report-{}.md", unix_now()));
    match std::fs::write(&path, report.to_markdown()) {
        Ok(()) => {
            println!("Wrote {path}");
            if !show_vin {
                println!("(VIN masked; add --show-vin to include it.)");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("report: writing {path}: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an owned argument vector from string literals.
    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// Unwrap the error of a result whose Ok type has no `Debug`.
    fn err<T>(r: Result<T, String>) -> String {
        match r {
            Ok(_) => panic!("expected an error"),
            Err(e) => e,
        }
    }

    // --- parse_hex_u8 / parse_hex_u16 ---

    #[test]
    fn hex_u8_accepts_with_and_without_prefix() {
        // Both prefix spellings and bare hex parse to the same byte.
        assert_eq!(parse_hex_u8("0x2F"), Ok(0x2F));
        assert_eq!(parse_hex_u8("0X2f"), Ok(0x2F));
        assert_eq!(parse_hex_u8("ff"), Ok(0xFF));
    }

    #[test]
    fn hex_u8_rejects_overflow_and_garbage() {
        // Out-of-range and non-hex input are errors naming the input.
        assert!(parse_hex_u8("100").is_err());
        assert!(parse_hex_u8("zz").unwrap_err().contains("'zz'"));
        assert!(parse_hex_u8("").is_err());
    }

    #[test]
    fn hex_u16_accepts_with_and_without_prefix() {
        // DoIP addresses and DIDs parse in every accepted spelling.
        assert_eq!(parse_hex_u16("0x1A01"), Ok(0x1A01));
        assert_eq!(parse_hex_u16("0Xf190"), Ok(0xF190));
        assert_eq!(parse_hex_u16("1635"), Ok(0x1635));
    }

    #[test]
    fn hex_u16_rejects_overflow_and_garbage() {
        // Five hex digits overflow; non-hex is reported with the input.
        assert!(parse_hex_u16("0x10000").is_err());
        assert!(parse_hex_u16("0xG1").unwrap_err().contains("'G1'"));
    }

    // --- parse_ecu_ref ---

    #[test]
    fn ecu_ref_accepts_names_case_insensitively() {
        // Short names resolve through the ECU registry.
        assert_eq!(parse_ecu_ref("CEM"), Ok(0x1A01));
        assert_eq!(parse_ecu_ref("becm"), Ok(0x1635));
        assert_eq!(parse_ecu_ref(" BECM "), Ok(0x1635));
    }

    #[test]
    fn ecu_ref_accepts_hex_addresses() {
        // Anything that isn't a known name is parsed as hex.
        assert_eq!(parse_ecu_ref("0x1A01"), Ok(0x1A01));
        assert_eq!(parse_ecu_ref("1635"), Ok(0x1635));
    }

    #[test]
    fn ecu_ref_rejects_unknown_name() {
        // An unknown name that isn't hex either is an error.
        assert!(parse_ecu_ref("NOPE").is_err());
    }

    // --- parse_transport_mode ---

    #[test]
    fn transport_mode_replay_and_ip() {
        // --replay and --ip carry their value through.
        match parse_transport_mode(&args(&["--replay", "c.bin"])) {
            Ok(TransportMode::Replay(p)) => assert_eq!(p, "c.bin"),
            _ => panic!("expected Replay"),
        }
        match parse_transport_mode(&args(&["--ip", "169.254.1.2"])) {
            Ok(TransportMode::Live(a)) => assert_eq!(a, "169.254.1.2"),
            _ => panic!("expected Live"),
        }
    }

    #[test]
    fn transport_mode_discover_with_and_without_interface() {
        // --discover defaults to no interface; --interface may come before or after.
        match parse_transport_mode(&args(&["--discover"])) {
            Ok(TransportMode::Discover { interface: None }) => {}
            _ => panic!("expected Discover without interface"),
        }
        match parse_transport_mode(&args(&["--interface", "10.0.0.1", "--discover"])) {
            Ok(TransportMode::Discover {
                interface: Some(ip),
            }) => {
                assert_eq!(ip, Ipv4Addr::new(10, 0, 0, 1))
            }
            _ => panic!("expected Discover with interface"),
        }
    }

    #[test]
    fn transport_mode_last_mode_wins() {
        // Repeated mode flags: the last one is used.
        match parse_transport_mode(&args(&["--replay", "a.bin", "--ip", "1.2.3.4"])) {
            Ok(TransportMode::Live(a)) => assert_eq!(a, "1.2.3.4"),
            _ => panic!("expected Live"),
        }
    }

    #[test]
    fn transport_mode_errors() {
        // Missing mode, missing values, stray args and misuse of --interface.
        assert!(err(parse_transport_mode(&[])).starts_with("expected --replay"));
        assert_eq!(
            err(parse_transport_mode(&args(&["--replay"]))),
            "--replay requires a path"
        );
        assert_eq!(
            err(parse_transport_mode(&args(&["--ip"]))),
            "--ip requires an address"
        );
        assert_eq!(
            err(parse_transport_mode(&args(&["--interface"]))),
            "--interface requires an IP address"
        );
        assert!(err(parse_transport_mode(&args(&[
            "--discover",
            "--interface",
            "x"
        ])))
        .starts_with("bad --interface address 'x'"));
        assert_eq!(
            err(parse_transport_mode(&args(&["--bogus"]))),
            "unexpected argument: --bogus"
        );
        assert_eq!(
            err(parse_transport_mode(&args(&[
                "--ip",
                "1.2.3.4",
                "--interface",
                "10.0.0.1"
            ]))),
            "--interface is only valid with --discover"
        );
    }

    // --- parse_did_scan_args ---

    #[test]
    fn did_scan_args_valid() {
        // ECU, DID range and live mode are all parsed.
        let a = parse_did_scan_args(&args(&["1635", "0x4000", "4FFF", "--discover"]))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            (a.ecu_address, a.start_did, a.end_did),
            (0x1635, 0x4000, 0x4FFF)
        );
        assert!(matches!(
            a.mode,
            TransportMode::Discover { interface: None }
        ));
    }

    #[test]
    fn did_scan_args_errors() {
        // Too few args, bad hex, reversed range and replay mode are rejected.
        assert!(err(parse_did_scan_args(&args(&["1635", "4000", "4FFF"]))).starts_with("expected:"));
        assert!(err(parse_did_scan_args(&args(&[
            "zz",
            "4000",
            "4FFF",
            "--discover"
        ])))
        .starts_with("bad ECU address 'zz'"));
        assert!(err(parse_did_scan_args(&args(&[
            "1635",
            "x",
            "4FFF",
            "--discover"
        ])))
        .starts_with("bad start DID 'x'"));
        assert!(err(parse_did_scan_args(&args(&[
            "1635",
            "4000",
            "y",
            "--discover"
        ])))
        .starts_with("bad end DID 'y'"));
        assert_eq!(
            err(parse_did_scan_args(&args(&[
                "1635",
                "5000",
                "4000",
                "--discover"
            ]))),
            "start DID 0x5000 is greater than end DID 0x4000"
        );
        assert_eq!(
            err(parse_did_scan_args(&args(&[
                "1635", "4000", "4FFF", "--replay", "c.bin"
            ]))),
            "did-scan requires a live connection (--ip or --discover)"
        );
    }

    // --- parse_sweep_args ---

    #[test]
    fn sweep_args_defaults() {
        // Only --label and a mode given: full range, default concurrency, no options.
        let a = parse_sweep_args(&args(&["--label", "parked", "--discover"]))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(a.label, "parked");
        assert!(a.ecus.is_none());
        assert_eq!(a.ranges, vec![cma::sweep::DidRange::FULL]);
        assert_eq!(a.parallel, cma::sweep::DEFAULT_PARALLEL);
        assert_eq!(a.batch, cma::sweep::DEFAULT_BATCH);
        assert!(!a.include_private && !a.extended_session);
        assert!(a.notes.is_none() && a.out.is_none() && a.from.is_none());
    }

    #[test]
    fn sweep_args_all_options() {
        // Every option is parsed, including comma lists of ECUs and ranges.
        let a = parse_sweep_args(&args(&[
            "--ecu",
            "CEM,0x1635",
            "--range",
            "0x4000-0x40FF, F190",
            "--label",
            "ac-charging",
            "--notes",
            "n",
            "--out",
            "o.json",
            "--include-private",
            "--extended-session",
            "--batch",
            "4",
            "--parallel",
            "2",
            "--ip",
            "1.2.3.4",
        ]))
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(a.ecus, Some(vec![0x1A01, 0x1635]));
        assert_eq!(a.ranges.len(), 2);
        assert_eq!((a.ranges[0].start, a.ranges[0].end), (0x4000, 0x40FF));
        assert_eq!((a.ranges[1].start, a.ranges[1].end), (0xF190, 0xF190));
        assert_eq!(a.notes.as_deref(), Some("n"));
        assert_eq!(a.out.as_deref(), Some("o.json"));
        assert!(a.include_private && a.extended_session);
        assert_eq!((a.batch, a.parallel), (4, 2));
        assert!(matches!(a.mode, TransportMode::Live(_)));
    }

    #[test]
    fn sweep_args_from_baseline() {
        // --from is accepted without --range.
        let a = parse_sweep_args(&args(&["--from", "b.json", "--label", "x", "--discover"]))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(a.from.as_deref(), Some("b.json"));
    }

    #[test]
    fn sweep_args_errors() {
        // Each validation rule produces its own message.
        let e = |v: &[&str]| err(parse_sweep_args(&args(v)));
        assert!(e(&["--discover"]).starts_with("--label is required"));
        assert!(e(&["--label", "a b", "--discover"]).starts_with("--label may only contain"));
        assert!(e(&["--label", "", "--discover"]).starts_with("--label may only contain"));
        assert_eq!(e(&["--label"]), "--label requires a value");
        assert!(
            e(&["--label", "x", "--batch", "0", "--discover"]).starts_with("--batch must be 1-16")
        );
        assert!(
            e(&["--label", "x", "--batch", "17", "--discover"]).starts_with("--batch must be 1-16")
        );
        assert!(e(&["--label", "x", "--batch", "q", "--discover"]).starts_with("bad --batch 'q'"));
        assert_eq!(
            e(&["--label", "x", "--parallel", "0", "--discover"]),
            "--parallel must be at least 1"
        );
        assert!(e(&["--label", "x", "--parallel", "8", "--discover"])
            .starts_with("--parallel is at most 4"));
        assert!(
            e(&["--label", "x", "--parallel", "-1", "--discover"]).starts_with("bad --parallel")
        );
        assert!(e(&[
            "--label",
            "x",
            "--from",
            "b",
            "--range",
            "F190",
            "--discover"
        ])
        .starts_with("--range can't be combined with --from"));
        assert!(e(&["--label", "x", "--range", "5000-4000", "--discover"]).contains("is after end"));
        assert!(e(&["--label", "x", "--ecu", "NOPE", "--discover"]).contains("NOPE"));
        assert_eq!(
            e(&["--label", "x", "--replay", "c.bin"]),
            "sweep requires a live connection (--ip or --discover)"
        );
        assert!(e(&["--label", "x", "--extended-session", "--discover"])
            .starts_with("--extended-session needs --ecu"));
        assert!(e(&["--label", "x"]).starts_with("expected --replay"));
    }

    // --- small formatting helpers ---

    #[test]
    fn classify_response_shape_buckets() {
        // Representative lengths fall in the documented buckets.
        assert_eq!(classify_response_shape(1), "single byte (flag/status)");
        assert_eq!(classify_response_shape(2), "u16 (aggregate value)");
        assert_eq!(classify_response_shape(54), "~27 modules (per-module u16)");
        assert_eq!(
            classify_response_shape(576),
            "~288-324 cells (per-cell u16)"
        );
        assert_eq!(classify_response_shape(5000), "full pack snapshot");
        assert_eq!(classify_response_shape(0), "");
        assert_eq!(classify_response_shape(20), "");
    }

    #[test]
    fn hex_marked_brackets_changed_bytes_and_truncates() {
        // Changed offsets are bracketed; bytes past `max` are summarised.
        assert_eq!(hex_marked(&[0x01, 0x9A, 0x00], &[1], 8), "01 [9A] 00");
        assert_eq!(hex_marked(&[1, 2, 3, 4], &[], 2), "01 02 … (+2 bytes)");
        assert_eq!(hex_marked(&[], &[], 4), "");
    }

    #[test]
    fn word_hints_shows_changed_be_words() {
        // Offsets snap to the even word start; unsigned and signed views shown.
        let a = [0x00, 0x01, 0xFF, 0xFF];
        let b = [0x00, 0x02, 0x00, 0x00];
        assert_eq!(
            word_hints(&a, &b, &[1, 2, 3]),
            "@0: 1 → 2 (i16 1 → 2), @2: 65535 → 0 (i16 -1 → 0)"
        );
        // A trailing odd byte has no full word and is skipped.
        assert_eq!(word_hints(&[1, 2, 3], &[1, 2, 4], &[2]), "");
    }
}
