//! Live integration tests — require a real car connected via DoIP.
//!
//! Run with: `cargo test -p transport -- --ignored`

use std::net::Ipv4Addr;
use std::time::Duration;

use transport::connection::Connection;
use transport::discovery;
use transport::uds::{diagnostic_session_control, read_data_by_identifier, SessionType};

fn discover_first_ip() -> std::net::IpAddr {
    let bind = discovery::find_doip_interface().unwrap_or(Ipv4Addr::UNSPECIFIED);
    let vehicles = discovery::probe(bind, Duration::from_secs(5)).expect("probe failed");
    assert!(!vehicles.is_empty(), "no vehicles discovered");
    let v = &vehicles[0];
    eprintln!(
        "Discovered: VIN={} IP={} logical=0x{:04X}",
        v.vin_str().unwrap_or("?"),
        v.ip,
        v.logical_address,
    );
    v.ip
}

/// Discover at least one vehicle on the local network.
#[test]
#[ignore = "requires car connected via DoIP"]
fn discover_vehicle() {
    let bind = discovery::find_doip_interface().unwrap_or(Ipv4Addr::UNSPECIFIED);
    let vehicles = discovery::probe(bind, Duration::from_secs(5)).expect("probe failed");
    assert!(!vehicles.is_empty(), "no vehicles discovered");
    let v = &vehicles[0];
    eprintln!(
        "Discovered: VIN={} IP={} logical=0x{:04X}",
        v.vin_str().unwrap_or("?"),
        v.ip,
        v.logical_address,
    );
}

/// Connect to the discovered car, activate routing, and read the VIN DID.
#[test]
#[ignore = "requires car connected via DoIP"]
fn connect_and_read_vin() {
    let ip = discover_first_ip();

    let unactivated = Connection::open(ip).expect("TCP connect failed");
    let mut conn = unactivated
        .activate_routing()
        .expect("routing activation failed");
    conn.start_keepalive();

    // CEM is at 0x1A01; DID 0xF190 is VIN.
    let vin_bytes = read_data_by_identifier(&mut conn, 0x1A01, 0xF190)
        .expect("ReadDataByIdentifier for VIN failed");
    let vin = std::str::from_utf8(&vin_bytes).expect("VIN not valid UTF-8");
    eprintln!("VIN: {}", vin);
    assert_eq!(vin.len(), 17, "VIN should be 17 characters");
    assert!(
        vin.starts_with("LPSV") || vin.starts_with("YSMB"),
        "unexpected VIN prefix"
    );

    conn.stop_keepalive();
}

/// Connect, switch to extended session, and read the HV SoH DID from BECM.
#[test]
#[ignore = "requires car connected via DoIP"]
fn read_hv_soh() {
    let ip = discover_first_ip();
    let unactivated = Connection::open(ip).expect("TCP connect failed");
    let mut conn = unactivated
        .activate_routing()
        .expect("routing activation failed");
    conn.start_keepalive();

    let params = diagnostic_session_control(&mut conn, 0x1A01, SessionType::Extended)
        .expect("DSC to extended failed");
    eprintln!(
        "Extended session: P2={}ms P2*={}0ms",
        params.p2_server_max_ms, params.p2_star_server_max_10ms,
    );

    // BECM at 0x1A21, HV SoH DID 0xDD01.
    let soh_bytes = read_data_by_identifier(&mut conn, 0x1A21, 0xDD01)
        .expect("ReadDataByIdentifier for HV SoH failed");
    eprintln!("HV SoH raw bytes: {:02X?}", soh_bytes);
    assert!(!soh_bytes.is_empty());

    conn.stop_keepalive();
}

/// Full DTC scan via the probe + read pipeline.
#[test]
#[ignore = "requires car connected via DoIP"]
fn full_dtc_scan() {
    use cma::probe::{probe_each, EcuProbeResult};
    use transport::uds::read_dtc_by_status_mask;

    let ip = discover_first_ip();
    let unactivated = Connection::open(ip).expect("TCP connect failed");
    let mut conn = unactivated
        .activate_routing()
        .expect("routing activation failed");
    conn.start_keepalive();

    let mut probe_results: Vec<EcuProbeResult> = Vec::new();
    probe_each(&mut conn, |r| probe_results.push(r));
    let present: Vec<_> = probe_results.iter().filter(|r| r.present).collect();
    eprintln!("Present ECUs: {}", present.len());
    assert!(!present.is_empty());

    let mut total_dtcs = 0;
    for r in &present {
        if !r.ecu.supports_dtc {
            continue;
        }
        match read_dtc_by_status_mask(&mut conn, r.ecu.address, 0x20) {
            Ok(dtcs) => {
                for d in &dtcs {
                    eprintln!(
                        "  {}: {:02X}{:02X}{:02X} status=0x{:02X}",
                        r.ecu.short_name, d.raw[0], d.raw[1], d.raw[2], d.status,
                    );
                }
                total_dtcs += dtcs.len();
            }
            Err(e) => {
                eprintln!("  {}: DTC read error: {}", r.ecu.short_name, e);
            }
        }
    }
    eprintln!("Total DTCs found: {}", total_dtcs);

    conn.stop_keepalive();
}
