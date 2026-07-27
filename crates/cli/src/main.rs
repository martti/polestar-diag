//! Command-line interface for polestar-diag.
//!
//! Subcommands:
//!
//! - `show` — decode DTCs given on the command line (offline).
//! - `scan` — enumerate ECUs and read their DTCs.
//! - `probe` — list which ECUs are present on the bus.
//! - `did-scan` — sweep a range of DIDs on a target ECU, reporting which
//!   ones return data. Used for discovering undocumented battery/EV DIDs.

use std::env;
use std::net::{IpAddr, Ipv4Addr};
use std::process::ExitCode;
use std::time::Duration;

use cma::decode::{
    self, PackCellVoltages, TEMP_BAND_CENTRES_C,
};
use cma::lookup::{format_line, resolve, ResolvedDtc};
use cma::lookup_ecu;
use cma::probe::{probe_each, EcuProbeResult, ProbeFailure};
use transport::connection::Connection;
use transport::discovery;
use transport::mock::{Corpus, MockTransport};
use transport::uds::{
    read_data_by_identifier, read_dtc_by_status_mask, read_dtc_extended_data,
    read_dtc_snapshot,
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
    eprintln!("OPTIONS:");
    eprintln!("    --interface <ip>   Bind discovery to this IP (default: auto-detect");
    eprintln!("                       link-local 169.254.x.x interface)");
}

/// `show` subcommand — decode DTCs given on the command line.
fn cmd_show(args: &[String]) -> ExitCode {
    if args.len() < 5 || (args.len() - 1) % 4 != 0 {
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

    println!("Probed {} ECUs: {} present, {} absent", results.len(), present, absent);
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
                let val = args.get(i + 1).ok_or("--interface requires an IP address")?;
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
        Some(TransportMode::Discover { .. }) => {
            Ok(TransportMode::Discover { interface })
        }
        Some(other) => {
            if interface.is_some() {
                return Err("--interface is only valid with --discover".to_string());
            }
            Ok(other)
        }
        None => Err("expected --replay <corpus.bin>, --ip <car-address>, or --discover".to_string()),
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
    println!("--- Cell Voltages (27 modules x 4 cell groups) ---");
    println!();
    let mut pack = PackCellVoltages {
        modules: Vec::with_capacity(decode::MODULE_COUNT),
    };
    let mut read_errors = 0;
    for did in decode::MODULE_VOLTAGE_DID_START..=decode::MODULE_VOLTAGE_DID_END {
        match read_data_by_identifier(&mut conn, BECM, did) {
            Ok(data) => match decode::decode_module_cell_voltages(&data) {
                Ok(mv) => pack.modules.push(mv),
                Err(e) => {
                    eprintln!("  Module {} (0x{:04X}): decode error: {}", pack.modules.len() + 1, did, e);
                    read_errors += 1;
                }
            },
            Err(e) => {
                eprintln!("  Module {} (0x{:04X}): read error: {}", pack.modules.len() + 1, did, e);
                read_errors += 1;
            }
        }
    }

    if !pack.modules.is_empty() {
        println!(
            "  {:>6}  {:>7}  {:>7}  {:>7}  {:>7}  {:>5}",
            "Module", "Cell 1", "Cell 2", "Cell 3", "Cell 4", "Delta"
        );
        println!(
            "  {:>6}  {:>7}  {:>7}  {:>7}  {:>7}  {:>5}",
            "------", "------", "------", "------", "------", "-----"
        );
        for (i, m) in pack.modules.iter().enumerate() {
            println!(
                "  {:>6}  {:>5} mV {:>5} mV {:>5} mV {:>5} mV {:>3} mV",
                i + 1,
                m.cells_mv[0],
                m.cells_mv[1],
                m.cells_mv[2],
                m.cells_mv[3],
                m.delta_mv(),
            );
        }
        println!();
        println!("  Pack summary:");
        println!("    Cells read:     {} of 108", pack.modules.len() * 4);
        println!("    Min cell:       {} mV", pack.pack_min_mv());
        println!("    Max cell:       {} mV", pack.pack_max_mv());
        println!("    Average:        {} mV", pack.pack_avg_mv());
        println!("    Pack delta:     {} mV", pack.pack_delta_mv());
        println!(
            "    Est. pack V:    {:.1} V",
            pack.estimated_pack_voltage()
        );
    }
    if read_errors > 0 {
        println!("    Read errors:    {}", read_errors);
    }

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
                    println!(
                        "  {:>4}°C  {:>6}  {}",
                        TEMP_BAND_CENTRES_C[i], count, bar,
                    );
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
                for (i, field) in rec.records.iter().enumerate() {
                    if !field.is_empty() {
                        let label = match i {
                            0 => "  Build record:      ",
                            _ => "                      ",
                        };
                        println!("{} {}", label, field);
                    }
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
        ("DIM ", DIM,    0xEE98),
        ("CEM ", CEM,    0xDD01),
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

    println!("Found {} DTC(s). Reading snapshot and extended data...\n", dtc_list.len());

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
            .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' })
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
    println!("      DTC echo: {:02X} {:02X} {:02X}", data[1], data[2], data[3]);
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
                println!("      DID 0x{:04X} ({}) at offset {}", did, d.symbol, offset);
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
    println!("      DTC echo: {:02X} {:02X} {:02X}", data[1], data[2], data[3]);
    println!("      Status: 0x{:02X}", data[4]);
    if data.len() > 5 {
        println!("    Extended records ({} bytes):", data.len() - 5);
        let payload = &data[5..];
        // Each extended record: [record_number, data...]
        // Common records: 0x01 = occurrence counter, 0x02 = aging counter
        if !payload.is_empty() {
            println!("      Record 0x{:02X}: {} bytes", payload[0], payload.len() - 1);
            // If first record is 1 byte, it's likely the occurrence counter
            if payload.len() >= 2 {
                println!("      First data byte: {} (0x{:02X})", payload[1], payload[1]);
            }
        }
    }
}

/// `live` subcommand — read all key DIDs from the community catalog.
/// Read a DID and decode as u16 BE
fn read_u16_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<u16> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 2 { Some(u16::from_be_bytes([d[0], d[1]])) } else { None }
    })
}
/// Read a DID and decode as i16 BE
fn read_i16_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<i16> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 2 { Some(i16::from_be_bytes([d[0], d[1]])) } else { None }
    })
}
/// Read a DID and decode as u32 BE
fn read_u32_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<u32> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 4 { Some(u32::from_be_bytes([d[0], d[1], d[2], d[3]])) } else { None }
    })
}
/// Read a DID and decode as i32 BE
fn read_i32_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<i32> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 4 { Some(i32::from_be_bytes([d[0], d[1], d[2], d[3]])) } else { None }
    })
}
/// Read a DID and decode as f32 BE (IEEE 754)
fn read_f32_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<f32> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| {
        if d.len() >= 4 { Some(f32::from_be_bytes([d[0], d[1], d[2], d[3]])) } else { None }
    })
}
/// Read a DID and return raw u8
fn read_u8_from(conn: &mut transport::connection::Connection, ecu: u16, did: u16) -> Option<u8> {
    read_data_by_identifier(conn, ecu, did).ok().and_then(|d| d.first().copied())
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
    let _read_u16 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<u16> {
        read_data_by_identifier(c, ecu, did).ok().and_then(|d| {
            if d.len() >= 2 { Some(u16::from_be_bytes([d[0], d[1]])) } else { None }
        })
    };
    let _read_i16 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<i16> {
        read_data_by_identifier(c, ecu, did).ok().and_then(|d| {
            if d.len() >= 2 { Some(i16::from_be_bytes([d[0], d[1]])) } else { None }
        })
    };
    let _read_u32 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<u32> {
        read_data_by_identifier(c, ecu, did).ok().and_then(|d| {
            if d.len() >= 4 { Some(u32::from_be_bytes([d[0], d[1], d[2], d[3]])) } else { None }
        })
    };
    let _read_i8 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<i8> {
        read_data_by_identifier(c, ecu, did).ok().and_then(|d| d.first().map(|&b| b as i8))
    };
    let _read_u8 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> Option<u8> {
        read_data_by_identifier(c, ecu, did).ok().and_then(|d| d.first().copied())
    };

    println!("=== Live Data ===");
    println!();

    // Scalings verified against community PID references and physics cross-checks.

    // --- BECM (0x1635) — HV Battery ---
    println!("--- BECM · HV Battery (0x1635) ---");
    let fmt = |label: &str, val: Option<String>| {
        println!("  {:<28} {}", label, val.unwrap_or_else(|| "—".into()));
    };

    fmt("HV Battery voltage", read_u16_from(&mut conn, BECM, 0x4803).map(|v| format!("{} V", v)));
    fmt("HV Battery current", read_u16_from(&mut conn, BECM, 0x4802).map(|v| format!("{:.1} A", v as f32 * 0.1)));
    fmt("HV Battery SoC (0x4028)", read_u16_from(&mut conn, BECM, 0x4028).map(|v| format!("{:.1} %", v as f32 * 656.02 / 1000.0)));
    fmt("HV Battery SoC (0x4A89)", read_u16_from(&mut conn, BECM, 0x4A89).map(|v| format!("{:.1} %", v as f32 / 14.75)));
    fmt("HV Battery SoH", read_data_by_identifier(&mut conn, BECM, 0x496D).ok().and_then(|d| {
        if d.len() >= 4 { Some(format!("{:.2} %", u16::from_be_bytes([d[2], d[3]]) as f32 * 0.01)) } else { None }
    }));
    fmt("Cell voltages sum", read_u16_from(&mut conn, BECM, 0x497C).map(|v| format!("{:.2} V", v as f32 * 0.01)));
    fmt("Actual power", read_i16_from(&mut conn, BECM, 0x4A88).map(|v| format!("{} kW", v)));
    fmt("Coolant inlet temp", read_u16_from(&mut conn, BECM, 0x4804).map(|v| format!("{:.1} °C", v as f32 * 0.1)));
    fmt("Coolant outlet temp", read_u16_from(&mut conn, BECM, 0x4990).map(|v| format!("{:.1} °C", v as f32 * 0.1)));
    fmt("Contactor voltage", read_u16_from(&mut conn, BECM, 0x4857).map(|v| format!("{:.1} V", v as f32 * 0.1)));
    fmt("Voltage at IHFA fuse", read_u16_from(&mut conn, BECM, 0x4858).map(|v| format!("{:.1} V", v as f32 * 0.1)));
    fmt("Voltage at IEM fuse", read_u16_from(&mut conn, BECM, 0x4859).map(|v| format!("{:.1} V", v as f32 * 0.1)));
    fmt("Neg contactor voltage", read_u16_from(&mut conn, BECM, 0x4A58).map(|v| format!("{:.1} V", v as f32 * 0.1)));
    fmt("Fuse DC charging voltage", read_u16_from(&mut conn, BECM, 0x498B).map(|v| format!("{:.1} V", v as f32 * 0.1)));
    fmt("Charge power limit", read_data_by_identifier(&mut conn, BECM, 0x489C).ok().and_then(|d| {
        if d.len() >= 3 { Some(format!("{:.1} kW", u32::from_be_bytes([0, d[0], d[1], d[2]]) as f32 * 2.56 / 10000.0)) } else { None }
    }));
    fmt("Discharge power limit", read_data_by_identifier(&mut conn, BECM, 0x489E).ok().and_then(|d| {
        if d.len() >= 3 { Some(format!("{:.1} kW", u32::from_be_bytes([0, d[0], d[1], d[2]]) as f32 * 2.56 / 10000.0)) } else { None }
    }));
    fmt("12V supply voltage", read_u16_from(&mut conn, BECM, 0xF442).map(|v| format!("{:.3} V", v as f32 / 1000.0)));

    // --- IEM (0x1637) — ERAD Inverter ---
    println!();
    println!("--- IEM · ERAD Inverter (0x1637) ---");
    fmt("Winding temp #1", read_i32_from(&mut conn, 0x1637, 0x4A00).map(|v| format!("{:.1} °C", v as f32 * 0.1)));
    fmt("Winding temp #2", read_i32_from(&mut conn, 0x1637, 0x4A01).map(|v| format!("{:.1} °C", v as f32 * 0.1)));
    fmt("ERAD motor speed", read_i32_from(&mut conn, 0x1637, 0x4A0E).map(|v| format!("{:.1} rpm", v as f32 * 0.1)));
    fmt("HV System voltage", read_u16_from(&mut conn, 0x1637, 0x985C).map(|v| format!("{:.1} V", v as f32 * 0.25)));
    fmt("HV System current", read_u16_from(&mut conn, 0x1637, 0x9861).map(|v| format!("{:.1} A", v as f32 * 0.1 + 40.0)));
    fmt("Drivetrain coolant", read_data_by_identifier(&mut conn, 0x1637, 0x985E).ok().and_then(|d| {
        if d.len() >= 8 {
            let t_in = i32::from_be_bytes([d[0], d[1], d[2], d[3]]) - 40;
            let t_out = i32::from_be_bytes([d[4], d[5], d[6], d[7]]) - 40;
            Some(format!("{} / {} °C (in/out)", t_in, t_out))
        } else { None }
    }));
    fmt("Vehicle speed", read_u8_from(&mut conn, 0x1637, 0xF40D).map(|v| format!("{} km/h", v)));
    fmt("Total distance", read_data_by_identifier(&mut conn, 0x1637, 0xDD01).ok().and_then(|d| {
        if d.len() >= 3 { Some(format!("{} km", u32::from_be_bytes([0, d[0], d[1], d[2]]))) } else { None }
    }));

    // --- IHFA (0x1692) — HV Front Axle ---
    println!();
    println!("--- IHFA · HV Front Axle (0x1692) ---");
    fmt("EFAD Torque", read_i32_from(&mut conn, 0x1692, 0x49D4).map(|v| format!("{:.1} Nm", (v - 1024) as f64 * 0.1)));
    fmt("HV System voltage", read_u16_from(&mut conn, 0x1692, 0x985C).map(|v| format!("{:.1} V", v as f32 * 0.25)));
    fmt("HV System current", read_u16_from(&mut conn, 0x1692, 0x9861).map(|v| format!("{:.1} A", v as f32 * 0.1 + 40.0)));
    fmt("Drivetrain coolant", read_data_by_identifier(&mut conn, 0x1692, 0x985E).ok().and_then(|d| {
        if d.len() >= 8 {
            let t_in = i32::from_be_bytes([d[0], d[1], d[2], d[3]]) - 40;
            let t_out = i32::from_be_bytes([d[4], d[5], d[6], d[7]]) - 40;
            Some(format!("{} / {} °C (in/out)", t_in, t_out))
        } else { None }
    }));

    // --- ECM (0x1630) — Thermal Management ---
    println!();
    println!("--- ECM · Thermal Management (0x1630) ---");
    fmt("Compressor inlet temp", read_u16_from(&mut conn, 0x1630, 0xEE36).map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)));
    fmt("Compressor outlet temp", read_u16_from(&mut conn, 0x1630, 0xEE38).map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)));
    fmt("Condenser outlet temp", read_u16_from(&mut conn, 0x1630, 0xEE40).map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)));
    fmt("Battery cooling temp", read_u16_from(&mut conn, 0x1630, 0xEE46).map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)));
    fmt("Heat exchanger outlet", read_u16_from(&mut conn, 0x1630, 0xEE47).map(|v| format!("{:.1} °C", v as f32 * 0.1 - 273.14)));
    fmt("Compressor inlet P", read_f32_from(&mut conn, 0x1630, 0xEE30).map(|v| format!("{:.1} hPa", v)));
    fmt("Compressor outlet P", read_f32_from(&mut conn, 0x1630, 0xEE37).map(|v| format!("{:.1} hPa", v)));
    fmt("A/C coolant temp", read_f32_from(&mut conn, 0x1630, 0xEE6F).map(|v| format!("{:.1} °C", v)));
    fmt("Cooling fan #1 speed", read_u16_from(&mut conn, 0x1630, 0xEE62).map(|v| format!("{:.1} %", v as f32 * 0.01)));

    // --- VCU1 (0x1602) — Climate / Pumps ---
    println!();
    println!("--- VCU1 · Climate (0x1602) ---");
    fmt("A/C compressor speed", read_data_by_identifier(&mut conn, 0x1602, 0x032F).ok().and_then(|d| {
        if d.len() > 2 { Some(format!("{} rpm", d[2] as u16 * 50)) } else { None }
    }));
    fmt("A/C compressor status", read_data_by_identifier(&mut conn, 0x1602, 0x032F).ok().and_then(|d| {
        if d.len() > 3 { Some(format!("{}", d[3])) } else { None }
    }));
    fmt("A/C compressor voltage", read_data_by_identifier(&mut conn, 0x1602, 0x0331).ok().and_then(|d| {
        if !d.is_empty() { Some(format!("{} V", d[0] as u16 * 2)) } else { None }
    }));
    fmt("Compressor inlet", read_data_by_identifier(&mut conn, 0x1602, 0x0303).ok().and_then(|d| {
        if d.len() >= 4 {
            let p = u16::from_be_bytes([d[0], d[1]]) as f32 * 0.001;
            let t = u16::from_be_bytes([d[2], d[3]]) as f32 * 0.01 - 40.0;
            Some(format!("{:.3} bar / {:.1} °C", p, t))
        } else { None }
    }));
    fmt("Compressor outlet", read_data_by_identifier(&mut conn, 0x1602, 0x0329).ok().and_then(|d| {
        if d.len() >= 4 {
            let p = u16::from_be_bytes([d[0], d[1]]) as f32 * 0.001;
            let t = u16::from_be_bytes([d[2], d[3]]) as f32 * 0.01 - 40.0;
            Some(format!("{:.3} bar / {:.1} °C", p, t))
        } else { None }
    }));
    fmt("HV coolant heater", read_data_by_identifier(&mut conn, 0x1602, 0x032B).ok().and_then(|d| {
        if d.len() >= 4 {
            let t_in = u16::from_be_bytes([d[0], d[1]]) as f32 * 0.01 - 40.0;
            let t_out = u16::from_be_bytes([d[2], d[3]]) as f32 * 0.01 - 40.0;
            Some(format!("{:.1} / {:.1} °C (in/out)", t_in, t_out))
        } else { None }
    }));
    fmt("Battery pump speed", read_f32_from(&mut conn, 0x1602, 0xEEA6).map(|v| format!("{:.0} rpm", v)));
    fmt("Drivetrain pump speed", read_f32_from(&mut conn, 0x1602, 0xEEA7).map(|v| format!("{:.0} rpm", v)));

    // --- CEM (0x1A01) — 12V System ---
    println!();
    println!("--- CEM · 12V System (0x1A01) ---");
    fmt("12V Battery SoC", read_u16_from(&mut conn, CEM, 0x4028).map(|v| format!("{:.1} %", v as f32 * 0.1)));
    fmt("12V Battery voltage", read_u16_from(&mut conn, CEM, 0x40CD).map(|v| format!("{:.2} V", v as f32 * 0.025 + 5.0)));
    fmt("12V Battery current", read_u16_from(&mut conn, CEM, 0x4090).map(|v| format!("{:.2} A", v as f32 * 6.25 / 100.0 - 512.0)));
    fmt("Quiescent current avg", read_u16_from(&mut conn, CEM, 0x4025).map(|v| format!("{} mA", v as i32 - 511)));

    // --- CCM (0x1A11) — Cabin Climate ---
    println!();
    println!("--- CCM · Cabin (0x1A11) ---");
    fmt("Interior temp", read_u8_from(&mut conn, 0x1A11, 0x9843).map(|v| format!("{:.1} °C", v as f32 * 0.8 - 60.0)));
    fmt("Evaporator temp", read_u16_from(&mut conn, 0x1A11, 0x984F).map(|v| format!("{:.1} °C", v as f32 * 0.1)));

    // --- OBC (0x1634) — Charger ---
    println!();
    println!("--- OBC · Charger (0x1634) ---");
    fmt("Socket lock status", read_u8_from(&mut conn, 0x1634, 0xEE8C).map(|v| {
        match v { 1 => "Unlocked".into(), 2 => "Locked".into(), _ => format!("0x{:02X}", v) }
    }));
    fmt("Cable selected current", read_u16_from(&mut conn, 0x1634, 0xEE8D).map(|v| format!("{:.1} A", v as f32 * 0.1 - 410.0)));

    // --- VIN ---
    println!();
    fmt("VIN", read_data_by_identifier(&mut conn, CEM, 0xF190).ok()
        .map(|d| String::from_utf8_lossy(&d).trim().to_string()));
    fmt("Odometer", read_data_by_identifier(&mut conn, DIM, 0x61BB).ok().and_then(|d| {
        if d.len() >= 3 { Some(format!("{} km", u32::from_be_bytes([0, d[0], d[1], d[2]]))) } else { None }
    }));

    println!();
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// `log` subcommand — continuously log live data to CSV while driving.
fn cmd_log(args: &[String]) -> ExitCode {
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

    // Switch to extended session
    let _ = transport::uds::diagnostic_session_control(
        &mut conn, BECM, transport::uds::SessionType::Extended,
    );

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
    let header: String = std::iter::once("timestamp_ms".to_string())
        .chain(LIVE_PIDS.iter().map(|p| p.key.to_string()))
        .collect::<Vec<_>>()
        .join(",");
    writeln!(file, "{}", header).unwrap();

    eprintln!(
        "Logging {} live PIDs to {} — press Ctrl+C to stop",
        LIVE_PIDS.len(),
        filename
    );
    eprintln!();

    let start = std::time::Instant::now();
    let mut sample = 0u64;

    loop {
        let mut line = format!("{}", start.elapsed().as_millis());

        for pid in LIVE_PIDS {
            let val = read_data_by_identifier(&mut conn, pid.ecu, pid.did)
                .ok()
                .and_then(|d| (pid.decode)(&d))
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
        if sample % 10 == 0 {
            let elapsed = start.elapsed().as_secs_f32();
            let rate = sample as f32 / elapsed;
            eprint!("\r  {} samples, {:.1}s, {:.1} samples/s", sample, elapsed, rate);
        }
    }

    eprintln!();
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// `log-torque` — fast torque-only logger for acceleration profiling.
fn cmd_log_torque(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => { eprintln!("log-torque: {}", msg); return ExitCode::FAILURE; }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("log-torque: requires a live connection"); return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => { eprintln!("log-torque: {}", e); return ExitCode::FAILURE; }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => { eprintln!("log-torque: {}", e); return ExitCode::FAILURE; }
    };
    conn.start_keepalive();

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let filename = format!("torque-log-{}.csv", timestamp);
    let mut file = match std::fs::File::create(&filename) {
        Ok(f) => f,
        Err(e) => { eprintln!("Cannot create {}: {}", filename, e); return ExitCode::FAILURE; }
    };

    use std::io::Write;

    writeln!(file, "ms,ihfa_torque_tgt,ihfa_torque_act,ihfa_speed,iem_torque_tgt,iem_torque_act,iem_speed,pack_v").unwrap();

    eprintln!("Fast torque logger → {} — Ctrl+C to stop", filename);
    eprintln!("Polling 7 DIDs per cycle (IHFA + IEM torque/speed + pack V)");
    eprintln!();

    let start = std::time::Instant::now();
    let mut sample = 0u64;

    let read_i32 = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> String {
        read_data_by_identifier(c, ecu, did).ok().map(|d| {
            if d.len() >= 4 {
                format!("{}", i32::from_be_bytes([d[0], d[1], d[2], d[3]]))
            } else if d.len() >= 2 {
                format!("{}", i16::from_be_bytes([d[0], d[1]]))
            } else { String::new() }
        }).unwrap_or_default()
    };

    loop {
        let ts = start.elapsed().as_millis();

        let ihfa_tgt = read_i32(&mut conn, 0x1692, 0x4A00);
        let ihfa_act = read_i32(&mut conn, 0x1692, 0x4A01);
        let ihfa_spd = read_i32(&mut conn, 0x1692, 0x4A02);
        let iem_tgt  = read_i32(&mut conn, 0x1637, 0x4A00);
        let iem_act  = read_i32(&mut conn, 0x1637, 0x4A01);
        let iem_spd  = read_i32(&mut conn, 0x1637, 0x4A02);
        let pack_v   = read_i32(&mut conn, BECM, 0xD929);

        if writeln!(file, "{},{},{},{},{},{},{},{}", ts, ihfa_tgt, ihfa_act, ihfa_spd, iem_tgt, iem_act, iem_spd, pack_v).is_err() {
            break;
        }

        sample += 1;
        let elapsed = start.elapsed().as_secs_f32();
        if sample % 5 == 0 {
            let rate = sample as f32 / elapsed;
            eprint!("\r  {} samples, {:.1}s, {:.1} Hz  |  IHFA={} IEM={} V={}    ",
                sample, elapsed, rate, ihfa_act, iem_act, pack_v);
        }
    }

    eprintln!();
    conn.stop_keepalive();
    ExitCode::SUCCESS
}

/// `snapshot` — capture all interesting values to a JSON file for before/after comparison.
fn cmd_snapshot(args: &[String]) -> ExitCode {
    let mode = match parse_transport_mode(args) {
        Ok(m) => m,
        Err(msg) => { eprintln!("snapshot: {}", msg); return ExitCode::FAILURE; }
    };
    if matches!(mode, TransportMode::Replay(_)) {
        eprintln!("snapshot: requires a live connection"); return ExitCode::FAILURE;
    }
    let ip = match resolve_car_ip(&mode) {
        Ok(ip) => ip,
        Err(e) => { eprintln!("snapshot: {}", e); return ExitCode::FAILURE; }
    };
    let mut conn = match connect_to_car(ip) {
        Ok(c) => c,
        Err(e) => { eprintln!("snapshot: {}", e); return ExitCode::FAILURE; }
    };
    conn.start_keepalive();

    let _ = transport::uds::diagnostic_session_control(
        &mut conn, BECM, transport::uds::SessionType::Extended,
    );

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let filename = format!("snapshot-{}.txt", timestamp);

    
    let mut out = String::new();

    let read_hex = |c: &mut transport::connection::Connection, ecu: u16, did: u16| -> String {
        read_data_by_identifier(c, ecu, did).ok()
            .map(|d| d.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" "))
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
        (0x4921, "0x4921"), (0x4922, "0x4922"), (0x4923, "0x4923"), (0x4924, "0x4924"),
        (0x4927, "0x4927"), (0x4928, "0x4928"),
        (0x4947, "0x4947 (power corr.)"),
        (0x497C, "0x497C"),
        (0x49F8, "0x49F8"),
        (0x4803, "0x4803"), (0x4804, "0x4804 (energy counter?)"),
        (0x4990, "0x4990"),
        (0x4A8A, "0x4A8A (energy used?)"),
        (0x4A89, "0x4A89 (SoC)"),
        (0x4856, "0x4856"), (0x4857, "0x4857"), (0x4858, "0x4858"), (0x4859, "0x4859"),
        (0x48AE, "0x48AE"), (0x48B4, "0x48B4"), (0x48B5, "0x48B5"),
        (0x4969, "0x4969 (energy lifetime?)"), (0x496A, "0x496A"),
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
        (0x49DB, "0x49DB"), (0x49E2, "0x49E2"), (0x49E3, "0x49E3"),
        (0x4A80, "0x4A80 (float)"), (0x4A81, "0x4A81 (float)"), (0x4A82, "0x4A82 (float)"),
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

    conn.stop_keepalive();
    ExitCode::SUCCESS
}

fn format_opt(v: Option<String>) -> String {
    v.unwrap_or_else(|| "—".to_string())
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
        if (did as u32 - parsed.start_did as u32) % 64 == 0 && did != parsed.start_did {
            eprint!(
                "\r  progress: 0x{:04X}  ({} hits so far)",
                did,
                hits.len()
            );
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
    eprintln!("\r  Done. {} hits, {} empty, {} errors.        ", hits.len(), no_data, errors);

    conn.stop_keepalive();

    if hits.is_empty() {
        println!("No DIDs responded in range 0x{:04X}..=0x{:04X} on {}.",
            parsed.start_did, parsed.end_did, ecu_name);
        return ExitCode::SUCCESS;
    }

    println!();
    println!("  DID     Size  Shape hint                    First bytes");
    println!("  ------  ----  ----------------------------  ----------------------------------------");
    for (did, data) in &hits {
        let known = cma::did::lookup(*did);
        let did_label = known.map_or_else(
            || format!("0x{:04X}", did),
            |d| format!("0x{:04X} ({})", did, d.symbol),
        );
        let shape = classify_response_shape(data.len());
        let hex_preview: String = data.iter().take(20).map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ");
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
    let ecu_address = parse_hex_u16(&args[0])
        .map_err(|e| format!("bad ECU address '{}': {}", args[0], e))?;
    let start_did = parse_hex_u16(&args[1])
        .map_err(|e| format!("bad start DID '{}': {}", args[1], e))?;
    let end_did = parse_hex_u16(&args[2])
        .map_err(|e| format!("bad end DID '{}': {}", args[2], e))?;
    if start_did > end_did {
        return Err(format!(
            "start DID 0x{:04X} is greater than end DID 0x{:04X}",
            start_did, end_did
        ));
    }
    let mode = parse_transport_mode(&args[3..])?;
    match mode {
        TransportMode::Replay(_) => {
            return Err("did-scan requires a live connection (--ip or --discover)".to_string())
        }
        _ => {}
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
