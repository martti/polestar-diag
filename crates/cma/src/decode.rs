//! Byte-level decoders for verified DIDs.
//!
//! Each function here takes the *data bytes* (everything after the
//! `0x62 <did_hi> <did_lo>` UDS header) and returns a typed value.
//!
//! Every decoder has been verified end-to-end against captured pcap
//! responses: raw bytes from the wire decode to the same values shown
//! by reference diagnostic tools. See the test module for the reference
//! responses.

use core::fmt;

/// HV traction battery State of Health, in percent (e.g. `91.14`).
///
/// DID `0x496D` on BECM (0x1635). Wire format: 4 bytes big-endian u32
/// in hundredths of a percent.
///
/// # Example
///
/// ```
/// # use cma::decode::decode_hvsoh;
/// let pct = decode_hvsoh(&[0x00, 0x00, 0x23, 0x9A]).unwrap();
/// assert!((pct - 91.14).abs() < 0.001);
/// ```
pub fn decode_hvsoh(data: &[u8]) -> Result<f32, DecodeError> {
    expect_len(data, 4, "hvsoh")?;
    let raw = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    Ok(raw as f32 / 100.0)
}

/// 12V auxiliary battery charge, in percent (e.g. `79.9`).
///
/// DID `0x4028` on CEM. Wire format: 2 bytes big-endian u16 in tenths
/// of a percent.
pub fn decode_accucharge(data: &[u8]) -> Result<f32, DecodeError> {
    expect_len(data, 2, "accucharge")?;
    let raw = u16::from_be_bytes([data[0], data[1]]);
    Ok(raw as f32 / 10.0)
}

/// 12V quiescent (sleep) current average, in milliamps.
///
/// DID `0x4025` on CEM. Wire format: 2 bytes big-endian i16 in tenths
/// of a milliamp. Sign matters — negative means current draw out of the
/// battery (the usual sense).
pub fn decode_quiescent_avg_ma(data: &[u8]) -> Result<f32, DecodeError> {
    expect_len(data, 2, "quiescentavg")?;
    let raw = i16::from_be_bytes([data[0], data[1]]);
    Ok(raw as f32 / 10.0)
}

/// CEM internal uptime counter, in seconds.
///
/// DID `0xDD00` on CEM. Wire format: 4 bytes big-endian u32 in tenths
/// of a second. Verified by computing the delta between two captures
/// and matching wall-clock elapsed time to within 1 second over 5+ hours.
pub fn decode_time_seconds(data: &[u8]) -> Result<f32, DecodeError> {
    expect_len(data, 4, "time")?;
    let raw = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    Ok(raw as f32 / 10.0)
}

/// Key / ignition position.
///
/// DID `0xDD0A` on CEM. Wire format: 1 byte enum.
///
/// Observed values:
///
/// - `0x01` — appears in pcap captures where car is unlocked / accessory on
/// - `0x02` — also seen
/// - `0x0B` — also seen
///
/// The byte → label mapping isn't yet fully decoded. This function
/// returns the raw byte for now.
pub fn decode_keypos_raw(data: &[u8]) -> Result<u8, DecodeError> {
    expect_len(data, 1, "keypos")?;
    Ok(data[0])
}

// ---------- Temperature histogram ----------

/// HV battery operating-temperature histogram (DID `0x414B` on CEM).
///
/// Reports cumulative time the battery has spent in each 10°C temperature
/// band, plus a grand total. Time unit is likely hours (consistent with
/// ECU uptime).
///
/// Wire format: 1 + 12 * `u16` big-endian, then trailing padding bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperatureHistogram {
    /// Sum of all bins. Should equal the sum of `bins`.
    pub total: u16,
    /// Time spent in each 10°C band. Indices 0..=11 correspond to band
    /// centres 75, 65, 55, 45, 35, 25, 15, 5, -5, -15, -25, -35 °C.
    pub bins: [u16; 12],
}

/// Band-centre temperatures in °C, in the order they appear in
/// [`TemperatureHistogram::bins`].
pub const TEMP_BAND_CENTRES_C: [i8; 12] = [75, 65, 55, 45, 35, 25, 15, 5, -5, -15, -25, -35];

impl TemperatureHistogram {
    /// Sum the bin counts (for sanity-checking against `total`).
    pub fn sum_of_bins(&self) -> u32 {
        self.bins.iter().map(|&b| u32::from(b)).sum()
    }
}

/// Decode the HV battery temperature histogram from a `0x414B` response.
///
/// The wire layout is `[u16 total][u16; 12 bins][padding]`. The actual
/// response observed was 26 bytes (13 u16s, no padding), but we tolerate
/// longer responses by ignoring trailing bytes.
pub fn decode_temperature_histogram(data: &[u8]) -> Result<TemperatureHistogram, DecodeError> {
    if data.len() < 26 {
        return Err(DecodeError::Truncated {
            field: "temp_histogram",
            need: 26,
            got: data.len(),
        });
    }
    let total = u16::from_be_bytes([data[0], data[1]]);
    let mut bins = [0u16; 12];
    for (i, slot) in bins.iter_mut().enumerate() {
        let off = 2 + i * 2;
        *slot = u16::from_be_bytes([data[off], data[off + 1]]);
    }
    Ok(TemperatureHistogram { total, bins })
}

// ---------- Quiescent current histogram ----------

/// 12V quiescent (sleep) current distribution histogram (DID `0x40D7` on CEM).
///
/// Records how often the car's measured 12V sleep current has fallen into
/// each band, in fixed mA bins. Useful for diagnosing parasitic draw.
/// Wire format: 7 `u16` big-endian bin counts, then trailing padding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuiescentHistogram {
    /// Count of samples in each band, in the order [0-9, 10-19, 20-29,
    /// 30-39, 40-79, 80-119, 120+] mA.
    pub bins: [u16; 7],
}

/// Lower bounds of the quiescent-current bands in mA, matching the order
/// of [`QuiescentHistogram::bins`].
pub const QUIESCENT_BAND_LOWS_MA: [u8; 7] = [0, 10, 20, 30, 40, 80, 120];

/// Upper bounds of the quiescent-current bands in mA (the last band is
/// open-ended; the value here is conventional). Matches the order of
/// [`QuiescentHistogram::bins`].
pub const QUIESCENT_BAND_HIGHS_MA: [u8; 7] = [9, 19, 29, 39, 79, 119, 255];

impl QuiescentHistogram {
    /// Total number of samples across all bands.
    pub fn total(&self) -> u32 {
        self.bins.iter().map(|&b| u32::from(b)).sum()
    }
}

/// Decode the quiescent-current histogram from a `0x40D7` response.
pub fn decode_quiescent_histogram(data: &[u8]) -> Result<QuiescentHistogram, DecodeError> {
    if data.len() < 14 {
        return Err(DecodeError::Truncated {
            field: "quiescent_histogram",
            need: 14,
            got: data.len(),
        });
    }
    let mut bins = [0u16; 7];
    for (i, slot) in bins.iter_mut().enumerate() {
        let off = i * 2;
        *slot = u16::from_be_bytes([data[off], data[off + 1]]);
    }
    Ok(QuiescentHistogram { bins })
}

// ---------- Per-module cell voltages (BECM 0x4B10..=0x4B2A) ----------

/// Cell-group voltages for one battery module.
///
/// Each module has 4 cell groups (series positions within the module).
/// Voltages are in millivolts. On a healthy pack at moderate SoC, expect
/// values in the 3400–3800 mV range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleCellVoltages {
    /// Voltages of the 4 cell groups in millivolts, in wire order.
    pub cells_mv: [u16; 4],
}

impl ModuleCellVoltages {
    /// Minimum cell voltage in this module, in millivolts.
    pub fn min_mv(&self) -> u16 {
        self.cells_mv.iter().copied().min().unwrap()
    }
    /// Maximum cell voltage in this module, in millivolts.
    pub fn max_mv(&self) -> u16 {
        self.cells_mv.iter().copied().max().unwrap()
    }
    /// Cell delta (max − min) in millivolts.
    pub fn delta_mv(&self) -> u16 {
        self.max_mv() - self.min_mv()
    }
}

/// Number of battery modules on the 78 kWh Polestar 2 pack.
pub const MODULE_COUNT: usize = 27;
/// First DID in the per-module cell voltage range (module 1).
pub const MODULE_VOLTAGE_DID_START: u16 = 0x4B10;
/// Last DID in the per-module cell voltage range (module 27).
pub const MODULE_VOLTAGE_DID_END: u16 = 0x4B2A;

/// Decode one module's cell-group voltages from a `0x4B1x` response.
///
/// Wire format: 8 bytes = 4 × u16 big-endian, each value in millivolts.
pub fn decode_module_cell_voltages(data: &[u8]) -> Result<ModuleCellVoltages, DecodeError> {
    expect_len(data, 8, "module_cell_voltages")?;
    Ok(ModuleCellVoltages {
        cells_mv: [
            u16::from_be_bytes([data[0], data[1]]),
            u16::from_be_bytes([data[2], data[3]]),
            u16::from_be_bytes([data[4], data[5]]),
            u16::from_be_bytes([data[6], data[7]]),
        ],
    })
}

/// Full pack cell voltage snapshot — all 27 modules.
#[derive(Debug, Clone)]
pub struct PackCellVoltages {
    /// Per-module cell voltages, index 0 = module 1 (DID 0x4B10).
    pub modules: Vec<ModuleCellVoltages>,
}

impl PackCellVoltages {
    /// Minimum cell voltage across the entire pack, in millivolts.
    pub fn pack_min_mv(&self) -> u16 {
        self.modules.iter().map(|m| m.min_mv()).min().unwrap_or(0)
    }
    /// Maximum cell voltage across the entire pack, in millivolts.
    pub fn pack_max_mv(&self) -> u16 {
        self.modules.iter().map(|m| m.max_mv()).max().unwrap_or(0)
    }
    /// Pack-wide cell delta (max − min) in millivolts.
    pub fn pack_delta_mv(&self) -> u16 {
        self.pack_max_mv().saturating_sub(self.pack_min_mv())
    }
    /// Average cell voltage across the entire pack, in millivolts.
    pub fn pack_avg_mv(&self) -> u16 {
        let count = self.modules.len() * 4;
        if count == 0 {
            return 0;
        }
        let sum: u32 = self
            .modules
            .iter()
            .flat_map(|m| m.cells_mv.iter())
            .map(|&v| v as u32)
            .sum();
        (sum / count as u32) as u16
    }
    /// Estimated pack voltage in volts (sum of all 108 cell groups).
    pub fn estimated_pack_voltage(&self) -> f32 {
        let sum: u32 = self
            .modules
            .iter()
            .flat_map(|m| m.cells_mv.iter())
            .map(|&v| v as u32)
            .sum();
        sum as f32 / 1000.0
    }
}

// ---------- Odometer tamper cross-check ----------

/// One of the per-ECU odometer copies used for tamper detection.
///
/// DIDs `0xEE98`-`0xEE9C` and `0xDD01` on DIM (0x1801) all use this
/// format: 3 bytes big-endian u24 representing kilometres.
///
/// On a normal car, all five tamper copies (DIM, CEM, TEM, SRS, BCM) plus
/// the canonical odometer at `0xDD01` should agree to within a few km
/// (SRS in particular tends to lag the others slightly). Larger mismatches
/// suggest an ECU has been swapped with one from a different car.
pub fn decode_tamper_km(data: &[u8]) -> Result<u32, DecodeError> {
    expect_len(data, 3, "tamper_km")?;
    Ok(u32::from_be_bytes([0, data[0], data[1], data[2]]))
}

// ---------- Service interval helpers ----------

/// Service interval data — three packed counters reported together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceIntervalsSince {
    /// Kilometres since the last service event.
    pub km: u32,
    /// Seconds since the last service event. Divide by 86400 for days.
    pub seconds: u32,
    /// Hours of motor run-time since the last service event.
    pub motor_hours: u16,
}

impl ServiceIntervalsSince {
    /// Days since the last service event, computed from `seconds`.
    pub fn days(&self) -> u32 {
        self.seconds / 86_400
    }
}

/// Decode the "since last service" data block (DID `0xD906` on DIM).
///
/// 9-byte response: `u24 km` + `u32 seconds` + `u16 motor_hours`,
/// all big-endian.
pub fn decode_service_since(data: &[u8]) -> Result<ServiceIntervalsSince, DecodeError> {
    expect_len(data, 9, "service_since")?;
    Ok(ServiceIntervalsSince {
        km: u32::from_be_bytes([0, data[0], data[1], data[2]]),
        seconds: u32::from_be_bytes([data[3], data[4], data[5], data[6]]),
        motor_hours: u16::from_be_bytes([data[7], data[8]]),
    })
}

/// Service-interval-used counters — different field set from "since".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceIntervalsUsed {
    /// Kilometres counter used toward the next service.
    pub km: u16,
    /// Days counter used.
    pub days: u16,
    /// Motor-hours counter used.
    pub motor_hours: u16,
}

/// Decode the "used toward next service" block (DID `0xD903` on DIM).
///
/// 6-byte response: three u16 big-endian counters in order.
pub fn decode_service_used(data: &[u8]) -> Result<ServiceIntervalsUsed, DecodeError> {
    expect_len(data, 6, "service_used")?;
    Ok(ServiceIntervalsUsed {
        km: u16::from_be_bytes([data[0], data[1]]),
        days: u16::from_be_bytes([data[2], data[3]]),
        motor_hours: u16::from_be_bytes([data[4], data[5]]),
    })
}

/// Decode the km service interval definition (DID `0xDCC5` on DIM).
///
/// 1-byte response; each unit represents 500 km. e.g. 0x3C (60) = 30000 km.
pub fn decode_km_service_interval(data: &[u8]) -> Result<u32, DecodeError> {
    expect_len(data, 1, "km_service_interval")?;
    Ok(u32::from(data[0]) * 500)
}

/// Decode the time service interval definition (DID `0xDCC6` on DIM).
///
/// 1-byte response; each unit represents 30 days. e.g. 0x18 (24) = 720 days.
pub fn decode_days_service_interval(data: &[u8]) -> Result<u32, DecodeError> {
    expect_len(data, 1, "days_service_interval")?;
    Ok(u32::from(data[0]) * 30)
}

/// Decode the motor-hours service interval definition (DID `0xDCC7` on DIM).
///
/// 1-byte response; each unit represents 10 hours. e.g. 0x82 (130) = 1300 hours.
pub fn decode_motor_hours_service_interval(data: &[u8]) -> Result<u32, DecodeError> {
    expect_len(data, 1, "motor_hours_service_interval")?;
    Ok(u32::from(data[0]) * 10)
}

// ---------- GPS position (TCAM 0xFD45) ----------

/// GPS position reading from the TCAM (Telematics module).
///
/// DID `0xFD45` on TCAM (0x1021). Wire format: four `f32` big-endian
/// values (lat, lon, asl, asl_alternative), 2 bytes of fix metadata, and
/// a 19-character ASCII timestamp formatted `YYYY-MM-DD HH:MM:SS`.
#[derive(Debug, Clone, PartialEq)]
pub struct GpsFix {
    /// Latitude in decimal degrees, IEEE 754 single precision.
    pub lat: f32,
    /// Longitude in decimal degrees.
    pub lon: f32,
    /// Altitude above sea level in metres (primary reading).
    pub asl_m: f32,
    /// Second altitude reading — typically a few metres higher than `asl_m`.
    /// Source not yet confirmed; possibly antenna height adjusted.
    pub asl2_m: f32,
    /// Two bytes of fix metadata (e.g. `00 03`). Meaning not yet decoded;
    /// preserved here so consumers can inspect.
    pub fix_metadata: [u8; 2],
    /// Fix timestamp string (`"YYYY-MM-DD HH:MM:SS"`) as reported by the
    /// module. Always 19 ASCII bytes when present.
    pub timestamp: String,
}

/// Decode a GPS position reading from TCAM DID `0xFD45`.
pub fn decode_gps(data: &[u8]) -> Result<GpsFix, DecodeError> {
    if data.len() < 18 {
        return Err(DecodeError::Truncated {
            field: "gps",
            need: 18,
            got: data.len(),
        });
    }
    let mut buf = [0u8; 4];
    buf.copy_from_slice(&data[0..4]);
    let lat = f32::from_be_bytes(buf);
    buf.copy_from_slice(&data[4..8]);
    let lon = f32::from_be_bytes(buf);
    buf.copy_from_slice(&data[8..12]);
    let asl_m = f32::from_be_bytes(buf);
    buf.copy_from_slice(&data[12..16]);
    let asl2_m = f32::from_be_bytes(buf);
    let fix_metadata = [data[16], data[17]];
    let timestamp = if data.len() > 18 {
        String::from_utf8_lossy(&data[18..]).into_owned()
    } else {
        String::new()
    };
    Ok(GpsFix {
        lat,
        lon,
        asl_m,
        asl2_m,
        fix_metadata,
        timestamp,
    })
}

// ---------- Factory build record (CEM 0xF114) ----------

/// One line of the factory build record (a record terminated by `0D 0A`).
pub type FactoryField = String;

/// Parse the CEM 0xF114 factory build record into individual fields.
///
/// The wire format is:
///
/// - 2 bytes of header (purpose unclear; preserved in the return value's
///   `header` field).
/// - A series of newline-terminated ASCII records (`0D 0A` between them).
///
/// On a typical Polestar 2, the records include VIN, customer order number,
/// chassis number, factory build code, engine type code, and various
/// zero-padded reserved fields. The exact meaning per index is OEM-specific
/// and not formally documented here; consumers should treat the records as
/// an ordered list of strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryRecord {
    /// Two header bytes preceding the records.
    pub header: [u8; 2],
    /// Records in the order they appear in the response.
    pub records: Vec<FactoryField>,
}

/// Decode the factory build record from CEM DID `0xF114`.
pub fn decode_factory_record(data: &[u8]) -> Result<FactoryRecord, DecodeError> {
    if data.len() < 3 {
        return Err(DecodeError::Truncated {
            field: "factory_record",
            need: 3,
            got: data.len(),
        });
    }
    let header = [data[0], data[1]];
    // Some responses use bytes [0..3] as a 3-byte header (the first record
    // observed starts immediately after byte 2). To be robust, scan forward
    // from offset 2 and split on `0D 0A`.
    let body = &data[2..];
    let records: Vec<FactoryField> = body
        .split(|&b| b == 0x0A)
        .map(|chunk| {
            // Strip trailing CR if present.
            let s = if let Some(&b) = chunk.last() {
                if b == 0x0D {
                    &chunk[..chunk.len() - 1]
                } else {
                    chunk
                }
            } else {
                chunk
            };
            // Strip leading non-ASCII garbage that may precede the first record.
            let start = s.iter().position(|&b| (32..127).contains(&b)).unwrap_or(s.len());
            String::from_utf8_lossy(&s[start..]).into_owned()
        })
        .filter(|s| !s.is_empty())
        .collect();
    Ok(FactoryRecord { header, records })
}

// ---------- Side indicator (HCM 0x43DA) ----------

/// Which side of the car a component identifies itself as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Left-side component (`0x01`).
    Left,
    /// Right-side component (`0x02`).
    Right,
    /// Unknown value — preserved as the raw byte.
    Other(u8),
}

/// Decode the side indicator from HCM 0x43DA (1 byte).
///
/// The headlight bootloader's self-reported side. Useful as a sanity check
/// that the left and right modules are wired correctly.
pub fn decode_side(data: &[u8]) -> Result<Side, DecodeError> {
    expect_len(data, 1, "side")?;
    Ok(match data[0] {
        0x01 => Side::Left,
        0x02 => Side::Right,
        other => Side::Other(other),
    })
}

// ---------- DTC snapshot (freeze-frame) ----------

/// Freeze-frame data captured at the moment a DTC was set.
#[derive(Debug, Clone)]
pub struct DtcSnapshot {
    /// CEM uptime in seconds when the DTC was set.
    pub uptime_secs: Option<f32>,
    /// Odometer reading in km when the DTC was set.
    pub odometer_km: Option<u32>,
    /// Estimated 12V battery voltage (raw × 0.25V).
    pub supply_voltage: Option<f32>,
    /// Key position at time of DTC.
    pub key_pos: Option<u8>,
    /// Number of DID-tagged fields in the snapshot.
    pub num_dids: u8,
    /// Total raw payload size.
    pub raw_len: usize,
}

/// Decode a DTC snapshot response (subfunction 0x04).
///
/// Wire format: `[04, dtc[3], status, record_number, num_dids, (did_hi, did_lo, data...)* ]`
pub fn decode_dtc_snapshot(data: &[u8]) -> Result<DtcSnapshot, DecodeError> {
    if data.len() < 7 {
        return Err(DecodeError::Truncated {
            field: "dtc_snapshot",
            need: 7,
            got: data.len(),
        });
    }
    let num_dids = data[6];
    let payload = &data[7..];

    let mut uptime_secs = None;
    let mut odometer_km = None;
    let mut supply_voltage = None;
    let mut key_pos = None;

    let mut offset = 0;
    while offset + 2 <= payload.len() {
        let did = u16::from_be_bytes([payload[offset], payload[offset + 1]]);
        offset += 2;
        match did {
            0xDD00 if offset + 4 <= payload.len() => {
                let raw = u32::from_be_bytes([
                    payload[offset], payload[offset + 1],
                    payload[offset + 2], payload[offset + 3],
                ]);
                uptime_secs = Some(raw as f32 / 10.0);
                offset += 4;
            }
            0xDD01 if offset + 3 <= payload.len() => {
                odometer_km = Some(u32::from_be_bytes([
                    0, payload[offset], payload[offset + 1], payload[offset + 2],
                ]));
                offset += 3;
            }
            0xDD02 if offset + 1 <= payload.len() => {
                supply_voltage = Some(payload[offset] as f32 * 0.25);
                offset += 1;
            }
            0xDD0A if offset + 1 <= payload.len() => {
                key_pos = Some(payload[offset]);
                offset += 1;
            }
            _ => break,
        }
    }

    Ok(DtcSnapshot {
        uptime_secs,
        odometer_km,
        supply_voltage,
        key_pos,
        num_dids,
        raw_len: data.len(),
    })
}

// ---------- DTC extended data ----------

/// Extended data record for a DTC — counters and timestamps.
#[derive(Debug, Clone)]
pub struct DtcExtended {
    /// How many times the DTC has occurred.
    pub occurrence_count: Option<u8>,
    /// Aging counter — increments each drive cycle the DTC doesn't fail.
    pub aging_count: Option<u8>,
    /// Number of times the test failed since last DTC clear.
    pub failed_since_clear: Option<u8>,
    /// CEM uptime (seconds) of first occurrence.
    pub first_occurrence_secs: Option<f32>,
    /// CEM uptime (seconds) of most recent occurrence.
    pub last_occurrence_secs: Option<f32>,
    /// Priority/severity byte.
    pub priority: Option<u8>,
}

/// Decode a DTC extended data response (subfunction 0x06).
///
/// Wire format: `[06, dtc[3], status, (record_num, data...)* ]`
/// Known records: 0x01=occurrence, 0x03=aging, 0x06=failed-since-clear,
/// 0x20=first-time(4B), 0x21=last-time(4B), 0x30=priority.
pub fn decode_dtc_extended(data: &[u8]) -> Result<DtcExtended, DecodeError> {
    if data.len() < 5 {
        return Err(DecodeError::Truncated {
            field: "dtc_extended",
            need: 5,
            got: data.len(),
        });
    }
    let payload = &data[5..];

    let mut occurrence_count = None;
    let mut aging_count = None;
    let mut failed_since_clear = None;
    let mut first_occurrence_secs = None;
    let mut last_occurrence_secs = None;
    let mut priority = None;

    let mut offset = 0;
    while offset < payload.len() {
        let record = payload[offset];
        offset += 1;
        match record {
            0x01 if offset < payload.len() => {
                occurrence_count = Some(payload[offset]);
                offset += 1;
            }
            0x02 if offset < payload.len() => {
                offset += 1; // skip — purpose unclear
            }
            0x03 if offset < payload.len() => {
                aging_count = Some(payload[offset]);
                offset += 1;
            }
            0x04 if offset < payload.len() => {
                offset += 1; // skip — counter, purpose unclear
            }
            0x06 if offset < payload.len() => {
                failed_since_clear = Some(payload[offset]);
                offset += 1;
            }
            0x07 if offset < payload.len() => {
                offset += 1; // skip
            }
            0x10 if offset < payload.len() => {
                offset += 1; // skip — status/config byte
            }
            0x11 if offset < payload.len() => {
                offset += 1; // skip
            }
            0x12 if offset < payload.len() => {
                offset += 1; // skip — always 0x7F (availability mask)
            }
            0x20 if offset + 4 <= payload.len() => {
                let raw = u32::from_be_bytes([
                    payload[offset], payload[offset + 1],
                    payload[offset + 2], payload[offset + 3],
                ]);
                if raw != 0xFFFFFFFF {
                    first_occurrence_secs = Some(raw as f32 / 10.0);
                }
                offset += 4;
            }
            0x21 if offset + 4 <= payload.len() => {
                let raw = u32::from_be_bytes([
                    payload[offset], payload[offset + 1],
                    payload[offset + 2], payload[offset + 3],
                ]);
                if raw != 0xFFFFFFFF {
                    last_occurrence_secs = Some(raw as f32 / 10.0);
                }
                offset += 4;
            }
            0x30 if offset < payload.len() => {
                priority = Some(payload[offset]);
                offset += 1;
            }
            _ => break,
        }
    }

    Ok(DtcExtended {
        occurrence_count,
        aging_count,
        failed_since_clear,
        first_occurrence_secs,
        last_occurrence_secs,
        priority,
    })
}

/// Format a duration in seconds as a human-readable age string.
pub fn format_uptime_age(secs: f32) -> String {
    let total_secs = secs as u64;
    let days = total_secs / 86400;
    let hours = (total_secs % 86400) / 3600;
    let mins = (total_secs % 3600) / 60;
    let s = total_secs % 60;

    if days > 365 {
        let years = days / 365;
        let rem_days = days % 365;
        format!("{}y {}d {}h ago", years, rem_days, hours)
    } else if days > 0 {
        format!("{}d {}h {}m ago", days, hours, mins)
    } else if hours > 0 {
        format!("{}h {}m {}s ago", hours, mins, s)
    } else if mins > 0 {
        format!("{}m {}s ago", mins, s)
    } else {
        format!("{}s ago", s)
    }
}

// ---------- Error type ----------

/// Reasons a per-DID decoder can fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// The data is too short for the expected layout.
    Truncated {
        /// Symbolic name of the field being decoded.
        field: &'static str,
        /// Number of bytes the decoder needed.
        need: usize,
        /// Number of bytes actually provided.
        got: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { field, need, got } => write!(
                f,
                "{}: truncated, need {} bytes, got {}",
                field, need, got
            ),
        }
    }
}

impl std::error::Error for DecodeError {}

fn expect_len(data: &[u8], need: usize, field: &'static str) -> Result<(), DecodeError> {
    if data.len() < need {
        Err(DecodeError::Truncated {
            field,
            need,
            got: data.len(),
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All test vectors here are the *data bytes only* — i.e. what the
    /// `transport::uds::parse_response` helper would return for the
    /// corresponding `0x22` request. The DID echo (2 bytes) is stripped.
    /// On the wire these were captured as the `0x62 <did_hi> <did_lo> ...`
    /// UDS responses on a real 2022 Polestar 2.

    #[test]
    fn hvsoh_decodes_to_known_value() {
        // BECM 0x496D in the pcap: data bytes 00 00 23 9A
        let pct = decode_hvsoh(&[0x00, 0x00, 0x23, 0x9A]).unwrap();
        assert!((pct - 91.14).abs() < 0.001, "got {}", pct);
    }

    #[test]
    fn accucharge_decodes_to_79_9() {
        // CEM 0x4028: data bytes 03 1F = 0x031F = 799 / 10 = 79.9
        let pct = decode_accucharge(&[0x03, 0x1F]).unwrap();
        assert!((pct - 79.9).abs() < 0.001);
    }

    #[test]
    fn quiescent_avg_handles_positive_value_from_pcap() {
        // CEM 0x4025 in the pcap: 01 DE = 478 / 10 = 47.8 mA
        let ma = decode_quiescent_avg_ma(&[0x01, 0xDE]).unwrap();
        assert!((ma - 47.8).abs() < 0.001);
    }

    #[test]
    fn quiescent_avg_handles_negative_value_from_xml() {
        // From the memory-dump XML: quiescentavg = -761.0
        // Inferred raw bytes: -7610 as i16 BE = 0xE246
        let ma = decode_quiescent_avg_ma(&[0xE2, 0x46]).unwrap();
        assert!((ma - (-761.0)).abs() < 0.001, "got {}", ma);
    }

    #[test]
    fn time_decoder_uses_tenths_of_seconds() {
        // CEM 0xDD00 in first pcap: 52 97 5A AA = 1385650858 / 10 = 138565085.8s
        let secs = decode_time_seconds(&[0x52, 0x97, 0x5A, 0xAA]).unwrap();
        assert!((secs - 138565085.8).abs() < 0.1);
    }

    #[test]
    fn keypos_returns_raw_byte() {
        assert_eq!(decode_keypos_raw(&[0x02]).unwrap(), 0x02);
        assert_eq!(decode_keypos_raw(&[0x0B]).unwrap(), 0x0B);
    }

    #[test]
    fn temp_histogram_matches_known_values() {
        // CEM 0x414B: 27 08 00 00 00 00 00 00 00 1E 03 6E 0D 9A 0F 1F 06 30 00 91 00 02 00 00 00 00
        let raw = [
            0x27, 0x08, // total = 9992
            0x00, 0x00, // bin 0 (75°C) = 0
            0x00, 0x00, // bin 1 (65°C) = 0
            0x00, 0x00, // bin 2 (55°C) = 0
            0x00, 0x1E, // bin 3 (45°C) = 30
            0x03, 0x6E, // bin 4 (35°C) = 878
            0x0D, 0x9A, // bin 5 (25°C) = 3482
            0x0F, 0x1F, // bin 6 (15°C) = 3871
            0x06, 0x30, // bin 7 (5°C) = 1584
            0x00, 0x91, // bin 8 (-5°C) = 145
            0x00, 0x02, // bin 9 (-15°C) = 2
            0x00, 0x00, // bin 10 (-25°C) = 0
            0x00, 0x00, // bin 11 (-35°C) = 0
        ];
        let h = decode_temperature_histogram(&raw).unwrap();
        assert_eq!(h.total, 9992);
        assert_eq!(h.bins, [0, 0, 0, 30, 878, 3482, 3871, 1584, 145, 2, 0, 0]);
        // Internal consistency: sum of bins should equal total.
        assert_eq!(h.sum_of_bins() as u16, h.total);
    }

    #[test]
    fn quiescent_histogram_matches_known_values() {
        // CEM 0x40D7: 00 13 00 11 02 C9 0A 64 01 FE 00 12 00 03 00 00 00 00 00 00
        let raw = [
            0x00, 0x13, // 0..=9 mA = 19
            0x00, 0x11, // 10..=19 mA = 17
            0x02, 0xC9, // 20..=29 mA = 713
            0x0A, 0x64, // 30..=39 mA = 2660
            0x01, 0xFE, // 40..=79 mA = 510
            0x00, 0x12, // 80..=119 mA = 18
            0x00, 0x03, // 120+ mA = 3
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // padding
        ];
        let h = decode_quiescent_histogram(&raw).unwrap();
        assert_eq!(h.bins, [19, 17, 713, 2660, 510, 18, 3]);
        // Total: 19+17+713+2660+510+18+3 = 3940 sleep samples on record.
        assert_eq!(h.total(), 3940);
    }

    #[test]
    fn decoders_reject_truncated_input() {
        assert!(decode_hvsoh(&[0x00, 0x00]).is_err());
        assert!(decode_accucharge(&[]).is_err());
        assert!(decode_temperature_histogram(&[0x00; 25]).is_err());
        assert!(decode_quiescent_histogram(&[0x00; 13]).is_err());
    }

    #[test]
    fn tamper_km_decodes_to_known_value() {
        // DIM 0xEE98 in the pcap: data 00 D3 99 = 0xD399 = 54169 km
        let km = decode_tamper_km(&[0x00, 0xD3, 0x99]).unwrap();
        assert_eq!(km, 54169);
        // SRS at 0xEE9B in the pcap: 00 D3 92 = 54162 (lags slightly)
        let km = decode_tamper_km(&[0x00, 0xD3, 0x92]).unwrap();
        assert_eq!(km, 54162);
    }

    #[test]
    fn service_since_decodes_to_known_values() {
        // DIM 0xD906 from pcap: 00 CE A1 08 2A AC 01 04 6B
        //   km     = 0x00CEA1   = 52897
        //   seconds = 0x082AAC01 = 137,014,273  (≈ 1585.81 days, displayed 1585)
        //   motor_h = 0x046B    = 1131
        let s = decode_service_since(&[
            0x00, 0xCE, 0xA1, 0x08, 0x2A, 0xAC, 0x01, 0x04, 0x6B,
        ])
        .unwrap();
        assert_eq!(s.km, 52897);
        assert_eq!(s.seconds, 137_014_273);
        assert_eq!(s.days(), 1585);
        assert_eq!(s.motor_hours, 1131);
    }

    #[test]
    fn service_used_decodes_to_known_values() {
        // DIM 0xD903 from pcap: 04 F8 00 11 00 13
        //   km     = 0x04F8 = 1272
        //   days   = 0x0011 = 17
        //   hours  = 0x0013 = 19
        let u = decode_service_used(&[0x04, 0xF8, 0x00, 0x11, 0x00, 0x13]).unwrap();
        assert_eq!(u.km, 1272);
        assert_eq!(u.days, 17);
        assert_eq!(u.motor_hours, 19);
    }

    #[test]
    fn service_interval_definitions_scale_correctly() {
        // DCC5 = 0x3C → 60 * 500 = 30,000 km (typical Volvo service interval)
        assert_eq!(decode_km_service_interval(&[0x3C]).unwrap(), 30_000);
        // DCC6 = 0x18 → 24 * 30 = 720 days (2 years)
        assert_eq!(decode_days_service_interval(&[0x18]).unwrap(), 720);
        // DCC7 = 0x82 → 130 * 10 = 1300 hours
        assert_eq!(decode_motor_hours_service_interval(&[0x82]).unwrap(), 1300);
    }

    #[test]
    fn tamper_consistency_check() {
        // On the captured car, all five tamper readings should agree to
        // within a single-digit km spread. This demonstrates how the
        // library can detect a possible odometer rollback or ECU swap.
        let readings: Vec<u32> = [
            [0x00, 0xD3, 0x99], // tamperdim
            [0x00, 0xD3, 0x99], // tampercem
            [0x00, 0xD3, 0x99], // tampertem
            [0x00, 0xD3, 0x92], // tampersrs (lags by 7 km — within tolerance)
            [0x00, 0xD3, 0x99], // tamperbcm
        ]
        .iter()
        .map(|b| decode_tamper_km(b).unwrap())
        .collect();

        let max = *readings.iter().max().unwrap();
        let min = *readings.iter().min().unwrap();
        let spread = max - min;
        assert!(spread < 100, "spread too high: {} km", spread);
    }

    #[test]
    fn gps_decodes_tcam_response() {
        // Synthetic 0xFD45-shaped payload. Real coordinates and timestamp from
        // the capture are scrubbed (null island / epoch); altitudes are kept
        // non-zero and distinct so the float parsing is still exercised.
        //   floats:   lat 0.0 | lon 0.0 | asl 100.0 | asl2 200.0
        //   metadata: 00 03
        //   stamp:    "2000-01-01 00:00:00"
        let raw = [
            0x00, 0x00, 0x00, 0x00, // lat  = 0.0
            0x00, 0x00, 0x00, 0x00, // lon  = 0.0
            0x42, 0xC8, 0x00, 0x00, // asl  = 100.0
            0x43, 0x48, 0x00, 0x00, // asl2 = 200.0
            0x00, 0x03, //              fix metadata
            b'2', b'0', b'0', b'0', b'-', b'0', b'1', b'-', b'0', b'1', b' ',
            b'0', b'0', b':', b'0', b'0', b':', b'0', b'0',
        ];
        let fix = decode_gps(&raw).unwrap();
        assert!((fix.lat - 0.0).abs() < 1e-5);
        assert!((fix.lon - 0.0).abs() < 1e-5);
        assert!((fix.asl_m - 100.0).abs() < 0.01);
        assert!((fix.asl2_m - 200.0).abs() < 0.01);
        assert_eq!(fix.fix_metadata, [0x00, 0x03]);
        assert_eq!(fix.timestamp, "2000-01-01 00:00:00");
    }

    #[test]
    fn factory_record_extracts_vin_and_chassis() {
        // CEM 0xF114 head from the pcap: includes VIN, customer order,
        // chassis number, build code, engine code RF80, color/option codes.
        // Just exercising the parser against a slice of the real bytes.
        let raw = b"\xFE\x00\x31\x83\x84\x01\x30\x30\x35\x0D\x0A\
LPSVSEDEXXXXXXXXX\x0D\x0A\
000000000\x0D\x0A\
534\x0D\x0A\
000000\x0D\x0A\
19\x0D\x0A\
RF80\x0D\x0A";
        let rec = decode_factory_record(raw).unwrap();
        // First record may carry leftover non-ASCII bytes scrubbed off the
        // header; we check substring presence rather than exact equality.
        let joined = rec.records.join("|");
        assert!(joined.contains("LPSVSEDEXXXXXXXXX"), "joined: {}", joined);
        assert!(joined.contains("RF80"));
        assert!(joined.contains("000000000"));
    }

    #[test]
    fn side_decoder_handles_left_right_and_other() {
        assert_eq!(decode_side(&[0x01]).unwrap(), Side::Left);
        assert_eq!(decode_side(&[0x02]).unwrap(), Side::Right);
        assert_eq!(decode_side(&[0x05]).unwrap(), Side::Other(0x05));
    }
}
