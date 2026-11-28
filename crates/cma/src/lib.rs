//! Polestar 2 / Volvo CMA-platform data.
//!
//! This crate holds per-platform knowledge:
//!
//! - [`ecu`]: DoIP address → ECU short-name registry (43 entries, all named).
//! - [`did`]: Data Identifier catalogue — symbolic names and descriptions
//!   for known DIDs.
//!
//! Initial data was reconstructed from pcap captures and memory analysis
//! on a 2022 Polestar 2 P6 E400V6.

/// ECU registry: DoIP logical address → ECU short name and metadata.
pub mod ecu;

/// DID catalogue: 16-bit Data Identifier → symbolic name and description.
pub mod did;

/// Parser for the composite identification DID `0xEDA0`.
pub mod eda0;

/// Byte-level decoders for verified per-DID payloads.
pub mod decode;

/// DTC description resolution with public-standards fallback.
pub mod lookup;

/// Probe which ECUs in the registry are actually present on the connected car.
pub mod probe;

/// Live-data PID catalogue (pollable DIDs + decoders).
pub mod live;

/// Full-range DID sweeps (saved as JSON) and diffs between sweeps.
pub mod sweep;

/// Reading the pack's cell data without assuming its layout.
pub mod battery;

/// DIM trip computer (TM/TA trip meters, range, displayed SoC).
pub mod trip;

/// GNSS status from the TCAM NMEA buffer (location data).
pub mod gnss;

/// Software identification (part numbers, version strings) per ECU.
pub mod ident;

/// A plain data report (Markdown) of everything the tool reads.
pub mod report;

/// Odometer copies from every ECU and how well they agree.
pub mod odometer;

/// Recorded usage of the drive units (operating time, torque and temperature bands).
pub mod drive_usage;

/// Learned consumption per speed band (VCU1).
pub mod consumption;

/// Factory option list (CEM `0xC010`): fitted / supported / not offered.
pub mod build_options;

/// Infotainment head unit: software identity and update-order history.
pub mod ihu;

/// Telematics (TCAM) connectivity: backend, broker, pings, failsafe log.
pub mod tcam;

/// Lifetime charging statistics (AC/DC sessions) from the OBC.
pub mod charging;

/// Composite DIDs (one read returning many DIDs) and their layouts.
pub mod composite;

/// Sample data for demo mode, shared by the desktop GUI and the mobile apps.
pub mod demo;

/// Fast batched reads (multi-DID requests, pipelined across ECUs).
pub mod fastread;

/// Pipelined request engine for multi-ECU reads, with the in-flight cap.
pub mod bus;

#[cfg(test)]
pub(crate) mod testbus;

pub use decode::{
    decode_accucharge, decode_days_service_interval, decode_dtc_extended, decode_dtc_snapshot,
    decode_factory_record, decode_gps, decode_hvsoh, decode_keypos_raw, decode_km_service_interval,
    decode_module_cell_voltages, decode_module_temps, decode_motor_hours_service_interval,
    decode_quiescent_avg_ma, decode_quiescent_histogram, decode_service_since, decode_service_used,
    decode_side, decode_tamper_km, decode_temperature_histogram, decode_time_seconds,
    format_uptime_age, CellLayout, CellSeries, CellStats, DecodeError, DtcExtended, DtcSnapshot,
    FactoryField, FactoryRecord, GpsFix, ModuleCellVoltages, MonitoringNode, PackCellVoltages,
    PackModuleTemps, QuiescentHistogram, ServiceIntervalsSince, ServiceIntervalsUsed, Side,
    TemperatureHistogram, MODULE_COUNT, MODULE_TEMP_DIDS, MODULE_TEMP_UNFITTED_RAW,
    MODULE_VOLTAGE_DID_END, MODULE_VOLTAGE_DID_START,
};
pub use did::{DidInfo, DidKind, DIDS};
pub use ecu::{lookup as lookup_ecu, EcuInfo, ECUS};
pub use eda0::{EcuIdentification, PartNumber};
pub use lookup::{format_line, resolve, ResolutionSource, ResolvedDtc};

/// Combine an ECU short name with a DTC code, e.g. `"CEM-B171D57"`.
///
/// Falls back to a hex form of the DoIP address if unknown: `"0x1A01-B171D57"`.
pub fn format_dtc(address: u16, dtc: uds_dtc::Dtc) -> String {
    match lookup_ecu(address) {
        Some(info) => format!("{}-{}", info.short_name, dtc),
        None => format!("0x{:04X}-{}", address, dtc),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uds_dtc::Dtc;

    #[test]
    fn formats_known_ecu() {
        let dtc = Dtc::from_u24(0x971D57);
        assert_eq!(format_dtc(0x1A01, dtc), "CEM-B171D57");
    }

    #[test]
    fn formats_all_seven_pcap_dtcs() {
        let cases = [
            (0x1002u16, 0xD05E00u32, "VGM-U105E00"),
            (0x1401, 0xEC7292, "ASDM-U2C7292"),
            (0x1431, 0x50C054, "WAM-C10C054"),
            (0x1602, 0x12A268, "VCU1-P12A268"),
            (0x1616, 0xEC3681, "SAS-U2C3681"),
            (0x1A01, 0x971D57, "CEM-B171D57"),
            (0x1A11, 0x957315, "CCM-B157315"),
        ];
        for (addr, raw, expected) in cases {
            assert_eq!(format_dtc(addr, Dtc::from_u24(raw)), expected);
        }
    }

    #[test]
    fn formats_unknown_ecu_with_hex_prefix() {
        let dtc = Dtc::from_u24(0x000000);
        assert_eq!(format_dtc(0xDEAD, dtc), "0xDEAD-P000000");
    }
}
