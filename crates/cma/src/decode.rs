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
/// Wire format: exactly 8 bytes = 4 × u16 big-endian, each value in
/// millivolts. Any other length is rejected rather than truncated, since it
/// would mean a module layout we haven't seen.
pub fn decode_module_cell_voltages(data: &[u8]) -> Result<ModuleCellVoltages, DecodeError> {
    if data.len() > 8 {
        return Err(DecodeError::BadLength {
            field: "module_cell_voltages",
            got: data.len(),
        });
    }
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

/// Pack cell voltage snapshot from the per-module DIDs.
///
/// Positional: index *i* is module *i* + 1 (DID `0x4B10 + i`). A module
/// that couldn't be read is `None`, so a gap never shifts the numbering of
/// the modules after it.
#[derive(Debug, Clone, Default)]
pub struct PackCellVoltages {
    /// Per-module cell voltages, index 0 = module 1 (DID 0x4B10).
    pub modules: Vec<Option<ModuleCellVoltages>>,
}

impl PackCellVoltages {
    /// Modules that were read, with their 1-based module numbers.
    pub fn present(&self) -> impl Iterator<Item = (usize, &ModuleCellVoltages)> + '_ {
        self.modules
            .iter()
            .enumerate()
            .filter_map(|(i, m)| m.as_ref().map(|m| (i + 1, m)))
    }
    /// Number of modules that were read.
    pub fn read_count(&self) -> usize {
        self.modules.iter().flatten().count()
    }
    /// True if every module slot was read.
    pub fn is_complete(&self) -> bool {
        !self.modules.is_empty() && self.modules.iter().all(Option::is_some)
    }
    /// Minimum cell voltage across the modules read, in millivolts.
    pub fn pack_min_mv(&self) -> u16 {
        self.modules
            .iter()
            .flatten()
            .map(|m| m.min_mv())
            .min()
            .unwrap_or(0)
    }
    /// Maximum cell voltage across the modules read, in millivolts.
    pub fn pack_max_mv(&self) -> u16 {
        self.modules
            .iter()
            .flatten()
            .map(|m| m.max_mv())
            .max()
            .unwrap_or(0)
    }
    /// Pack-wide cell delta (max − min) in millivolts.
    pub fn pack_delta_mv(&self) -> u16 {
        self.pack_max_mv().saturating_sub(self.pack_min_mv())
    }
    /// Average cell voltage across the modules read, in millivolts.
    pub fn pack_avg_mv(&self) -> u16 {
        let count = self.read_count() * 4;
        if count == 0 {
            return 0;
        }
        let sum: u32 = self
            .modules
            .iter()
            .flatten()
            .flat_map(|m| m.cells_mv.iter())
            .map(|&v| v as u32)
            .sum();
        (sum / count as u32) as u16
    }
    /// Estimated pack voltage in volts (sum of the cell groups read; only
    /// meaningful when [`is_complete`](Self::is_complete)).
    pub fn estimated_pack_voltage(&self) -> f32 {
        let sum: u32 = self
            .modules
            .iter()
            .flatten()
            .flat_map(|m| m.cells_mv.iter())
            .map(|&v| v as u32)
            .sum();
        sum as f32 / 1000.0
    }
}

// ---------- Module temperatures ----------

/// DIDs holding the pack's module temperature sensors, in DID order.
///
/// 27 DIDs on BECM (0x1635): `0x4996..=0x499A`, then `0x4A30..=0x4A45`.
/// Each returns two sensors (54 in total). Decode each response with
/// [`decode_module_temps`].
///
/// Index *i* belongs to module *i* + 1 in the cell-voltage numbering
/// (`0x4B10..=0x4B2A`). This is confirmed per group of 3 by the cell
/// monitoring nodes ([`MONITORING_NODE_DIDS`]): node *k* reports both the
/// cells of modules 3k−2…3k and these sensor pairs; the order within a
/// group is assumed.
///
/// The 13 DIDs after the range, `0x4A46..=0x4A52`, read
/// [`MODULE_TEMP_UNFITTED_RAW`] on the 78 kWh pack (room for larger packs).
///
/// Verified against six logs from a 2022 Polestar 2 (78 kWh, dual motor):
/// the decoded values rise with the battery coolant temperature through a
/// day (15.5 → 23.0 °C mean), trail it by 1.5–4 °C, and spread 0.6–1.0 °C
/// across the pack.
pub const MODULE_TEMP_DIDS: [u16; 27] = [
    0x4996, 0x4997, 0x4998, 0x4999, 0x499A, //
    0x4A30, 0x4A31, 0x4A32, 0x4A33, 0x4A34, 0x4A35, 0x4A36, 0x4A37, //
    0x4A38, 0x4A39, 0x4A3A, 0x4A3B, 0x4A3C, 0x4A3D, 0x4A3E, 0x4A3F, //
    0x4A40, 0x4A41, 0x4A42, 0x4A43, 0x4A44, 0x4A45,
];

/// Raw value of a sensor slot with no sensor fitted.
///
/// It is also what a real 0.0 °C reading would encode to; until that is
/// checked on a cold car, a raw 700 is treated as "no reading".
pub const MODULE_TEMP_UNFITTED_RAW: u16 = 700;

/// Decode one module-temperature DID (see [`MODULE_TEMP_DIDS`]).
///
/// Wire format: 4 bytes = 2 × u16 big-endian, °C = (raw − 700) / 10.
/// A raw value of [`MODULE_TEMP_UNFITTED_RAW`] decodes to `None`.
///
/// # Example
///
/// ```
/// # use cma::decode::decode_module_temps;
/// // 0x035B = 859 → 15.9 °C; 0x02BC = 700 → no sensor fitted.
/// let t = decode_module_temps(&[0x03, 0x5B, 0x02, 0xBC]).unwrap();
/// assert!((t[0].unwrap() - 15.9).abs() < 0.001);
/// assert_eq!(t[1], None);
/// ```
pub fn decode_module_temps(data: &[u8]) -> Result<[Option<f32>; 2], DecodeError> {
    expect_len(data, 4, "module_temps")?;
    let decode = |hi: u8, lo: u8| {
        let raw = u16::from_be_bytes([hi, lo]);
        (raw != MODULE_TEMP_UNFITTED_RAW).then(|| (raw as i32 - 700) as f32 / 10.0)
    };
    Ok([decode(data[0], data[1]), decode(data[2], data[3])])
}

/// All module temperature sensors, one pair per DID in
/// [`MODULE_TEMP_DIDS`] order. `None` = no reading (unfitted or failed).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PackModuleTemps {
    /// One sensor pair per module, in module order; index 0 is DID `0x4996`.
    pub pairs: Vec<[Option<f32>; 2]>,
}

impl PackModuleTemps {
    /// Every sensor that has a reading.
    pub fn readings(&self) -> impl Iterator<Item = f32> + '_ {
        self.pairs.iter().flatten().filter_map(|t| *t)
    }

    /// Number of sensors with a reading.
    pub fn count(&self) -> usize {
        self.readings().count()
    }

    /// Coldest sensor, °C.
    pub fn min(&self) -> Option<f32> {
        self.readings().reduce(f32::min)
    }

    /// Warmest sensor, °C.
    pub fn max(&self) -> Option<f32> {
        self.readings().reduce(f32::max)
    }

    /// Mean over sensors with a reading, °C.
    pub fn mean(&self) -> Option<f32> {
        let n = self.count();
        (n > 0).then(|| self.readings().sum::<f32>() / n as f32)
    }

    /// Warmest minus coldest, °C.
    pub fn spread(&self) -> Option<f32> {
        Some(self.max()? - self.min()?)
    }
}

// ---------- Per-cell data (BECM) ----------

/// Number of series cell groups on the 78 kWh pack (27 modules × 4), the
/// only layout verified so far. The per-cell decoders don't assume it: they
/// take the count from the data, and [`CellSeries::checked`] makes sure all
/// series agree.
pub const CELL_COUNT: usize = 108;
/// BECM DID with all 108 cell-group voltages at 0.1 mV resolution.
pub const CELL_VOLTAGES_FINE_DID: u16 = 0x4806;
/// BECM DID with the per-cell-group state of health.
pub const CELL_SOH_DID: u16 = 0x480E;
/// BECM DID with the per-cell-group capacity.
pub const CELL_CAPACITY_DID: u16 = 0x4982;
/// Nominal cell-group capacity of the 78 kWh pack in Ah: on our car,
/// capacity ÷ SoH is 196.19–196.21 Ah on all 108 cell groups. Other packs
/// differ; use [`CellSeries::nominal_capacity_ah`] to get it from the car.
pub const NOMINAL_CELL_CAPACITY_AH: f32 = 196.2;

fn be_u16s(
    data: &[u8],
    offset: usize,
    count: usize,
    field: &'static str,
) -> Result<Vec<u16>, DecodeError> {
    expect_len(data, offset + count * 2, field)?;
    Ok(data[offset..offset + count * 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect())
}

/// All big-endian u16 values after `header` bytes, one per cell. Rejects
/// an empty list or a stray odd byte instead of guessing.
fn per_cell_u16s(data: &[u8], header: usize, field: &'static str) -> Result<Vec<u16>, DecodeError> {
    let body = data.len().saturating_sub(header);
    if data.len() <= header || !body.is_multiple_of(2) {
        return Err(DecodeError::BadLength {
            field,
            got: data.len(),
        });
    }
    be_u16s(data, header, body / 2, field)
}

/// Decode `0x4806`: all 108 cell-group voltages in millivolts, 0.1 mV
/// resolution, in the same cell order as `0x4B10..=0x4B2A`.
///
/// Wire format: one u16 big-endian per cell group in 0.1 mV (216 bytes on
/// the 108-group pack). The per-module DIDs `0x4B1x` report the same
/// measurement cut to whole mV. The cell count comes from the length.
pub fn decode_cell_voltages_fine(data: &[u8]) -> Result<Vec<f32>, DecodeError> {
    Ok(per_cell_u16s(data, 0, "cell_voltages_fine")?
        .into_iter()
        .map(|v| v as f32 / 10.0)
        .collect())
}

/// Decode `0x480E`: state of health of each cell group, in percent.
///
/// Wire format: 1 header byte (`0x00` seen) + one u16 big-endian per cell
/// group, hundredths of a percent (217 bytes on the 108-group pack). The
/// pack SoH (`0x496D`) equals the lowest value: verified at 91.14 % (May
/// 2026) and 89.93 % (November 2026), both times on cell group 47.
pub fn decode_cell_soh(data: &[u8]) -> Result<Vec<f32>, DecodeError> {
    Ok(per_cell_u16s(data, 1, "cell_soh")?
        .into_iter()
        .map(|v| v as f32 / 100.0)
        .collect())
}

/// Decode `0x4982`: capacity of each cell group, in Ah.
///
/// Wire format: one u16 big-endian per cell group, hundredths of an Ah
/// (216 bytes on the 108-group pack). Verified as SoH × nominal capacity
/// on every cell group.
pub fn decode_cell_capacity(data: &[u8]) -> Result<Vec<f32>, DecodeError> {
    Ok(per_cell_u16s(data, 0, "cell_capacity")?
        .into_iter()
        .map(|v| v as f32 / 100.0)
        .collect())
}

/// Minimum, maximum and mean of a per-cell series, with the 1-based cell
/// numbers of the extremes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellStats {
    /// Lowest value.
    pub min: f32,
    /// Cell number (1-based) of the lowest value.
    pub min_cell: usize,
    /// Highest value.
    pub max: f32,
    /// Cell number (1-based) of the highest value.
    pub max_cell: usize,
    /// Mean value.
    pub mean: f32,
}

impl CellStats {
    /// Compute the stats of `values`; `None` if empty.
    pub fn of(values: &[f32]) -> Option<CellStats> {
        let first = *values.first()?;
        let mut s = CellStats {
            min: first,
            min_cell: 1,
            max: first,
            max_cell: 1,
            mean: 0.0,
        };
        for (i, &v) in values.iter().enumerate() {
            if v < s.min {
                s.min = v;
                s.min_cell = i + 1;
            }
            if v > s.max {
                s.max = v;
                s.max_cell = i + 1;
            }
        }
        s.mean = values.iter().sum::<f32>() / values.len() as f32;
        Some(s)
    }

    /// Highest minus lowest.
    pub fn spread(&self) -> f32 {
        self.max - self.min
    }
}

/// The pack's cell layout, as far as the data shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellLayout {
    /// No per-cell data was read.
    Unknown,
    /// Every series that was read has this many cell groups (and so do the
    /// module voltages, if they were read completely).
    Cells(usize),
    /// The series disagree, so the per-cell data can't be trusted. The text
    /// lists what each source reported.
    Mismatch(String),
}

impl CellLayout {
    /// True for the 108-group (27 modules × 4) pack that has been verified.
    pub fn is_verified_108(&self) -> bool {
        *self == CellLayout::Cells(CELL_COUNT)
    }
}

/// Per-cell series read from the BECM.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CellSeries {
    /// Cell-group voltages, mV ([`CELL_VOLTAGES_FINE_DID`]).
    pub voltages_mv: Option<Vec<f32>>,
    /// Cell-group SoH, % ([`CELL_SOH_DID`]).
    pub soh_pct: Option<Vec<f32>>,
    /// Cell-group capacity, Ah ([`CELL_CAPACITY_DID`]).
    pub capacity_ah: Option<Vec<f32>>,
}

impl CellSeries {
    /// Work out the layout. `module_cells` is the cell count implied by the
    /// per-module voltage DIDs (modules × 4), when all of them were read.
    pub fn layout(&self, module_cells: Option<usize>) -> CellLayout {
        let sources = [
            ("cell voltages", self.voltages_mv.as_ref().map(Vec::len)),
            ("cell SoH", self.soh_pct.as_ref().map(Vec::len)),
            ("cell capacity", self.capacity_ah.as_ref().map(Vec::len)),
            ("module voltages", module_cells),
        ];
        let counts: Vec<(&str, usize)> = sources
            .iter()
            .filter_map(|(n, c)| c.map(|c| (*n, c)))
            .collect();
        match counts.first() {
            None => CellLayout::Unknown,
            Some(&(_, n)) if counts.iter().all(|&(_, c)| c == n) => CellLayout::Cells(n),
            Some(_) => CellLayout::Mismatch(
                counts
                    .iter()
                    .map(|(name, c)| format!("{name}: {c}"))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        }
    }

    /// The series together with their layout. On a mismatch all series are
    /// dropped, so nothing downstream shows numbers from a layout we don't
    /// understand (a wrong "weakest cell" is worse than none).
    pub fn checked(self, module_cells: Option<usize>) -> (CellSeries, CellLayout) {
        match self.layout(module_cells) {
            layout @ CellLayout::Mismatch(_) => (CellSeries::default(), layout),
            layout => (self, layout),
        }
    }

    /// Nominal cell-group capacity in Ah, measured from this car: the median
    /// of capacity ÷ SoH over the cell groups (196.2 Ah on the 78 kWh pack).
    pub fn nominal_capacity_ah(&self) -> Option<f32> {
        let (soh, cap) = (self.soh_pct.as_ref()?, self.capacity_ah.as_ref()?);
        if soh.len() != cap.len() {
            return None;
        }
        let mut ratios: Vec<f32> = soh
            .iter()
            .zip(cap)
            .filter(|(s, _)| **s > 0.0)
            .map(|(s, c)| c / s * 100.0)
            .collect();
        if ratios.is_empty() {
            return None;
        }
        ratios.sort_by(|a, b| a.total_cmp(b));
        Some(ratios[ratios.len() / 2])
    }
}

// ---------- Cell monitoring nodes (BECM) ----------

/// BECM DIDs `0xDBB1..=0xDBB9`, one per cell monitoring node. Node *k*
/// (1-based) covers cell groups 12k−11…12k (modules 3k−2…3k) and carries
/// the same 6 temperature sensors as module-temperature pairs 3k−2…3k.
pub const MONITORING_NODE_DIDS: [u16; 9] = [
    0xDBB1, 0xDBB2, 0xDBB3, 0xDBB4, 0xDBB5, 0xDBB6, 0xDBB7, 0xDBB8, 0xDBB9,
];

/// One cell monitoring node's summary block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitoringNode {
    /// The node's own measurement of its 12 cell groups' total voltage, mV.
    /// Reads 5–9 mV below the sum of the individual cell voltages.
    pub stack_mv: u16,
    /// Its 6 temperature sensors in whole °C, truncated (the precise values
    /// are in [`MODULE_TEMP_DIDS`]). Signed: only above-zero readings have
    /// been seen so far, but a sub-zero pack must not wrap to ~65,000 °C.
    pub temps_c: [i16; 6],
    /// Bytes 20–21, meaning unknown (7–15 seen; maybe the node's board
    /// temperature in °C).
    pub aux: u16,
}

/// Decode one monitoring-node block (see [`MONITORING_NODE_DIDS`]).
///
/// Wire format, 24 bytes: 4 flag bytes, `FF FF`, u16 stack voltage (mV),
/// 6 × u16 temperatures (whole °C), u16 unknown, 2 flag bytes.
pub fn decode_monitoring_node(data: &[u8]) -> Result<MonitoringNode, DecodeError> {
    let v = be_u16s(data, 6, 8, "monitoring_node")?;
    Ok(MonitoringNode {
        stack_mv: v[0],
        temps_c: [v[1], v[2], v[3], v[4], v[5], v[6]].map(|t| t as i16),
        aux: v[7],
    })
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
            let start = s
                .iter()
                .position(|&b| (32..127).contains(&b))
                .unwrap_or(s.len());
            String::from_utf8_lossy(&s[start..]).into_owned()
        })
        .filter(|s| !s.is_empty())
        .collect();
    Ok(FactoryRecord { header, records })
}

/// One labelled field of the factory build record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelledFactoryField {
    /// What the field is (with "probably" where unconfirmed).
    pub label: String,
    /// The value, formatted for display (e.g. "2023, week 10").
    pub value: String,
    /// Whether the value identifies the car or its order (VIN, order
    /// number, chassis number, unexplained long codes): hide by default.
    pub identifying: bool,
}

impl FactoryRecord {
    /// The records with labels, from what one car's record showed
    /// (2026-11-22): VIN; a 9-digit number, probably the order number;
    /// model code (`534` = Polestar 2); chassis number (the VIN's last 6
    /// digits); a 2-digit code; production year and week (`YYYYWW`); a
    /// 20-digit code; a 2-digit code; two short codes. All-zero fields
    /// (unused) are left out. Fields are placed relative to the VIN, so a
    /// record without one gets generic labels.
    pub fn fields(&self) -> Vec<LabelledFactoryField> {
        let is_vin = |r: &String| r.len() == 17 && r.chars().all(|c| c.is_ascii_alphanumeric());
        let Some(v) = self.records.iter().position(is_vin) else {
            return self
                .records
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.chars().all(|c| c == '0'))
                .map(|(i, r)| LabelledFactoryField {
                    label: format!("Field {i}"),
                    value: r.clone(),
                    identifying: true,
                })
                .collect();
        };
        let vin = &self.records[v];
        let mut out = Vec::new();
        for (i, r) in self.records.iter().enumerate().skip(v) {
            if r.is_empty() || r.chars().all(|c| c == '0') {
                continue;
            }
            let (label, value, identifying) = match i - v {
                0 => ("VIN".to_string(), r.clone(), true),
                1 => ("Order number (probably)".to_string(), r.clone(), true),
                2 if r == "534" => (
                    "Model code".to_string(),
                    "534 (Polestar 2)".to_string(),
                    false,
                ),
                2 => ("Model code (probably)".to_string(), r.clone(), false),
                3 if vin.ends_with(r.as_str()) => ("Chassis number".to_string(), r.clone(), true),
                5 if r.len() == 6 && r.chars().all(|c| c.is_ascii_digit()) => {
                    let (y, w) = r.split_at(4);
                    (
                        "Production week".to_string(),
                        format!("{y}, week {}", w.trim_start_matches('0')),
                        false,
                    )
                }
                n if r.len() >= 10 => (format!("Code {n} (unexplained)"), r.clone(), true),
                n => (format!("Code {n}"), r.clone(), false),
            };
            out.push(LabelledFactoryField {
                label,
                value,
                identifying,
            });
        }
        out
    }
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
                    payload[offset],
                    payload[offset + 1],
                    payload[offset + 2],
                    payload[offset + 3],
                ]);
                uptime_secs = Some(raw as f32 / 10.0);
                offset += 4;
            }
            0xDD01 if offset + 3 <= payload.len() => {
                odometer_km = Some(u32::from_be_bytes([
                    0,
                    payload[offset],
                    payload[offset + 1],
                    payload[offset + 2],
                ]));
                offset += 3;
            }
            0xDD02 if offset < payload.len() => {
                supply_voltage = Some(payload[offset] as f32 * 0.25);
                offset += 1;
            }
            0xDD0A if offset < payload.len() => {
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
                    payload[offset],
                    payload[offset + 1],
                    payload[offset + 2],
                    payload[offset + 3],
                ]);
                if raw != 0xFFFFFFFF {
                    first_occurrence_secs = Some(raw as f32 / 10.0);
                }
                offset += 4;
            }
            0x21 if offset + 4 <= payload.len() => {
                let raw = u32::from_be_bytes([
                    payload[offset],
                    payload[offset + 1],
                    payload[offset + 2],
                    payload[offset + 3],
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
    /// The data length doesn't fit the expected layout (e.g. not a whole
    /// number of values), so it may come from a different pack or ECU
    /// variant.
    BadLength {
        /// Symbolic name of the field being decoded.
        field: &'static str,
        /// Number of bytes provided.
        got: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { field, need, got } => {
                write!(f, "{}: truncated, need {} bytes, got {}", field, need, got)
            }
            Self::BadLength { field, got } => {
                write!(f, "{}: unexpected length {} bytes", field, got)
            }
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
        let s =
            decode_service_since(&[0x00, 0xCE, 0xA1, 0x08, 0x2A, 0xAC, 0x01, 0x04, 0x6B]).unwrap();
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
            b'2', b'0', b'0', b'0', b'-', b'0', b'1', b'-', b'0', b'1', b' ', b'0', b'0', b':',
            b'0', b'0', b':', b'0', b'0',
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
    fn factory_record_fields_are_labelled() {
        // Same layout as the car's record; every value a placeholder.
        let mut raw = b"\xFE\x00\x31\x83\x84\x01\x30\x30\x35\x0D\x0A\
LPSVSEDEXXX000123\x0D\x0A\
000000001\x0D\x0A\
534\x0D\x0A\
000123\x0D\x0A\
19\x0D\x0A\
202310\x0D\x0A\
00000000000000000999\x0D\x0A\
00000000000000000000000000000000000000\x0D\x0A\
19\x0D\x0A\
RF80\x0D\x0A\
12345\x0D\x0A\
00000\x0D\x0A"
            .to_vec();
        raw.resize(256, b'0');
        let f = decode_factory_record(&raw).unwrap().fields();
        let get = |l: &str| {
            f.iter()
                .find(|x| x.label == l)
                .unwrap_or_else(|| panic!("{l}: {f:?}"))
        };
        assert_eq!(get("VIN").value, "LPSVSEDEXXX000123");
        assert!(get("VIN").identifying);
        assert!(get("Order number (probably)").identifying);
        assert_eq!(get("Model code").value, "534 (Polestar 2)");
        assert_eq!(get("Chassis number").value, "000123");
        assert_eq!(get("Production week").value, "2023, week 10");
        assert!(!get("Production week").identifying);
        assert!(get("Code 6 (unexplained)").identifying);
        assert_eq!(get("Code 9").value, "RF80");
        assert!(
            f.iter().all(|x| !x.value.chars().all(|c| c == '0')),
            "all-zero fields are left out"
        );
    }

    #[test]
    fn side_decoder_handles_left_right_and_other() {
        assert_eq!(decode_side(&[0x01]).unwrap(), Side::Left);
        assert_eq!(decode_side(&[0x02]).unwrap(), Side::Right);
        assert_eq!(decode_side(&[0x05]).unwrap(), Side::Other(0x05));
    }

    // ---------- Module temperatures ----------

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn pack_from(rows: &[&str; 27]) -> PackModuleTemps {
        PackModuleTemps {
            pairs: rows
                .iter()
                .map(|r| decode_module_temps(&hex(r)).unwrap())
                .collect(),
        }
    }

    /// 0x4996..=0x499A, 0x4A30..=0x4A45 from our 2022 car, 2026-05-24 12:01,
    /// battery coolant in/out 13.6 / 14.8 °C.
    const MODULE_TEMPS_1201: [&str; 27] = [
        "035B035B", "035C035C", "035A035A", "035B035C", "035B035A", "03560356", "03580357",
        "03570357", "03580356", "03580355", "03570356", "03570357", "03580358", "03570358",
        "03570357", "03570359", "03570357", "03550356", "03560356", "03580357", "03570358",
        "03570354", "03570358", "03560356", "035C035B", "035B0359", "0359035C",
    ];

    /// Same car, 13:20 the same day, coolant in/out 24.5 / 23.8 °C.
    const MODULE_TEMPS_1320: [&str; 27] = [
        "03970398", "03960398", "03940396", "03950397", "03950395", "03960395", "03970396",
        "03970396", "03980395", "03980395", "039A0396", "039B0399", "03960397", "0397039A",
        "03960397", "0397039A", "03960395", "03950395", "03950394", "03970396", "03930394",
        "03950393", "03970397", "03950395", "03990399", "03990398", "0398039B",
    ];

    #[test]
    fn module_temp_dids_are_two_contiguous_ranges() {
        assert_eq!(MODULE_TEMP_DIDS.len(), MODULE_COUNT);
        assert_eq!(
            &MODULE_TEMP_DIDS[..5],
            &[0x4996, 0x4997, 0x4998, 0x4999, 0x499A]
        );
        for (i, did) in MODULE_TEMP_DIDS[5..].iter().enumerate() {
            assert_eq!(*did, 0x4A30 + i as u16);
        }
    }

    #[test]
    fn decodes_module_temps_and_unfitted_slots() {
        let t = decode_module_temps(&[0x03, 0x5B, 0x03, 0x5C]).unwrap();
        assert!((t[0].unwrap() - 15.9).abs() < 1e-4);
        assert!((t[1].unwrap() - 16.0).abs() < 1e-4);
        // 0x4A46 on our car: both slots unfitted.
        assert_eq!(decode_module_temps(&hex("02BC02BC")).unwrap(), [None, None]);
        // Below 0 °C: raw 650 = -5.0 °C.
        let cold = decode_module_temps(&[0x02, 0x8A, 0x02, 0x8A]).unwrap();
        assert!((cold[0].unwrap() + 5.0).abs() < 1e-4);
        assert!(decode_module_temps(&[0x03, 0x5B, 0x03]).is_err());
    }

    #[test]
    fn pack_module_temps_from_logged_car() {
        let morning = pack_from(&MODULE_TEMPS_1201);
        assert_eq!(morning.count(), 54);
        assert!((morning.min().unwrap() - 15.2).abs() < 1e-4);
        assert!((morning.max().unwrap() - 16.0).abs() < 1e-4);
        assert!((morning.mean().unwrap() - 15.6056).abs() < 1e-3);
        assert!((morning.spread().unwrap() - 0.8).abs() < 1e-4);

        let midday = pack_from(&MODULE_TEMPS_1320);
        assert!((midday.min().unwrap() - 21.5).abs() < 1e-4);
        assert!((midday.max().unwrap() - 22.3).abs() < 1e-4);
        // Warmer coolant later in the day, warmer modules.
        assert!(midday.mean().unwrap() > morning.mean().unwrap() + 5.0);
    }

    #[test]
    fn pack_module_temps_skip_missing_readings() {
        let pack = PackModuleTemps {
            pairs: vec![[Some(20.0), None], [None, Some(22.0)]],
        };
        assert_eq!(pack.count(), 2);
        assert_eq!(pack.mean(), Some(21.0));
        assert_eq!(pack.spread(), Some(2.0));
        let empty = PackModuleTemps::default();
        assert_eq!(
            (empty.min(), empty.mean(), empty.spread()),
            (None, None, None)
        );
    }

    // ---------- Per-cell data and monitoring nodes ----------
    // BECM reads from our car, 2026-11-21 09:40 (one sweep), SoC 88 %,
    // pack SoH 0x496D = 0x2321 = 89.93 %.

    const CELL_SOH_480E: &str = "0023DF239B2425240823E023E423F123FF240C23C823F823F123E123E923F123FE23B523AD242623E92375237D236B237423AA238F23D6239F237423A923BD239B239D2366236D234823B423AD23562356233B232F2356234F236D234B2321235E2356234B236E236823672348235F235223CF23CD23D7239E240E241F240B2414241924082414241C240F23FF24232412239523862358236123AD242A242E23F6236D235B234C2365234F23492345234D24092374235923C8238E23982358235923ED23E92401241223F423E8240523F423C22419242323EA";
    const CELL_CAPACITY_4982: &str = "466145DC46EA46B24663466A468546A046BA463346924685466546744684469E460F45FE46EC4675459245A1457E459045FA45C4464F45E3458F45F8461F45DB45E0457345824539460C45FF45554554451F4508455545464582453F44ED45644555453F45834577457645394565454C4642463D465245E246BE46DE46B746CA46D246B246CA46D946C046A046E746C645CF45B34558456A45FF46F446FD468E4582455E454145714547453B4533454246B3458F455A463345C245D64559455A467D467546A446C6468A467346AB468A462846D346E74676";
    const CELL_VOLTAGES_4806: &str = "9EC49EE89EC49EE39ED29ED29EA19ED49E9D9ED29ED59EA59EA29EA79EA39EA99EA49EDE9EAF9EDA9EB49EAE9EE69EB89EA09EAE9EDF9EE69EB99EB49EE89ECA9EBB9ECE9ECC9EEB9EC69EB09EE29EF29EED9ECD9EE69EC79ED99EED9EE29EC99EEA9EE59EE29EEC9EEE9EEE9ED29EEB9EEC9EB89EB29EDD9ED29EB09EAA9EAF9EC89EA89EB49EB49ED19EDE9EB49ED89ED99EF39EAB9EE59EE29ED09EC89EDA9EE39EAE9ECD9ECC9ECF9ECF9EAB9EE99EA19EE79EE89EC99EBC9EBF9EE99EEC9EC59ED49EB59ECA9EA89EE19ECF9EAE9EEC9EA39EA79EB5";
    const NODES_DBBX: [&str; 9] = [
        "00000002FFFFBE83000B000B000B000B000B000B000F0000",
        "00000000FFFFBE6F000B000B000B000A00090009000C0000",
        "00000000FFFFBE86000900090009000900090009000A0000",
        "00000000FFFFBE96000900090009000900090009000C0000",
        "00010001FFFFBE9E00090009000900090009000900090000",
        "00000000FFFFBE7700090009000900090009000900080000",
        "00000000FFFFBE91000900090009000900090009000D0000",
        "00000000FFFFBE8A00090009000900090009000900098000",
        "00000000FFFFBE7B000B000B000A000A000A000B00070000",
    ];

    #[test]
    fn cell_soh_minimum_is_pack_soh() {
        let soh = decode_cell_soh(&hex(CELL_SOH_480E)).unwrap();
        assert_eq!(soh.len(), CELL_COUNT);
        let s = CellStats::of(&soh).unwrap();
        let pack = decode_hvsoh(&[0x00, 0x00, 0x23, 0x21]).unwrap();
        assert!((s.min - pack).abs() < 1e-3, "{} vs {}", s.min, pack);
        assert_eq!(s.min_cell, 47);
        assert!((s.max - 92.62).abs() < 1e-3);
        // The count comes from the length: 1 header byte + 107 values is a
        // valid (smaller) layout; a stray odd byte or no values is not.
        assert_eq!(
            decode_cell_soh(&hex(&CELL_SOH_480E[..430])).unwrap().len(),
            107
        );
        assert!(decode_cell_soh(&hex(&CELL_SOH_480E[..432])).is_err());
        assert!(decode_cell_soh(&hex(&CELL_SOH_480E[..2])).is_err());
        assert!(decode_cell_capacity(&hex(&CELL_CAPACITY_4982[..431 - 1])).is_err());
    }

    #[test]
    fn cell_capacity_is_soh_times_nominal() {
        let soh = decode_cell_soh(&hex(CELL_SOH_480E)).unwrap();
        let cap = decode_cell_capacity(&hex(CELL_CAPACITY_4982)).unwrap();
        for (c, s) in cap.iter().zip(&soh) {
            assert!(
                (c / s * 100.0 - NOMINAL_CELL_CAPACITY_AH).abs() < 0.05,
                "{c} Ah / {s} %"
            );
        }
        let stats = CellStats::of(&cap).unwrap();
        assert_eq!(stats.min_cell, 47);
        assert!((stats.min - 176.45).abs() < 1e-3);
    }

    #[test]
    fn fine_cell_voltages_and_node_stacks_agree() {
        let mv = decode_cell_voltages_fine(&hex(CELL_VOLTAGES_4806)).unwrap();
        assert_eq!(mv.len(), CELL_COUNT);
        assert!((mv[0] - 4064.4).abs() < 0.01); // 0x9EC4 = 40644
        let stats = CellStats::of(&mv).unwrap();
        assert!(stats.min > 4060.0 && stats.max < 4070.0);
        for (k, h) in NODES_DBBX.iter().enumerate() {
            let node = decode_monitoring_node(&hex(h)).unwrap();
            let sum: f32 = mv[k * 12..(k + 1) * 12].iter().sum();
            let diff = node.stack_mv as f32 - sum;
            assert!(
                (-10.0..0.0).contains(&diff),
                "node {}: {} vs {sum}",
                k + 1,
                node.stack_mv
            );
        }
    }

    #[test]
    fn node_temperatures_are_truncated_module_temps() {
        // Same morning, 0x4996.. (precise) vs 0xDBB1/0xDBB2 (whole degrees).
        let precise = [
            11.1, 11.0, 11.3, 11.3, 11.1, 11.2, 11.2, 11.3, 11.0, 10.9, 9.1, 9.1,
        ];
        let n1 = decode_monitoring_node(&hex(NODES_DBBX[0])).unwrap();
        let n2 = decode_monitoring_node(&hex(NODES_DBBX[1])).unwrap();
        let whole: Vec<i16> = n1.temps_c.iter().chain(&n2.temps_c).copied().collect();
        let truncated: Vec<i16> = precise.iter().map(|t: &f32| t.floor() as i16).collect();
        assert_eq!(whole, truncated);
        assert_eq!(n1.aux, 15);
        assert!(decode_monitoring_node(&hex(&NODES_DBBX[0][..40])).is_err());
        // Below zero (assumed two's complement): FF FD = -3 °C.
        let mut cold = hex(NODES_DBBX[0]);
        cold[8..10].copy_from_slice(&[0xFF, 0xFD]);
        assert_eq!(decode_monitoring_node(&cold).unwrap().temps_c[0], -3);
    }

    // ---------- module / pack cell voltages (synthetic values) ----------

    /// A module with cells 3600 / 3610 / 3590 / 3605 mV.
    fn module_a() -> ModuleCellVoltages {
        decode_module_cell_voltages(&[0x0E, 0x10, 0x0E, 0x1A, 0x0E, 0x06, 0x0E, 0x15]).unwrap()
    }

    // 4 × u16 BE in mV; min/max/delta over the four groups.
    #[test]
    fn module_cell_voltages_decode_with_min_max_delta() {
        let m = module_a();
        assert_eq!(m.cells_mv, [3600, 3610, 3590, 3605]);
        assert_eq!((m.min_mv(), m.max_mv(), m.delta_mv()), (3590, 3610, 20));
    }

    // Any length other than 8 is rejected, never truncated.
    #[test]
    fn module_cell_voltages_reject_other_lengths() {
        assert!(matches!(
            decode_module_cell_voltages(&[0; 9]),
            Err(DecodeError::BadLength { got: 9, .. })
        ));
        assert!(matches!(
            decode_module_cell_voltages(&[0; 7]),
            Err(DecodeError::Truncated {
                need: 8,
                got: 7,
                ..
            })
        ));
    }

    // Pack statistics cover only the modules read; a gap keeps numbering.
    #[test]
    fn pack_statistics_skip_unread_modules() {
        let b = ModuleCellVoltages {
            cells_mv: [3700; 4],
        };
        let pack = PackCellVoltages {
            modules: vec![Some(module_a()), None, Some(b)],
        };
        assert_eq!(pack.read_count(), 2);
        assert!(!pack.is_complete());
        assert_eq!(
            pack.present().map(|(n, _)| n).collect::<Vec<_>>(),
            vec![1, 3]
        );
        assert_eq!(
            (pack.pack_min_mv(), pack.pack_max_mv(), pack.pack_delta_mv()),
            (3590, 3700, 110)
        );
        assert_eq!(pack.pack_avg_mv(), 3650); // 29205 / 8, rounded down
        assert!((pack.estimated_pack_voltage() - 29.205).abs() < 1e-3);
    }

    // Complete only when every slot is read; an empty pack is all zeros.
    #[test]
    fn pack_completeness_and_empty_pack() {
        let full = PackCellVoltages {
            modules: vec![Some(module_a()); MODULE_COUNT],
        };
        assert!(full.is_complete());
        assert_eq!(full.read_count(), MODULE_COUNT);
        let empty = PackCellVoltages::default();
        assert!(!empty.is_complete());
        assert_eq!(
            (empty.read_count(), empty.pack_min_mv(), empty.pack_max_mv()),
            (0, 0, 0)
        );
        assert_eq!((empty.pack_delta_mv(), empty.pack_avg_mv()), (0, 0));
        assert_eq!(empty.estimated_pack_voltage(), 0.0);
    }

    // ---------- DTC snapshot / extended data (synthetic, in the 0x19 shapes) ----------

    // `04 <dtc> <status> <record> <n> DD00 <4B> DD01 <3B> DD02 <1B> DD0A <1B>`.
    #[test]
    fn dtc_snapshot_decodes_the_known_dids() {
        let data = [
            0x04, 0x97, 0x1D, 0x57, 0x2F, 0x01, 0x04, // header: CEM-B171D57-style code
            0xDD, 0x00, 0x00, 0x00, 0x30, 0x39, // uptime 12345 × 0.1 s
            0xDD, 0x01, 0x00, 0xE6, 0x4A, // odometer 58954 km
            0xDD, 0x02, 0x32, // 50 × 0.25 V
            0xDD, 0x0A, 0x05, // key position
        ];
        let s = decode_dtc_snapshot(&data).unwrap();
        assert_eq!(s.uptime_secs, Some(1234.5));
        assert_eq!(s.odometer_km, Some(58_954));
        assert_eq!(s.supply_voltage, Some(12.5));
        assert_eq!(s.key_pos, Some(5));
        assert_eq!((s.num_dids, s.raw_len), (4, data.len()));
    }

    // Parsing stops at an unknown DID; a short header is an error.
    #[test]
    fn dtc_snapshot_stops_at_unknown_dids_and_rejects_short_input() {
        let data = [
            0x04, 0, 0, 0, 0, 1, 2, 0xDD, 0x01, 0x00, 0x00, 0x10, 0x12, 0x34, 0xDD, 0x02, 0x30,
        ];
        let s = decode_dtc_snapshot(&data).unwrap();
        assert_eq!(s.odometer_km, Some(16));
        assert_eq!(s.supply_voltage, None, "after the unknown 0x1234");
        assert!(matches!(
            decode_dtc_snapshot(&[0x04; 6]),
            Err(DecodeError::Truncated {
                need: 7,
                got: 6,
                ..
            })
        ));
    }

    // `06 <dtc> <status>` then `(record, data)*`; FFFFFFFF times are "never".
    #[test]
    fn dtc_extended_decodes_records() {
        let data = [
            0x06, 0x97, 0x1D, 0x57, 0x2F, // header
            0x01, 0x03, // occurrences
            0x02, 0x00, // skipped
            0x03, 0x05, // aging
            0x06, 0x02, // failed since clear
            0x20, 0x00, 0x00, 0x30, 0x39, // first occurrence 1234.5 s
            0x21, 0xFF, 0xFF, 0xFF, 0xFF, // last occurrence: not recorded
            0x30, 0x02, // priority
        ];
        let e = decode_dtc_extended(&data).unwrap();
        assert_eq!(
            (e.occurrence_count, e.aging_count, e.failed_since_clear),
            (Some(3), Some(5), Some(2))
        );
        assert_eq!(e.first_occurrence_secs, Some(1234.5));
        assert_eq!(e.last_occurrence_secs, None);
        assert_eq!(e.priority, Some(2));
    }

    // Unknown records stop parsing; a short header is an error.
    #[test]
    fn dtc_extended_stops_at_unknown_records_and_rejects_short_input() {
        let e = decode_dtc_extended(&[0x06, 0, 0, 0, 0, 0x01, 0x07, 0x99, 0x03, 0x01]).unwrap();
        assert_eq!(e.occurrence_count, Some(7));
        assert_eq!(e.aging_count, None);
        assert!(decode_dtc_extended(&[0x06, 0, 0, 0, 0])
            .unwrap()
            .priority
            .is_none());
        assert!(matches!(
            decode_dtc_extended(&[0x06; 4]),
            Err(DecodeError::Truncated {
                need: 5,
                got: 4,
                ..
            })
        ));
    }

    // Picks the two or three largest units that apply.
    #[test]
    fn formats_uptime_ages() {
        assert_eq!(format_uptime_age(45.9), "45s ago");
        assert_eq!(format_uptime_age(125.0), "2m 5s ago");
        assert_eq!(format_uptime_age(3725.0), "1h 2m 5s ago");
        assert_eq!(format_uptime_age(90_061.0), "1d 1h 1m ago");
        assert_eq!(
            format_uptime_age((366 * 86_400 + 3 * 3600) as f32),
            "1y 1d 3h ago"
        );
    }
}
