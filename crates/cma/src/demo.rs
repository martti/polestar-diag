//! Sample data for demo mode, shared by the desktop GUI (`--demo`) and the
//! mobile apps (connect to `"demo"`), so both show the same thing.
//!
//! Everything here is invented or scrubbed: placeholder VIN, part numbers,
//! hosts and identifiers, and position `0/0`. Shapes and magnitudes follow
//! the values read from the seed car, so the screens look like a real read.

use crate::build_options::BuildOptions;
use crate::charging::ChargeStats;
use crate::consumption::LearnedConsumption;
use crate::decode::{
    self, CellSeries, LabelledFactoryField, ModuleCellVoltages, PackCellVoltages, PackModuleTemps,
    QuiescentHistogram, TemperatureHistogram, CELL_COUNT, MODULE_COUNT, NOMINAL_CELL_CAPACITY_AH,
};
use crate::drive_usage::{DriveUnitUsage, GRID_COLS, GRID_ROWS, IEM, IHFA};
use crate::eda0::PartNumber;
use crate::gnss::{GnssStatus, SatellitesInView};
use crate::ident::{EcuSoftware, VersionText};
use crate::ihu::{parse_update_log, IhuInfo};
use crate::odometer::{OdometerCheck, OdometerReading};
use crate::tcam::{self, TcamStatus};
use crate::trip::{DimClock, Trip, TripComputer};

/// Placeholder VIN (manufacturer prefix kept).
pub const VIN: &str = "LPSVSEDEXXXXXXXXX";

/// Demo odometer, km.
pub const ODOMETER_KM: u32 = 54244;

/// Base voltage of each module's first cell group, mV.
const MODULE_BASE_MV: [u16; 27] = [
    3634, 3635, 3637, 3635, 3633, 3631, 3631, 3633, 3632, 3631, 3631, 3630, 3630, 3630, 3634, 3634,
    3634, 3635, 3632, 3635, 3632, 3630, 3633, 3632, 3634, 3635, 3636,
];

/// Per-module cell-group voltages (27 modules × 4).
pub fn pack() -> PackCellVoltages {
    PackCellVoltages {
        modules: MODULE_BASE_MV
            .iter()
            .map(|&b| {
                Some(ModuleCellVoltages {
                    cells_mv: [b, b + 1, b + 2, b + 3],
                })
            })
            .collect(),
    }
}

/// Per-cell series: 0.1 mV voltages, SoH 91.14–93.2 % (weakest is cell 47)
/// and the matching capacities.
pub fn cells() -> CellSeries {
    let voltages: Vec<f32> = pack()
        .modules
        .iter()
        .flatten()
        .flat_map(|m| {
            m.cells_mv
                .iter()
                .enumerate()
                .map(|(k, &v)| v as f32 + 0.3 * k as f32)
        })
        .collect();
    let soh: Vec<f32> = (0..CELL_COUNT)
        .map(|i| {
            if i == 46 {
                91.14
            } else {
                91.6 + ((i * 13) % 17) as f32 * 0.1
            }
        })
        .collect();
    CellSeries {
        voltages_mv: Some(voltages),
        capacity_ah: Some(
            soh.iter()
                .map(|s| s * NOMINAL_CELL_CAPACITY_AH / 100.0)
                .collect(),
        ),
        soh_pct: Some(soh),
    }
}

/// Module temperatures: 54 sensors around 20–21 °C.
pub fn module_temps() -> PackModuleTemps {
    PackModuleTemps {
        pairs: (0..MODULE_COUNT)
            .map(|i| {
                let t = |k: usize| Some(20.4 + ((i * 7 + k * 3) % 9) as f32 * 0.1);
                [t(0), t(1)]
            })
            .collect(),
    }
}

/// Lifetime HV battery temperature histogram (CEM 0x414B).
pub fn temp_histogram() -> TemperatureHistogram {
    TemperatureHistogram {
        total: 9992,
        bins: [0, 0, 0, 30, 878, 3482, 3871, 1584, 145, 2, 0, 0],
    }
}

/// 12V sleep-current histogram (CEM 0x40D7).
pub fn quiescent_histogram() -> QuiescentHistogram {
    QuiescentHistogram {
        bins: [19, 17, 713, 2660, 510, 18, 3],
    }
}

/// Lifetime charging sessions (OBC).
pub fn charge() -> ChargeStats {
    ChargeStats {
        ac_sessions: Some(392),
        dc_sessions: Some(23),
        ac_total_raw: Some(13329),
        dc_total_raw: Some(158),
    }
}

/// Factory build record (CEM 0xF114) with placeholder values.
pub fn factory_fields() -> Vec<LabelledFactoryField> {
    decode::decode_factory_record(
        b"\xFE\x00\x31\x83\x84\x01\x30\x30\x35\r\nLPSVSEDEXXXXXXXXX\r\n000000001\r\n534\r\nXXXXXX\r\n19\r\n\
202310\r\n00000000000000000999\r\n19\r\nRF80\r\n12345\r\n",
    )
    .map(|r| r.fields())
    .unwrap_or_default()
}

/// Trip computer values (DIM).
pub fn trip() -> TripComputer {
    TripComputer {
        tm: Trip {
            distance_km: Some(7601.5),
            consumption_kwh_per_100km: Some(20.9),
            avg_speed_kmh: Some(60),
            duration_min: Some(32 * 60 + 57),
        },
        ta: Trip {
            distance_km: Some(27.4),
            consumption_kwh_per_100km: Some(22.8),
            avg_speed_kmh: Some(57),
            duration_min: Some(30),
        },
        range_km: Some(290),
        displayed_soc_pct: Some(79.0),
    }
}

/// The car's clock (DIM).
pub fn clock() -> DimClock {
    DimClock {
        year: 2026,
        month: 11,
        day: 21,
        hour: 10,
        minute: 59,
        second: 38,
    }
}

/// GNSS status; position is `0/0`.
pub fn gnss() -> GnssStatus {
    GnssStatus {
        fix_quality: Some(1),
        fix_mode: Some(3),
        satellites_used: Some(8),
        satellites_in_view: [("GPS", 12), ("Galileo", 11), ("GLONASS", 9), ("QZSS", 1)]
            .iter()
            .map(|(s, n)| SatellitesInView {
                system: s.to_string(),
                count: *n,
            })
            .collect(),
        hdop: Some(0.7),
        pdop: Some(1.0),
        vdop: Some(0.8),
        lat: Some(0.0),
        lon: Some(0.0),
        altitude_m: Some(0.0),
        speed_kmh: Some(0.0),
        utc: Some("2026-11-21 07:34:59".to_string()),
        valid_sentences: 30,
        checksum_errors: 0,
    }
}

/// Odometer copies: 33 ECUs agreeing, as on the car on 2026-11-21.
pub fn odometer_check() -> OdometerCheck {
    OdometerCheck {
        readings: crate::ecu::ECUS
            .iter()
            .filter(|e| e.supports_dtc)
            .take(33)
            .map(|e| OdometerReading {
                ecu: e.address,
                name: e.short_name.to_string(),
                km: ODOMETER_KM,
            })
            .collect(),
    }
}

/// A synthetic factory option list (byte values 0/1/2 like the car's).
pub fn build_options() -> Option<BuildOptions> {
    BuildOptions::decode(
        &(0..256usize)
            .map(|i| {
                if i >= 182 {
                    0
                } else if i == 2 || i % 3 == 2 {
                    2
                } else {
                    1
                }
            })
            .collect::<Vec<u8>>(),
    )
}

/// Infotainment unit: invented order IDs; states and spacing like the car's log.
pub fn ihu() -> IhuInfo {
    IhuInfo {
        build: Some("ARTINFO.DEMO.0-0000-g0000000000".into()),
        finished_starting: Some(true),
        fingerprint: Some("Polestar/demo/device:13/TAG2.000000.001/DEMO:user/release-keys".into()),
        build_type: Some("user".into()),
        patch_level: Some("2026-02-01".into()),
        version_da05: Some("12.0".into()),
        hardware_type: Some("DAB".into()),
        storage_wear_a: Some(1),
        updates: parse_update_log(
            b"1769525021:demo0001:INSTALLATION_STARTING,1769527441:demo0001:INSTALLATION_SUCCESSFUL,\
1769529141:demo0001:ORDER_REMOVED,1769529141::NO_ASSIGNMENT,1774868820:demo0002:COMMISSIONING,\
1774868830:demo0002:DOWNLOADING,1774879260:demo0002:DOWNLOADED,1774881720:demo0002:INSTALLATION_STARTING,\
1774883820:demo0002:INSTALLATION_FAILED,1774883940:demo0002:ORDER_REMOVED,1774883940::NO_ASSIGNMENT,\
1774936140:demo0003:COMMISSIONING,1774936200:demo0003:DOWNLOADED,1774936380:demo0003:INSTALLATION_STARTING,\
1774938720:demo0003:INSTALLATION_SUCCESSFUL,1774940520:demo0003:ORDER_REMOVED,1774940520::NO_ASSIGNMENT",
        ),
    }
}

/// Telematics: invented hosts, identifiers and values in the car's shapes.
pub fn tcam() -> TcamStatus {
    TcamStatus {
        backend: tcam::parse_backend(
            b"https://backend.example\0EntryPoint:SUCCESS||Time:2026-11-20 16:42:01\0\
Features:SUCCESS||Time:2026-11-20 16:42:01\0CarAccess||DigitalTwin||PhoneAsKeyFeature||RealTimeCarState||\0",
        ),
        broker: tcam::parse_broker(b"<BROKER:ssl://broker.example:8883:CONNECTED><TOPIC:A:SUBSCRIBED><TOPIC:B:SUBSCRIBED>"),
        pings: vec![
            tcam::Ping { apn: "B2B-DNS-IP".into(), response_ms: Some(144), rsrp_dbm: Some(-100), unix: Some(1_795_259_532) },
            tcam::Ping { apn: "B2C-DNS-IP".into(), response_ms: None, rsrp_dbm: Some(-101), unix: Some(1_795_259_534) },
        ],
        failsafe: vec![tcam::FailsafeConcern { concern: "FAILSAFE_CONCERN_MODEM_FAILURE".into(), unix: Some(1_773_329_571) }],
        modem_firmware: Some("MODEM_DEMO_00.00".into()),
        identifiers: vec![
            ("SIM card number (ICCID)".into(), "00000000000000000000".into()),
            ("Phone number".into(), "+000000000000".into()),
        ],
        details: vec![tcam::DetailBlock {
            did: 0x4682,
            title: "Connectivity".into(),
            rows: tcam::flatten_json_block(
                br#""Connectivity Info" : [ { "apn0" : "apn.example", "apn0-connection-state" : "CONNECTED", "technology" : "LTE" } ]"#,
            ),
        }],
        other: vec![("Time (0x462E)".into(), "2026-11-20 17:41:57".into())],
    }
}

/// Synthetic torque × speed grids: time concentrated at light torque, peak
/// temperatures rising with torque; cells far from the usual operating area
/// never visited.
pub fn drive_grids(scale: f32) -> (Vec<u32>, Vec<Option<f32>>) {
    let mut time = vec![0u32; GRID_ROWS * GRID_COLS];
    let mut peak = vec![None; GRID_ROWS * GRID_COLS];
    for r in 2..GRID_ROWS {
        // Fewer speed columns reachable at high torque (power limit).
        let max_col = if r >= 11 { 15 - 2 * (r - 9) } else { 15 };
        for c in 0..max_col {
            let dr = (r as f32 - 7.0).abs();
            let dc = (c as f32 - 6.0).abs();
            let t = scale * 2_600_000.0 * (-dr * 1.6 - dc * 0.35).exp();
            time[r * GRID_COLS + c] = t as u32;
            peak[r * GRID_COLS + c] = Some(62.0 + dr * 7.5 + c as f32 * 1.5);
        }
    }
    (time, peak)
}

/// Drive-unit histograms from the car on 2026-11-21, with synthetic grids.
pub fn drive_usage() -> Vec<DriveUnitUsage> {
    let (rear_time, rear_peak) = drive_grids(1.0);
    let (front_time, front_peak) = drive_grids(0.8);
    vec![
        DriveUnitUsage {
            ecu: IEM,
            name: "Rear",
            powered_s: Some(5_517_384),
            thermal_bands: vec![
                3305, 900_644, 1_502_183, 1_169_305, 159_991, 2912, 132, 2, 0, 0,
            ],
            torque_bands: vec![
                0, 0, 1, 51, 3675, 72_549, 681_552, 2_612_656, 281_546, 70_275, 14_641, 1279, 246,
                0,
            ],
            time_grid: rear_time,
            peak_grid: rear_peak,
        },
        DriveUnitUsage {
            ecu: IHFA,
            name: "Front",
            powered_s: Some(12_687_605),
            thermal_bands: vec![
                2161, 726_740, 1_279_323, 1_017_554, 148_486, 1881, 80, 1, 0, 0,
            ],
            torque_bands: vec![
                0, 0, 0, 136, 1298, 12_431, 166_325, 1_288_627, 1_487_820, 178_353, 36_790, 4005,
                314, 128,
            ],
            time_grid: front_time,
            peak_grid: front_peak,
        },
    ]
}

/// Learned consumption: the curve read from the car on 2026-11-21.
pub fn learned() -> Option<LearnedConsumption> {
    LearnedConsumption::decode(
        &[
            145u16, 136, 131, 132, 125, 118, 129, 121, 127, 139, 145, 149, 158, 159, 165, 162, 167,
            171, 178, 185, 206, 204, 222, 237, 236, 272, 288, 303, 319, 333, 350, 369,
        ]
        .iter()
        .flat_map(|v| v.to_be_bytes())
        .collect::<Vec<u8>>(),
        &[
            0u16, 1, 1, 18, 22, 84, 83, 79, 113, 151, 231, 272, 93, 78, 132, 200, 1073, 1533, 353,
            203, 1099, 140, 35, 20, 67, 5, 0, 0, 0, 0, 0, 0,
        ]
        .iter()
        .flat_map(|v| v.to_be_bytes())
        .collect::<Vec<u8>>(),
    )
}

/// Software versions as the guarded read would return them (invented part
/// numbers).
pub fn software() -> Vec<EcuSoftware> {
    let pn = |n: u32, suffix: &[u8; 2]| {
        let mut digits = [0u8; 8];
        for (i, d) in format!("{n:08}").bytes().enumerate() {
            digits[i] = d - b'0';
        }
        PartNumber {
            digits,
            suffix: *suffix,
            has_suffix: true,
        }
    };
    let serial = |n: u32| PartNumber {
        has_suffix: false,
        ..pn(n, b"  ")
    };
    let supplier = |text: &str| {
        vec![VersionText {
            did: 0xF195,
            label: "supplier software version",
            text: text.into(),
        }]
    };
    // (address, name, description, part-number base, serial, versions)
    let simple =
        |address: u16, name: &str, description: &str, base: u32, ser: u32, version: &str| {
            EcuSoftware {
                address,
                name: name.into(),
                description: Some(description.into()),
                diag_part: Some(pn(base, b"AA")),
                hw_part: Some(pn(base + 1, b"AA")),
                sw_parts: vec![pn(base + 2, b"AB"), pn(base + 3, b"AC")],
                serial: Some(serial(ser)),
                versions: supplier(version),
            }
        };
    vec![
        EcuSoftware {
            address: 0x1A01,
            name: "CEM".into(),
            description: None,
            diag_part: Some(pn(30000001, b"AA")),
            hw_part: Some(pn(30000002, b"AA")),
            sw_parts: vec![pn(30000003, b"AA"), pn(30000004, b"AB")],
            serial: Some(serial(12345678)),
            versions: vec![VersionText {
                did: 0xF1F0,
                label: "manufacturer 0xF1F0",
                text: "1.127".into(),
            }],
        },
        EcuSoftware {
            address: 0x1021,
            name: "TCAM".into(),
            description: None,
            diag_part: Some(pn(30000010, b"BE")),
            hw_part: None,
            sw_parts: vec![pn(30000011, b"AD")],
            serial: Some(serial(87654321)),
            versions: supplier("3.15.102.0"),
        },
        EcuSoftware {
            address: 0x1201,
            name: "IHU".into(),
            description: Some("Infotainment head unit".into()),
            diag_part: Some(pn(30000040, b"AA")),
            hw_part: Some(pn(30000041, b"AA")),
            sw_parts: vec![pn(30000042, b"AB"), pn(30000043, b"AC")],
            serial: Some(serial(10000040)),
            versions: vec![
                VersionText {
                    did: 0xDA00,
                    label: "build ID",
                    text: "demo-build 5.0.10".into(),
                },
                VersionText {
                    did: 0xDA02,
                    label: "Android build fingerprint",
                    text: "Android 13 · demo/user/release-keys".into(),
                },
                VersionText {
                    did: 0xDA04,
                    label: "Android security patch level",
                    text: "2026-02-01".into(),
                },
            ],
        },
        simple(
            0x1801,
            "DIM",
            "Driver information module",
            30000050,
            10000050,
            "2.8.14",
        ),
        simple(
            0x1635,
            "BECM",
            "Battery energy control module",
            30000060,
            10000060,
            "4.2.0.7",
        ),
        simple(
            0x1602,
            "VCU1",
            "Vehicle control unit",
            30000070,
            10000070,
            "11.3.2",
        ),
        simple(
            0x1634,
            "OBC",
            "On-board charger",
            30000080,
            10000080,
            "1.9.4",
        ),
        simple(
            0x1637,
            "IEM",
            "Rear drive unit inverter",
            30000090,
            10000090,
            "6.1.0",
        ),
        simple(
            0x1692,
            "IHFA",
            "Front drive unit inverter",
            30000120,
            10000100,
            "6.1.0",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_samples_agree_on_the_108_cell_layout() {
        // Module voltages, per-cell series and temperatures describe one pack.
        let p = pack();
        assert_eq!(p.modules.len(), MODULE_COUNT);
        let (cells, layout) = cells().checked(Some(p.modules.len() * 4));
        assert!(layout.is_verified_108());
        assert_eq!(cells.soh_pct.as_ref().unwrap().len(), CELL_COUNT);
        let weakest = decode::CellStats::of(cells.soh_pct.as_deref().unwrap()).unwrap();
        assert_eq!(weakest.min_cell, 47);
        assert_eq!(module_temps().count(), MODULE_COUNT * 2);
        assert_eq!(
            temp_histogram().bins.iter().map(|&b| b as u32).sum::<u32>(),
            9992
        );
        assert_eq!(quiescent_histogram().bins.len(), 7);
        assert_eq!(charge().total_sessions(), Some(415));
    }

    #[test]
    fn vehicle_samples_are_scrubbed_and_complete() {
        // Placeholder identity, 0/0 position, every section present.
        assert!(factory_fields().iter().any(|f| f.value.contains(VIN)));
        let g = gnss();
        assert_eq!((g.lat, g.lon), (Some(0.0), Some(0.0)));
        assert_eq!(g.total_in_view(), 33);
        assert_eq!(odometer_check().agreeing(), 33);
        assert_eq!(trip().tm.duration_hhmm().as_deref(), Some("32:57"));
        assert_eq!(clock().year, 2026);
        assert!(build_options().is_some());
        assert_eq!(ihu().orders().len(), 3);
        assert_eq!(tcam().broker.state.as_deref(), Some("CONNECTED"));
        assert!(learned().is_some());
        assert_eq!(software().len(), 9);
    }

    #[test]
    fn drive_samples_have_trusted_bands_and_full_grids() {
        // Both units pass the same checks the real read applies.
        let units = drive_usage();
        assert_eq!(units.len(), 2);
        for u in &units {
            assert!(u.consistent(), "{}", u.name);
            assert!(u.grids_ok(), "{}", u.name);
        }
        let (time, peak) = drive_grids(1.0);
        assert_eq!(time.len(), GRID_ROWS * GRID_COLS);
        assert_eq!(peak.len(), time.len());
    }
}
