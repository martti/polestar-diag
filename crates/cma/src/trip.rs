//! DIM trip computer: the TM (long-term) and TA (automatic) trip meters,
//! the range shown and the displayed state of charge.
//!
//! Verified on a 2022 Polestar 2 against the car's trip screens before
//! and after a 27 km drive (2026-11-21).
//!
//! Many of these DIDs are 5-byte "status values": a 3-byte big-endian
//! value followed by two status bytes, `00 01` when the value is valid.
//! A record that is not available reads `03 00 00 00 00`; a trip meter
//! that has been reset reads all zeros.

use transport::uds::read_data_by_identifier;
use transport::DiagnosticTransport;

use crate::decode::DecodeError;

/// DIM (Driver Information Module) DoIP address.
pub const DIM: u16 = 0x1801;

/// TM (long-term trip) distance, 0.1 km.
pub const TM_DISTANCE_DID: u16 = 0xD936;
/// TA (automatic trip) distance, 0.1 km.
pub const TA_DISTANCE_DID: u16 = 0xD937;
/// TM average consumption, 0.1 kWh/100 km (status value).
pub const TM_CONSUMPTION_DID: u16 = 0xD97E;
/// TA average consumption, 0.1 kWh/100 km (status value).
pub const TA_CONSUMPTION_DID: u16 = 0xD97F;
/// Range shown on the display, km (status value).
pub const RANGE_DID: u16 = 0xD981;
/// TM average speed, km/h (status value).
pub const TM_AVG_SPEED_DID: u16 = 0xD984;
/// TA average speed, km/h (status value).
pub const TA_AVG_SPEED_DID: u16 = 0xD985;
/// TM driving time, whole hours.
pub const TM_HOURS_DID: u16 = 0xD987;
/// TM driving time, minutes past the hour.
pub const TM_MINUTES_DID: u16 = 0xD988;
/// TA driving time, whole hours.
pub const TA_HOURS_DID: u16 = 0xD989;
/// TA driving time, minutes past the hour.
pub const TA_MINUTES_DID: u16 = 0xD98A;
/// State of charge as displayed, 0.1 %.
pub const DISPLAYED_SOC_DID: u16 = 0xDA51;
/// The car's clock (date and time as shown on the display).
pub const CLOCK_DID: u16 = 0xD930;

fn need(data: &[u8], n: usize, field: &'static str) -> Result<(), DecodeError> {
    if data.len() < n {
        Err(DecodeError::Truncated {
            field,
            need: n,
            got: data.len(),
        })
    } else {
        Ok(())
    }
}

/// Decode a trip distance (`0xD936` / `0xD937`) in km.
///
/// Wire format: 6–7 bytes; bytes 2–4 are a big-endian u24 in 0.1 km.
///
/// ```
/// # use cma::trip::decode_trip_distance_km;
/// let km = decode_trip_distance_km(&[0, 0, 0x01, 0x28, 0xEF, 0, 0]).unwrap();
/// assert!((km - 7601.5).abs() < 0.01);
/// ```
pub fn decode_trip_distance_km(data: &[u8]) -> Result<f32, DecodeError> {
    need(data, 5, "trip_distance")?;
    Ok(u32::from_be_bytes([0, data[2], data[3], data[4]]) as f32 / 10.0)
}

/// Decode a 5-byte status value: `Some(u24)` when the status bytes are
/// `00 01`, `None` otherwise (not available, or a reset trip meter).
pub fn decode_status_value(data: &[u8]) -> Result<Option<u32>, DecodeError> {
    need(data, 5, "status_value")?;
    Ok((data[3..5] == [0x00, 0x01]).then(|| u32::from_be_bytes([0, data[0], data[1], data[2]])))
}

/// Decode a 3-byte big-endian counter (trip hours or minutes).
pub fn decode_u24(data: &[u8]) -> Result<u32, DecodeError> {
    need(data, 3, "u24")?;
    Ok(u32::from_be_bytes([0, data[0], data[1], data[2]]))
}

/// Decode the displayed state of charge (`0xDA51`) in percent.
///
/// Wire format: 4 bytes; bytes 1–2 are a big-endian u16 in 0.1 %.
pub fn decode_displayed_soc(data: &[u8]) -> Result<f32, DecodeError> {
    need(data, 3, "displayed_soc")?;
    Ok(u16::from_be_bytes([data[1], data[2]]) as f32 / 10.0)
}

/// The car's clock, as kept by the DIM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DimClock {
    /// Year, e.g. 2026.
    pub year: u16,
    /// Month, 1-12.
    pub month: u8,
    /// Day of the month, 1-31.
    pub day: u8,
    /// Hour, 0-23.
    pub hour: u8,
    /// Minute, 0-59.
    pub minute: u8,
    /// Second, 0-59.
    pub second: u8,
}

impl std::fmt::Display for DimClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// Decode the DIM clock (`0xD930`).
///
/// Wire format, 9 bytes: `00`, hour, minute, second, year (u16 big-endian),
/// month, day, `00`. Verified against the time of two reads on 2026-11-21
/// (09:50:37 and 10:59:38). Out-of-range fields are rejected.
///
/// ```
/// # use cma::trip::decode_dim_clock;
/// let c = decode_dim_clock(&[0x00, 0x0A, 0x3B, 0x26, 0x07, 0xEA, 0x0B, 0x15, 0x00]).unwrap();
/// assert_eq!(c.to_string(), "2026-11-21 10:59:38");
/// ```
pub fn decode_dim_clock(data: &[u8]) -> Result<DimClock, DecodeError> {
    need(data, 8, "dim_clock")?;
    let c = DimClock {
        hour: data[1],
        minute: data[2],
        second: data[3],
        year: u16::from_be_bytes([data[4], data[5]]),
        month: data[6],
        day: data[7],
    };
    let valid = c.hour < 24
        && c.minute < 60
        && c.second < 60
        && (1..=12).contains(&c.month)
        && (1..=31).contains(&c.day)
        && c.year >= 2000;
    if valid {
        Ok(c)
    } else {
        Err(DecodeError::BadLength {
            field: "dim_clock",
            got: data.len(),
        })
    }
}

/// Read the DIM clock; `None` if it doesn't answer or decode.
pub fn read_dim_clock<T: DiagnosticTransport>(t: &mut T) -> Option<DimClock> {
    read_data_by_identifier(t, DIM, CLOCK_DID)
        .ok()
        .and_then(|d| decode_dim_clock(&d).ok())
}

/// One trip meter. Fields are `None` when the DID didn't answer or the
/// value isn't available (e.g. TA right after it has reset).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Trip {
    /// Distance, km.
    pub distance_km: Option<f32>,
    /// Average consumption, kWh/100 km.
    pub consumption_kwh_per_100km: Option<f32>,
    /// Average speed, km/h.
    pub avg_speed_kmh: Option<u32>,
    /// Driving time, minutes.
    pub duration_min: Option<u32>,
}

impl Trip {
    /// Driving time formatted like the car shows it, e.g. `"32:57"`.
    pub fn duration_hhmm(&self) -> Option<String> {
        self.duration_min
            .map(|m| format!("{}:{:02}", m / 60, m % 60))
    }
}

/// Everything the DIM trip computer shows.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TripComputer {
    /// TM, the long-term trip meter.
    pub tm: Trip,
    /// TA, the automatic trip meter (resets after the car has stood).
    pub ta: Trip,
    /// Range shown on the display, km.
    pub range_km: Option<u32>,
    /// State of charge as displayed, percent.
    pub displayed_soc_pct: Option<f32>,
}

/// Read the trip computer from the DIM. Each value that fails to read or
/// decode is left as `None`.
pub fn read_trip_computer<T: DiagnosticTransport>(t: &mut T) -> TripComputer {
    let mut read = |did: u16| read_data_by_identifier(t, DIM, did).ok();
    let mut trip = |dist, cons, speed, hours, mins| {
        let hours = read(hours).and_then(|d| decode_u24(&d).ok());
        let mins = read(mins).and_then(|d| decode_u24(&d).ok());
        Trip {
            distance_km: read(dist).and_then(|d| decode_trip_distance_km(&d).ok()),
            consumption_kwh_per_100km: read(cons)
                .and_then(|d| decode_status_value(&d).ok().flatten())
                .map(|v| v as f32 / 10.0),
            avg_speed_kmh: read(speed).and_then(|d| decode_status_value(&d).ok().flatten()),
            duration_min: hours.zip(mins).map(|(h, m)| h * 60 + m),
        }
    };
    let tm = trip(
        TM_DISTANCE_DID,
        TM_CONSUMPTION_DID,
        TM_AVG_SPEED_DID,
        TM_HOURS_DID,
        TM_MINUTES_DID,
    );
    let ta = trip(
        TA_DISTANCE_DID,
        TA_CONSUMPTION_DID,
        TA_AVG_SPEED_DID,
        TA_HOURS_DID,
        TA_MINUTES_DID,
    );
    TripComputer {
        tm,
        ta,
        range_km: read(RANGE_DID).and_then(|d| decode_status_value(&d).ok().flatten()),
        displayed_soc_pct: read(DISPLAYED_SOC_DID).and_then(|d| decode_displayed_soc(&d).ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use transport::{Error, Result};

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// DIM responses from our car, 2026-11-21, before and after a 27 km drive.
    /// Screens: TM 7575 km / 20.9 kWh/100 km / 32:26 / 60 km/h, TA empty,
    /// range 320 km -> TM 7601.5 / 20.9 / 32:57 / 60, TA 27.4 / 22.8 / 0:30
    /// / 57, range 290 km, SoC 79 %.
    const PRE: &[(u16, &str)] = &[
        (0xD936, "00000127DC0000"),
        (0xD937, "000000000000"),
        (0xD97E, "0000D10001"),
        (0xD97F, "0000000000"),
        (0xD981, "0001400001"),
        (0xD984, "00003C0001"),
        (0xD985, "0000000000"),
        (0xD987, "000020"),
        (0xD988, "00001A"),
        (0xD989, "000000"),
        (0xD98A, "000000"),
        (0xDA51, "00038400"),
    ];
    const POST: &[(u16, &str)] = &[
        (0xD936, "00000128EF0000"),
        (0xD937, "000000011200"),
        (0xD97E, "0000D10001"),
        (0xD97F, "0000E40001"),
        (0xD981, "0001220001"),
        (0xD984, "00003C0001"),
        (0xD985, "0000390001"),
        (0xD987, "000020"),
        (0xD988, "000039"),
        (0xD989, "000000"),
        (0xD98A, "00001E"),
        (0xDA51, "00031600"),
    ];

    /// Minimal fake DIM answering RDBI from a table.
    struct FakeDim {
        dids: HashMap<u16, Vec<u8>>,
        pending: Option<Vec<u8>>,
    }

    impl FakeDim {
        fn new(table: &[(u16, &str)]) -> Self {
            FakeDim {
                dids: table.iter().map(|(d, h)| (*d, hex(h))).collect(),
                pending: None,
            }
        }
    }

    impl DiagnosticTransport for FakeDim {
        fn send(&mut self, target: u16, uds: &[u8]) -> Result<()> {
            assert_eq!(target, DIM);
            let did = u16::from_be_bytes([uds[1], uds[2]]);
            self.pending = Some(match self.dids.get(&did) {
                Some(data) => [&[0x62, uds[1], uds[2]][..], data].concat(),
                None => vec![0x7F, 0x22, 0x31],
            });
            Ok(())
        }
        fn recv(&mut self) -> Result<(u16, Vec<u8>)> {
            self.pending
                .take()
                .map(|r| (DIM, r))
                .ok_or(Error::Timeout("no request"))
        }
    }

    #[test]
    fn decodes_status_values() {
        assert_eq!(decode_status_value(&hex("0001400001")).unwrap(), Some(320));
        assert_eq!(decode_status_value(&hex("0300000000")).unwrap(), None); // not available
        assert_eq!(decode_status_value(&hex("0000000000")).unwrap(), None); // reset
        assert!(decode_status_value(&hex("00014000")).is_err());
    }

    #[test]
    fn trip_computer_before_drive_matches_screens() {
        let tc = read_trip_computer(&mut FakeDim::new(PRE));
        assert!((tc.tm.distance_km.unwrap() - 7574.0).abs() < 0.01);
        assert_eq!(tc.tm.consumption_kwh_per_100km, Some(20.9));
        assert_eq!(tc.tm.avg_speed_kmh, Some(60));
        assert_eq!(tc.tm.duration_hhmm().as_deref(), Some("32:26"));
        // TA had reset: distance 0, the status values not set.
        assert_eq!(tc.ta.distance_km, Some(0.0));
        assert_eq!(tc.ta.consumption_kwh_per_100km, None);
        assert_eq!(tc.ta.avg_speed_kmh, None);
        assert_eq!(tc.range_km, Some(320));
        assert_eq!(tc.displayed_soc_pct, Some(90.0));
    }

    #[test]
    fn trip_computer_after_drive_matches_screens() {
        let tc = read_trip_computer(&mut FakeDim::new(POST));
        assert!((tc.tm.distance_km.unwrap() - 7601.5).abs() < 0.01);
        assert_eq!(tc.tm.duration_hhmm().as_deref(), Some("32:57"));
        assert!((tc.ta.distance_km.unwrap() - 27.4).abs() < 0.01);
        assert_eq!(tc.ta.consumption_kwh_per_100km, Some(22.8));
        assert_eq!(tc.ta.avg_speed_kmh, Some(57));
        assert_eq!(tc.ta.duration_hhmm().as_deref(), Some("0:30"));
        assert_eq!(tc.range_km, Some(290));
        assert_eq!(tc.displayed_soc_pct, Some(79.0));
    }

    #[test]
    fn decodes_dim_clock_and_rejects_garbage() {
        let before = decode_dim_clock(&hex("0009322507EA0B1500")).unwrap();
        assert_eq!(before.to_string(), "2026-11-21 09:50:37");
        assert!(decode_dim_clock(&hex("0019322507EA0B1500")).is_err()); // hour 25
        assert!(decode_dim_clock(&hex("0009322507EA0D1500")).is_err()); // month 13
        assert!(decode_dim_clock(&hex("0009322507")).is_err()); // truncated
        let mut dim = FakeDim::new(&[(0xD930, "000A3B2607EA0B1500")]);
        assert_eq!(
            read_dim_clock(&mut dim).unwrap().to_string(),
            "2026-11-21 10:59:38"
        );
    }

    #[test]
    fn missing_dids_stay_none() {
        let tc = read_trip_computer(&mut FakeDim::new(&[(0xD981, "0001220001")]));
        assert_eq!(tc.range_km, Some(290));
        assert_eq!(tc.tm, Trip::default());
        assert_eq!(tc.displayed_soc_pct, None);
    }

    // Bytes 2–4 are a u24 in 0.1 km (PRE odometer trip: 7574.0 km).
    #[test]
    fn decodes_trip_distance() {
        assert!((decode_trip_distance_km(&hex("00000127DC0000")).unwrap() - 7574.0).abs() < 0.01);
        assert_eq!(decode_trip_distance_km(&hex("000000000000")).unwrap(), 0.0);
        assert!(decode_trip_distance_km(&[0, 0, 1, 2]).is_err());
    }

    // Plain 3-byte big-endian counter.
    #[test]
    fn decodes_u24_counters() {
        assert_eq!(decode_u24(&hex("000039")).unwrap(), 57);
        assert_eq!(decode_u24(&[0x01, 0x02, 0x03]).unwrap(), 0x01_0203);
        assert!(matches!(
            decode_u24(&[1, 2]),
            Err(DecodeError::Truncated {
                need: 3,
                got: 2,
                ..
            })
        ));
    }

    // Bytes 1–2 in 0.1 % (90.0 % before the drive, 79.0 % after).
    #[test]
    fn decodes_displayed_soc() {
        assert_eq!(decode_displayed_soc(&hex("00038400")).unwrap(), 90.0);
        assert_eq!(decode_displayed_soc(&hex("00031600")).unwrap(), 79.0);
        assert!(decode_displayed_soc(&[0x00, 0x03]).is_err());
    }
}
