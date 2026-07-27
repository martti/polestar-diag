//! UDS Data Identifier (DID) dictionary for Polestar 2 / CMA.
//!
//! UDS service 0x22 (ReadDataByIdentifier) takes a 16-bit DID and returns
//! ECU-specific data. Some DIDs are standardised by ISO 14229-1 (`0xF1xx`
//! range mostly), others are manufacturer-specific.
//!
//! Names and semantics here come from captured diagnostic sessions and
//! pcap analysis. The byte-level encoding of each value is **not**
//! captured here — that requires either documentation or empirical decoding
//! against a known ECU response. For v0 this module is a *catalogue* of
//! known DIDs and what they represent; decoders for individual DIDs come
//! later.

/// Data type hint for how to render or interpret a DID value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// ASCII or UTF-8 text (e.g. VIN, part numbers).
    Text,
    /// Numeric value, possibly with units or scaling.
    Numeric,
    /// Enumerated state with a small set of named values.
    Enum,
    /// Raw bytes; semantics not yet documented.
    Bytes,
}

/// One DID entry in the catalogue.
#[derive(Debug, Clone, Copy)]
pub struct DidInfo {
    /// 16-bit Data Identifier.
    pub id: u16,
    /// Symbolic name for this DID (`vin`, `hvsoh`, `keypos`, ...).
    pub symbol: &'static str,
    /// Short human description.
    pub description: &'static str,
    /// Whether ISO-standardised or manufacturer-specific.
    pub kind: DidKind,
    /// Data-type hint for the response payload.
    pub value_kind: ValueKind,
    /// Free-form notes (units, scaling, gotchas).
    pub notes: Option<&'static str>,
}

/// Provenance of a DID definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DidKind {
    /// Defined by ISO 14229-1 (the 0xF1xx range and a few others).
    Iso,
    /// Manufacturer-specific (Volvo / Polestar).
    Manufacturer,
}

/// Catalogue of known DIDs on Polestar 2 / CMA ECUs.
pub const DIDS: &[DidInfo] = &[
    // ----- Composite identification DID -----
    DidInfo {
        id: 0xEDA0,
        symbol: "id_summary",
        description: "ECU identification composite block",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "Packed response containing diagnum, hwnum, hwnum_alt, sernum and \
             swnum_list in a single 0x22 request. Significant traffic saving: \
             one round-trip instead of 4-5 separate identification reads. \
             See `cma::eda0` for the parser.",
        ),
    },
    // ----- ISO-standardised identification DIDs (work on most ECUs) -----
    DidInfo {
        id: 0xF120,
        symbol: "diagnum",
        description: "Diagnostic part number",
        kind: DidKind::Iso,
        value_kind: ValueKind::Text,
        notes: Some(
            "12-digit decimal part number with an alpha suffix (e.g. 'AA', 'SB'). \
             Identifies the software/diagnostic configuration of the ECU.",
        ),
    },
    DidInfo {
        id: 0xF12A,
        symbol: "hwnum",
        description: "Hardware part number",
        kind: DidKind::Iso,
        value_kind: ValueKind::Text,
        notes: Some("12-digit decimal part number with an alpha suffix."),
    },
    DidInfo {
        id: 0xF12B,
        symbol: "hwnum_alt",
        description: "Hardware part number (alternate / companion)",
        kind: DidKind::Iso,
        value_kind: ValueKind::Text,
        notes: Some(
            "Almost identical to F12A — typically one digit different. Likely \
             the companion bootloader hardware reference or 'compatible-with' \
             hardware part. Exact semantics not yet confirmed.",
        ),
    },
    DidInfo {
        id: 0xF12E,
        symbol: "swnum_list",
        description: "Software part numbers (multi-valued list)",
        kind: DidKind::Iso,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "Multi-record DID. Wire format: 1 byte record count, then N records \
             of 7 bytes each (4 BCD digits + 3 ASCII bytes for ' XX' suffix). \
             Labelled 'swnum1..swnumN' in diagnostic sessions.",
        ),
    },
    DidInfo {
        id: 0xF18C,
        symbol: "sernum",
        description: "ECU serial number",
        kind: DidKind::Iso,
        value_kind: ValueKind::Text,
        notes: Some("Per-unit serial. Useful for parts tracking; treat as identifying."),
    },
    // ----- Configuration / data blobs -----
    DidInfo {
        id: 0xC010,
        symbol: "buildlistecu",
        description: "Per-ECU build list (256 bytes of 0/1/2 codes)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "256-byte block where each byte is an option/ECU presence code \
             (0 = absent, 1 = absent-but-supported, 2 = present). Lives on CEM. \
             Used to determine ECU presence in a tile grid.",
        ),
    },
    DidInfo {
        id: 0xC011,
        symbol: "carconfig",
        description: "Vehicle configuration / variant data (2048B)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "Large opaque structured block. Bytes 0..~1024 are option flags \
             (mostly 0/1/2). Bytes 1280..1536 are ASCII feature codes such as \
             '22A0', '22B0', 'XA10', 'YG00'. The rest is zero-padded reserved \
             space. Lives on CEM.",
        ),
    },
    DidInfo {
        id: 0xF106,
        symbol: "ecarconfig",
        description: "Extended car configuration (1746B)",
        kind: DidKind::Iso,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "Larger sibling of 0xC011 — similar structure (option-flag bytes) \
             but ~1750 bytes. Lives on CEM. Not structurally decoded; treat \
             as bytes for now; field-by-field meaning not yet decoded.",
        ),
    },
    DidInfo {
        id: 0xF114,
        symbol: "factory_record",
        description: "Factory build record (newline-separated ASCII)",
        kind: DidKind::Iso,
        value_kind: ValueKind::Text,
        notes: Some(
            "2-byte header followed by CR-LF-separated ASCII records: VIN, \
             customer order number, chassis number, build code, engine type \
             code (e.g. 'RF80'), option/color codes, plus zero-padded \
             reserved fields. Lives on CEM. \
             Decoded by `cma::decode::decode_factory_record`.",
        ),
    },
    DidInfo {
        id: 0xFD45,
        symbol: "gps",
        description: "GPS position with timestamp (TCAM)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "37 bytes on TCAM (0x1021): four f32 BE values (lat, lon, asl, \
             asl2), 2 bytes fix metadata, and a 19-char ASCII timestamp \
             'YYYY-MM-DD HH:MM:SS'. \
             Decoded by `cma::decode::decode_gps`. Note: querying this DID \
             retrieves the car's GPS coordinates.",
        ),
    },
    DidInfo {
        id: 0x43DA,
        symbol: "sideboot",
        description: "Side indicator (1 = left, 2 = right)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Enum,
        notes: Some(
            "1-byte enum on HCML/HCMR headlight controllers. Each module \
             reports its own side. Useful for verifying left/right wiring \
             integrity. Decoded by `cma::decode::decode_side`.",
        ),
    },
    DidInfo {
        id: 0xF190,
        symbol: "vin",
        description: "Vehicle Identification Number",
        kind: DidKind::Iso,
        value_kind: ValueKind::Text,
        notes: Some(
            "17-character VIN. Standard ISO DID — works on most ECUs that \
             participate in vehicle-level coordination. Useful as an 'is this \
             ECU alive' probe since the response is human-verifiable.",
        ),
    },
    // ----- Manufacturer-specific DIDs from the CEM -----
    DidInfo {
        id: 0xDD00,
        symbol: "time",
        description: "Internal uptime counter (seconds)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "4 bytes big-endian u32 in tenths of a second. Verified end-to-end \
             against wall-clock elapsed time between captures (5h34m to ±1s). \
             See `cma::decode::decode_time_seconds`.",
        ),
    },
    DidInfo {
        id: 0xDD0A,
        symbol: "keypos",
        description: "Key position / ignition state",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Enum,
        notes: Some(
            "1 byte enum. Observed values 0x01, 0x02, 0x0B in pcaps. The exact \
             byte→label mapping is not yet fully decoded.",
        ),
    },
    DidInfo {
        id: 0x4025,
        symbol: "quiescentavg",
        description: "12V quiescent current average (mA)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "2 bytes big-endian i16 in tenths of a milliamp. Verified against \
             both positive (pcap: 47.8 mA) and negative (XML: -761.0 mA) \
             sample values. See `cma::decode::decode_quiescent_avg_ma`.",
        ),
    },
    DidInfo {
        id: 0x4028,
        symbol: "accucharge",
        description: "12V auxiliary battery charge (%)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "2 bytes big-endian u16 in tenths of a percent. \
             See `cma::decode::decode_accucharge`.",
        ),
    },
    DidInfo {
        id: 0x40D7,
        symbol: "quiescentstats",
        description: "12V quiescent current distribution histogram",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "7 u16 big-endian bin counts followed by padding. Bins cover \
             0-9, 10-19, 20-29, 30-39, 40-79, 80-119, 120+ mA. Useful for \
             diagnosing parasitic-draw complaints. \
             See `cma::decode::decode_quiescent_histogram`.",
        ),
    },
    DidInfo {
        id: 0x414B,
        symbol: "accustatstemp",
        description: "HV battery temperature histogram",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "Lives on CEM (0x1A01), not BECM as the name might suggest. \
             Format: u16 total + 12 u16 bin counts, all big-endian. Bins are \
             10°C wide, centred at 75/65/55/45/35/25/15/5/-5/-15/-25/-35 °C. \
             Time unit is most likely hours. \
             See `cma::decode::decode_temperature_histogram`.",
        ),
    },
    // ----- BECM (HV battery) -----
    DidInfo {
        id: 0x496D,
        symbol: "hvsoh",
        description: "HV traction battery State of Health (%)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "Lives on BECM (0x1635). 4 bytes big-endian u32 in hundredths of \
             a percent. Verified end-to-end: raw 0x0000239A = 9114/100 = 91.14% \
             matches captured reference values. The single most-requested \
             data point for EV owners — worth prioritising in any UI. \
             See `cma::decode::decode_hvsoh`.",
        ),
    },
    // ----- BECM per-module cell voltages (discovered 2026-05-23) -----
    DidInfo {
        id: 0x4B10,
        symbol: "cellv_mod01",
        description: "Module 1 cell-group voltages (4 × u16 mV)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "First of 27 sequential DIDs (0x4B10..=0x4B2A), one per battery \
             module. Each returns 8 bytes = 4 × u16 big-endian millivolts for \
             the 4 cell groups in that module. 27 modules × 4 groups = 108 \
             series groups (the full pack). \
             Decoded by `cma::decode::decode_module_cell_voltages`.",
        ),
    },
    DidInfo {
        id: 0x4B2A,
        symbol: "cellv_mod27",
        description: "Module 27 cell-group voltages (4 × u16 mV)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "Last of the 27 per-module cell voltage DIDs. Same format as 0x4B10. \
             Modules 2-26 are at 0x4B11..=0x4B29.",
        ),
    },
    // ----- Odometer tamper cross-checks (DIM-side authoritative,
    //       other ECUs hold their own copies for fraud detection) -----
    DidInfo {
        id: 0xDD01,
        symbol: "km",
        description: "Odometer reading (km)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "3 bytes big-endian u24, kilometres. Canonical reading on DIM \
             (0x1801). Also independently maintained on CEM (0x1A01), SRS \
             (0x1C01), and BCM2 (0x16A1) as tamper cross-check copies. \
             SRS may lag DIM by a few km (observed 7 km in pcap) because \
             it syncs less often — small spreads are normal, larger ones \
             suggest ECU swap. Decoded by `cma::decode::decode_tamper_km`.",
        ),
    },
    DidInfo {
        id: 0xEE98,
        symbol: "tamperdim",
        description: "DIM's own odometer tamper copy",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "3 bytes big-endian u24, km. Read from DIM (0x1801). This is \
             DIM's dedicated tamper DID — should match the canonical 0xDD01 \
             on DIM. The other tamper DIDs 0xEE99–0xEE9C are defined in the \
             pcap but return 0 when read from DIM on a live car; the actual \
             cross-check copies live at 0xDD01 on each respective ECU. \
             Decoded by `cma::decode::decode_tamper_km`.",
        ),
    },
    // ----- Service intervals (DIM) -----
    DidInfo {
        id: 0xD903,
        symbol: "service_used",
        description: "Counters used toward next service",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "6 bytes = 3 packed u16 big-endian: km_used, days_used, motor_hours_used. \
             Decoded by `cma::decode::decode_service_used`.",
        ),
    },
    DidInfo {
        id: 0xD906,
        symbol: "service_since",
        description: "Counters since last service",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Bytes,
        notes: Some(
            "9 bytes = u24 km + u32 seconds + u16 motor_hours, all big-endian. \
             The seconds field divided by 86400 gives days. \
             Decoded by `cma::decode::decode_service_since`.",
        ),
    },
    DidInfo {
        id: 0xDCC5,
        symbol: "kmsvcint",
        description: "Service interval (km, 1B × 500 scale)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "1 byte. Multiply by 500 to get kilometres. e.g. 60 = 30000 km. \
             Decoded by `cma::decode::decode_km_service_interval`.",
        ),
    },
    DidInfo {
        id: 0xDCC6,
        symbol: "tmsvclen",
        description: "Service interval (days, 1B × 30 scale)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "1 byte. Multiply by 30 to get days. e.g. 24 = 720 days (2 years). \
             Decoded by `cma::decode::decode_days_service_interval`.",
        ),
    },
    DidInfo {
        id: 0xDCC7,
        symbol: "enginesvclen",
        description: "Service interval (motor hours, 1B × 10 scale)",
        kind: DidKind::Manufacturer,
        value_kind: ValueKind::Numeric,
        notes: Some(
            "1 byte. Multiply by 10 to get hours. e.g. 130 = 1300 hours. \
             Decoded by `cma::decode::decode_motor_hours_service_interval`.",
        ),
    },
];

/// Look up a DID by its 16-bit identifier.
pub fn lookup(id: u16) -> Option<&'static DidInfo> {
    DIDS.iter().find(|d| d.id == id)
}

/// Look up a DID by symbolic name (case-insensitive).
pub fn lookup_by_symbol(symbol: &str) -> Option<&'static DidInfo> {
    DIDS.iter()
        .find(|d| d.symbol.eq_ignore_ascii_case(symbol))
}

/// All ISO-standardised DIDs in the catalogue.
pub fn iso() -> impl Iterator<Item = &'static DidInfo> {
    DIDS.iter().filter(|d| d.kind == DidKind::Iso)
}

/// All manufacturer-specific DIDs in the catalogue.
pub fn manufacturer() -> impl Iterator<Item = &'static DidInfo> {
    DIDS.iter().filter(|d| d.kind == DidKind::Manufacturer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dids_are_unique() {
        let mut seen = Vec::new();
        for d in DIDS {
            assert!(!seen.contains(&d.id), "duplicate DID 0x{:04X}", d.id);
            seen.push(d.id);
        }
    }

    #[test]
    fn symbols_are_unique() {
        let mut seen = Vec::new();
        for d in DIDS {
            assert!(!seen.contains(&d.symbol), "duplicate symbol {}", d.symbol);
            seen.push(d.symbol);
        }
    }

    #[test]
    fn lookup_finds_vin() {
        let vin = lookup(0xF190).expect("VIN DID present");
        assert_eq!(vin.symbol, "vin");
        assert_eq!(vin.kind, DidKind::Iso);
    }

    #[test]
    fn lookup_finds_hvsoh() {
        let soh = lookup(0x496D).expect("HV SoH DID present");
        assert_eq!(soh.symbol, "hvsoh");
        assert_eq!(soh.kind, DidKind::Manufacturer);
    }

    #[test]
    fn lookup_finds_eda0_summary_did() {
        let summary = lookup(0xEDA0).expect("EDA0 catalogued");
        assert_eq!(summary.symbol, "id_summary");
        assert_eq!(summary.value_kind, ValueKind::Bytes);
    }

    #[test]
    fn lookup_by_symbol_case_insensitive() {
        assert_eq!(lookup_by_symbol("vin").unwrap().id, 0xF190);
        assert_eq!(lookup_by_symbol("VIN").unwrap().id, 0xF190);
        assert_eq!(lookup_by_symbol("hvsoh").unwrap().id, 0x496D);
    }
}
