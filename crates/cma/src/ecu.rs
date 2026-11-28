//! Polestar 2 / CMA ECU registry.
//!
//! Maps DoIP logical addresses to ECU short names. All 43 mappings on this
//! platform are verified against pcap captures from a real Polestar 2.
//!
//! Long names ("Driver Information Module" etc) are best-effort expansions
//! using common Volvo/Polestar naming conventions. The short names are
//! canonical; the long names are descriptive and may be refined as more is
//! learned about each module.

/// One ECU entry in the platform registry.
#[derive(Debug, Clone, Copy)]
pub struct EcuInfo {
    /// DoIP logical address as used in the diagnostic message header.
    pub address: u16,
    /// Short name (`CEM`, `VGM`, `ASDM`, ...).
    pub short_name: &'static str,
    /// Descriptive name. Best-effort; the short name is authoritative.
    pub long_name: &'static str,
    /// Whether this ECU supports the ReadDTCInformation service (0x19).
    ///
    /// `false` for passive sensor nodes that only respond to ReadDataByIdentifier
    /// (0x22). Querying DTC service on these ECUs returns NRC 0x11
    /// (serviceNotSupported). Skip them when scanning DTCs.
    pub supports_dtc: bool,
    /// Free-form notes about quirks, optionality, or what this ECU does.
    pub notes: Option<&'static str>,
}

/// Special DoIP logical address: functional / broadcast, used for
/// TesterPresent and other "all-ECUs-listen" messages.
pub const FUNCTIONAL_BROADCAST: u16 = 0x1FFF;

/// All 43 ECUs present on a Polestar 2 P6 E400V6 (2022), sorted by DoIP
/// logical address.
pub const ECUS: &[EcuInfo] = &[
    EcuInfo {
        address: 0x1002,
        short_name: "VGM",
        long_name: "Vehicle Gateway Module",
        supports_dtc: true,
        notes: Some(
            "Firewall/gateway. Write operations require the VGM security key \
             (per-VIN). Read operations work without unlock.",
        ),
    },
    EcuInfo {
        address: 0x1021,
        short_name: "TCAM",
        long_name: "Telematics Connectivity Antenna Module",
        supports_dtc: true,
        notes: Some(
            "Cellular + GNSS module. Exposes GPS coordinates via DIDs \
             (lat, lon, asl).",
        ),
    },
    EcuInfo {
        address: 0x1201,
        short_name: "IHU",
        long_name: "Infotainment Head Unit",
        supports_dtc: true,
        notes: Some("Android Automotive head unit on Polestar 2."),
    },
    EcuInfo {
        address: 0x1212,
        short_name: "AUD",
        long_name: "Audio Module",
        supports_dtc: true,
        notes: Some("Audio amplifier / DSP."),
    },
    EcuInfo {
        address: 0x1241,
        short_name: "CSD",
        long_name: "Center Screen Display",
        supports_dtc: true,
        notes: Some("Main touchscreen display module."),
    },
    EcuInfo {
        address: 0x1401,
        short_name: "ASDM",
        long_name: "Active Safety Domain Master",
        supports_dtc: true,
        notes: Some(
            "ADAS central computer. Uses extended diagnostic session (0x03) \
             and SecurityAccess (0x27).",
        ),
    },
    EcuInfo {
        address: 0x1416,
        short_name: "RML",
        long_name: "Rear Module Left",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1417,
        short_name: "RMR",
        long_name: "Rear Module Right",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1421,
        short_name: "FLC2",
        long_name: "Forward Looking Camera 2",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1431,
        short_name: "WAM",
        long_name: "Wide-Angle Module",
        supports_dtc: true,
        notes: Some(
            "Park-assist surround camera. Optional feature; may report \
             'missing calibration' DTC (C10C054) on cars where the \
             calibration procedure hasn't run.",
        ),
    },
    EcuInfo {
        address: 0x1432,
        short_name: "SODL",
        long_name: "Side Obstacle Detection Left",
        supports_dtc: true,
        notes: Some("Blind-spot information system (BLIS), left side."),
    },
    EcuInfo {
        address: 0x1433,
        short_name: "SODR",
        long_name: "Side Obstacle Detection Right",
        supports_dtc: true,
        notes: Some("Blind-spot information system (BLIS), right side."),
    },
    EcuInfo {
        address: 0x1451,
        short_name: "FLR",
        long_name: "Forward Looking Radar",
        supports_dtc: true,
        notes: Some("Front radar for ACC/AEB. Optional on some trims."),
    },
    EcuInfo {
        address: 0x1602,
        short_name: "VCU1",
        long_name: "Vehicle Control Unit 1",
        supports_dtc: true,
        notes: Some(
            "Vehicle control unit; on this EV platform it manages thermal / \
             refrigerant actuators. Source of the P12A268 refrigerant-valve \
             DTC seen in captures.",
        ),
    },
    EcuInfo {
        address: 0x1612,
        short_name: "PSCM",
        long_name: "Power Steering Control Module",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1615,
        short_name: "SCL",
        long_name: "Steering Column Lock",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1616,
        short_name: "SAS",
        long_name: "Steering Angle Sensor",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1630,
        short_name: "ECM",
        long_name: "Engine Control Module",
        supports_dtc: true,
        notes: Some(
            "Inverter / drive unit controller. Named ECM despite being on a \
             BEV — naming inherited from the Volvo ICE platform.",
        ),
    },
    EcuInfo {
        address: 0x1633,
        short_name: "EGSM",
        long_name: "Electric Gear Selector Module",
        supports_dtc: true,
        notes: Some("Drive-mode / direction selector."),
    },
    EcuInfo {
        address: 0x1634,
        short_name: "OBC",
        long_name: "On-Board Charger",
        supports_dtc: true,
        notes: Some("AC charging electronics."),
    },
    EcuInfo {
        address: 0x1635,
        short_name: "BECM",
        long_name: "Battery Energy Control Module",
        supports_dtc: true,
        notes: Some(
            "HV traction battery management. Exposes high-value DIDs \
             including hvsoh (0x496D) for State of Health.",
        ),
    },
    EcuInfo {
        address: 0x1637,
        short_name: "IEM",
        long_name: "Inverter ERAD Module",
        supports_dtc: true,
        notes: Some("Rear axle inverter / motor controller."),
    },
    EcuInfo {
        address: 0x163A,
        short_name: "ESM",
        long_name: "Exterior Sound Module",
        supports_dtc: true,
        notes: Some(
            "AVAS (Acoustic Vehicle Alerting System): generates the exterior \
             pedestrian-warning sound when the vehicle moves at low speed.",
        ),
    },
    EcuInfo {
        address: 0x1692,
        short_name: "IHFA",
        long_name: "Inverter High Voltage Front Axle",
        supports_dtc: true,
        notes: Some("Front axle inverter; also manages auxiliary HV functions."),
    },
    EcuInfo {
        address: 0x16A1,
        short_name: "BCM2",
        long_name: "Brake Control Module 2",
        supports_dtc: true,
        notes: Some(
            "Brake/ABS controller. Holds an odometer tamper cross-check copy \
             (consistent with a module that tracks wheel-speed/distance).",
        ),
    },
    EcuInfo {
        address: 0x1801,
        short_name: "DIM",
        long_name: "Driver Information Module",
        supports_dtc: true,
        notes: Some(
            "Instrument cluster. Source of mileage (km), service interval data, \
             and odometer-tamper detection cross-checks (DIDs 0xEE98-0xEE9C).",
        ),
    },
    EcuInfo {
        address: 0x1A01,
        short_name: "CEM",
        long_name: "Central Electronic Module",
        supports_dtc: true,
        notes: Some(
            "Body-electrical central controller. Uses extended session (0x03) \
             and SecurityAccess (0x27 sub 0x03/0x04). VIN readable via DID \
             0xF190. Key position via DID 0xDD0A.",
        ),
    },
    EcuInfo {
        address: 0x1A11,
        short_name: "CCM",
        long_name: "Climate Control Module",
        supports_dtc: true,
        notes: Some("HVAC main controller."),
    },
    EcuInfo {
        address: 0x1A12,
        short_name: "DDM",
        long_name: "Driver Door Module",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1A13,
        short_name: "PDM",
        long_name: "Passenger Door Module",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1A15,
        short_name: "POT",
        long_name: "Power Operated Tailgate",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1B22,
        short_name: "OHC",
        long_name: "Overhead Console",
        supports_dtc: false,
        notes: None,
    },
    EcuInfo {
        address: 0x1B31,
        short_name: "PAKM",
        long_name: "Phone-As-Key Module",
        supports_dtc: false,
        notes: Some(
            "BLE/UWB module for phone-as-key. Often unresponsive on cars where \
             the feature has not been activated — distinguish 'unreachable' \
             from 'faulty' in UI for this ECU.",
        ),
    },
    EcuInfo {
        address: 0x1B41,
        short_name: "WPC",
        long_name: "Wireless Phone Charger",
        supports_dtc: false,
        notes: None,
    },
    EcuInfo {
        address: 0x1B51,
        short_name: "BBS",
        long_name: "Battery Backed-up Sounder",
        supports_dtc: false,
        notes: Some(
            "Alarm siren with its own self-contained backup battery, so it \
             still sounds if a thief cuts the vehicle's main 12V supply.",
        ),
    },
    EcuInfo {
        address: 0x1B52,
        short_name: "IMS",
        long_name: "Inertial Measurement Sensor",
        supports_dtc: false,
        notes: Some("Yaw rate / accelerometer for stability control."),
    },
    EcuInfo {
        address: 0x1B61,
        short_name: "BMS",
        long_name: "Battery Monitoring Sensor",
        supports_dtc: false,
        notes: Some(
            "Monitors the 12 V auxiliary battery (NOT the HV traction battery \
             — that's BECM at 0x1635).",
        ),
    },
    EcuInfo {
        address: 0x1B91,
        short_name: "SWM",
        long_name: "Steering Wheel Module",
        supports_dtc: false,
        notes: Some("Steering-wheel switches and controls."),
    },
    EcuInfo {
        address: 0x1BB3,
        short_name: "HCML",
        long_name: "Headlight Control Module Left",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1BB4,
        short_name: "HCMR",
        long_name: "Headlight Control Module Right",
        supports_dtc: true,
        notes: None,
    },
    EcuInfo {
        address: 0x1BBA,
        short_name: "PXMR",
        long_name: "Pixel Module Right",
        supports_dtc: false,
        notes: Some("Matrix-LED pixel headlight, right."),
    },
    EcuInfo {
        address: 0x1BBC,
        short_name: "PXML",
        long_name: "Pixel Module Left",
        supports_dtc: false,
        notes: Some("Matrix-LED pixel headlight, left."),
    },
    EcuInfo {
        address: 0x1C01,
        short_name: "SRS",
        long_name: "Supplemental Restraint System",
        supports_dtc: true,
        notes: Some("Airbag controller."),
    },
];

/// Look up an ECU by DoIP logical address.
pub fn lookup(address: u16) -> Option<&'static EcuInfo> {
    ECUS.iter().find(|e| e.address == address)
}

/// Look up an ECU by short name (case-insensitive).
pub fn lookup_by_name(name: &str) -> Option<&'static EcuInfo> {
    ECUS.iter()
        .find(|e| e.short_name.eq_ignore_ascii_case(name))
}

/// All addresses present in the registry, in registration order.
pub fn addresses() -> impl Iterator<Item = u16> {
    ECUS.iter().map(|e| e.address)
}

/// All ECUs that support the ReadDTCInformation service.
///
/// Use this when iterating ECUs to scan for DTCs: querying ECUs that
/// don't support the service returns NRC 0x11 (serviceNotSupported) and
/// wastes round-trips.
pub fn with_dtc_service() -> impl Iterator<Item = &'static EcuInfo> {
    ECUS.iter().filter(|e| e.supports_dtc)
}

/// All ECUs that do *not* support the ReadDTCInformation service.
///
/// Useful for displaying these distinctly in UI (e.g. "no DTC service"
/// rather than "fault" or "unreachable").
pub fn without_dtc_service() -> impl Iterator<Item = &'static EcuInfo> {
    ECUS.iter().filter(|e| !e.supports_dtc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forty_three_ecus_on_polestar_2() {
        assert_eq!(ECUS.len(), 43);
    }

    #[test]
    fn registry_addresses_are_unique() {
        let mut seen = Vec::new();
        for e in ECUS {
            assert!(
                !seen.contains(&e.address),
                "duplicate address 0x{:04X}",
                e.address
            );
            seen.push(e.address);
        }
    }

    #[test]
    fn registry_short_names_are_unique() {
        let mut seen = Vec::new();
        for e in ECUS {
            assert!(
                !seen.contains(&e.short_name),
                "duplicate short name {} at 0x{:04X}",
                e.short_name,
                e.address,
            );
            seen.push(e.short_name);
        }
    }

    #[test]
    fn registry_is_address_sorted() {
        let addrs: Vec<u16> = ECUS.iter().map(|e| e.address).collect();
        let mut sorted = addrs.clone();
        sorted.sort();
        assert_eq!(addrs, sorted);
    }

    #[test]
    fn every_entry_has_a_short_name() {
        for e in ECUS {
            assert!(
                !e.short_name.is_empty(),
                "0x{:04X} missing short name",
                e.address
            );
        }
    }

    #[test]
    fn lookup_finds_known_ecus() {
        assert_eq!(lookup(0x1A01).unwrap().short_name, "CEM");
        assert_eq!(lookup(0x1002).unwrap().short_name, "VGM");
        assert_eq!(lookup(0x1635).unwrap().short_name, "BECM");
    }

    #[test]
    fn lookup_by_name_finds_known_ecus() {
        assert_eq!(lookup_by_name("CEM").unwrap().address, 0x1A01);
        assert_eq!(lookup_by_name("cem").unwrap().address, 0x1A01);
        assert_eq!(lookup_by_name("BECM").unwrap().address, 0x1635);
    }

    #[test]
    fn lookup_returns_none_for_unknown() {
        assert!(lookup(0xDEAD).is_none());
        assert!(lookup_by_name("NOPE").is_none());
    }

    #[test]
    fn nine_ecus_lack_dtc_service() {
        // BMS, BBS, IMS, WPC, OHC, SWM, PXMR, PXML, PAKM — confirmed in pcap
        // by their lack of 0x19 responses or by explicit NRC 0x11.
        assert_eq!(without_dtc_service().count(), 9);
        assert_eq!(with_dtc_service().count(), 43 - 9);
    }

    #[test]
    fn bms_does_not_support_dtc() {
        // BMS at 0x1B61 returns NRC 0x11 (serviceNotSupported) for 0x19
        // requests. Verified across multiple captures in different sessions.
        let bms = lookup(0x1B61).unwrap();
        assert!(!bms.supports_dtc);
    }

    #[test]
    fn cem_supports_dtc() {
        let cem = lookup(0x1A01).unwrap();
        assert!(cem.supports_dtc);
    }

    // addresses() yields every registry address, in registry order.
    #[test]
    fn addresses_follow_the_registry() {
        let a: Vec<u16> = addresses().collect();
        assert_eq!(a.len(), ECUS.len());
        assert_eq!(a[0], ECUS[0].address);
        assert!(a.contains(&0x1A01) && a.contains(&0x1002));
    }
}
