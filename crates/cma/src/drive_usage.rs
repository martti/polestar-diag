//! Recorded usage of the two drive units (IEM rear, IHFA front).
//!
//! Each drive unit keeps lifetime histograms of its operating time. Found
//! on a 2022 Polestar 2 (2026-11-21) by sweeping before and after a gentle
//! 27 km city drive and a drive with five 322 kW pulls:
//!
//! | DID | Content |
//! |---|---|
//! | `0x49BA` | powered time, u32 seconds (+60/min whenever the car is on) |
//! | `0x49B4` | 10 bands, u32 seconds each: most likely an estimated inverter (semiconductor) temperature (see below) |
//! | `0x49B6` | 14 torque bands of 50 Nm, u32 seconds each; band 7 is 0–50 Nm |
//! | `0x4A61` | 10 bands, near-copy of `0x49B4` (not read) |
//! | `0x4A84` | 14 × 16 grid of u32 seconds: torque rows of 40 Nm (row 7 is 0–40 Nm) by motor-speed columns of 1000 rpm (column 0 = reverse) |
//! | `0x4A85` | the same grid as float32: most likely the peak temperature (°C) seen in each cell; −1000 = never |
//!
//! Every histogram on a unit sums to the same total: the unit's operating
//! time (rear 1,038 h, front 882 h on our car, against 1,533 h / 3,524 h
//! powered).
//!
//! The band edges come from simulating the band counts from logged drives
//! (rpm and torque several times a second) and comparing them with how far
//! the counters moved between sweeps before and after. Two drives on
//! 2026-11-21/22, the second with steady holds at 82, 88, 89 and 102 km/h, a
//! reverse out of the garage and full-power pulls:
//!
//! - `0x49B6`: 50 Nm bands on both units, band 7 = 0–50 Nm. The boundary
//!   sits at about −0.5 Nm, so idle readings of −0.2 to −0.3 Nm count as
//!   0–50 Nm. Rear, bands 5–13, simulated 15/66/539/13/12/5/2/2/0 s vs
//!   counted 14/66/540/17/8/5/2/2/0 s.
//! - `0x4A84` rows: 40 Nm, row 7 = 0–40 Nm (same boundary).
//! - `0x4A84` columns: 1000 rpm, column `c` = `(c − 1)·1000 … c·1000` rpm,
//!   the 6000 rpm edge best fitted at exactly 6000 (the 88–89 km/h holds at
//!   5,935–6,000 rpm split between columns 6 and 7). Column 1 includes
//!   standing still in drive; column 0 got the reversing: reverse.
//!   Standing still in park isn't counted.
//!
//! `0x49B4` follows neither torque nor winding temperature but both coolant
//! temperature and load: with coolant at 5–8 °C, cruising went into band 1,
//! the 28 s above ~68 kW into band 2 and the 6 s above ~246 kW into band 3;
//! with coolant at ~18 °C, gentle driving went into band 2 and full-power
//! pulls up to band 5. That fits an estimated inverter semiconductor
//! temperature (coolant plus a rise under load). It isn't readable live, so
//! its band edges are unknown and its bands are numbered.

use crate::bus::Bus;
use crate::fastread::BatchReader;

/// Rear drive unit (ERAD inverter).
pub const IEM: u16 = 0x1637;
/// Front drive unit.
pub const IHFA: u16 = 0x1692;
/// Powered time, u32 seconds.
pub const POWERED_DID: u16 = 0x49BA;
/// Temperature bands (most likely inverter), 10 × u32 seconds; edges unknown.
pub const THERMAL_BANDS_DID: u16 = 0x49B4;
/// Torque bands, 14 × u32 seconds, [`TORQUE_BAND_NM`] wide.
pub const TORQUE_BANDS_DID: u16 = 0x49B6;
/// Time grid: torque rows × motor-speed columns, u32 seconds.
pub const TIME_GRID_DID: u16 = 0x4A84;
/// Peak-temperature grid, same cells as [`TIME_GRID_DID`], float32.
pub const PEAK_TEMP_GRID_DID: u16 = 0x4A85;
/// Torque rows in the grids (row 0 = most negative).
pub const GRID_ROWS: usize = 14;
/// Motor-speed columns in the grids.
pub const GRID_COLS: usize = 16;
/// Torque per grid row.
pub const GRID_ROW_NM: i32 = 40;
/// Motor speed per grid column.
pub const GRID_COL_RPM: i32 = 1000;

/// Torque range of grid row `r`, Nm, as `(from, to)`; row 7 starts at 0.
pub fn grid_row_range(r: usize) -> (i32, i32) {
    let from = (r as i32 - 7) * GRID_ROW_NM;
    (from, from + GRID_ROW_NM)
}

/// Motor-speed range of grid column `c`, rpm, as `(from, to)`; column 1 is
/// 0–1000 rpm (standing still in drive included). Column 0 is reverse, for
/// which this returns `(-1000, 0)`; see [`grid_col_label`].
pub fn grid_col_range(c: usize) -> (i32, i32) {
    let from = (c as i32 - 1) * GRID_COL_RPM;
    (from, from + GRID_COL_RPM)
}

/// Label for grid column `c`: `"reverse"` for column 0, else e.g.
/// `"6000–7000 rpm"`.
pub fn grid_col_label(c: usize) -> String {
    if c == 0 {
        "reverse".to_string()
    } else {
        let (from, to) = grid_col_range(c);
        format!("{from}–{to} rpm")
    }
}

/// Decode a block of big-endian float32 values; `None` if not a whole
/// number. The grid's "never visited" marker (−1000) becomes `None`.
pub fn decode_peak_grid(data: &[u8]) -> Option<Vec<Option<f32>>> {
    (!data.is_empty() && data.len().is_multiple_of(4)).then(|| {
        data.as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .map(|v| (v.is_finite() && v > -999.0).then_some(v))
            .collect()
    })
}

/// Width of one torque band in `0x49B6`.
pub const TORQUE_BAND_NM: i32 = 50;
/// The torque band that starts at 0 Nm; bands below it are regen.
pub const TORQUE_ZERO_BAND: usize = 7;

/// Torque range of band `i` in `0x49B6`, Nm, as `(from, to)`. The first and
/// last bands presumably also hold everything beyond them.
pub fn torque_band_range(i: usize) -> (i32, i32) {
    let from = (i as i32 - TORQUE_ZERO_BAND as i32) * TORQUE_BAND_NM;
    (from, from + TORQUE_BAND_NM)
}

/// Label for torque band `i` out of `n`, e.g. `"0–50 Nm"`, `"< -300 Nm"`.
pub fn torque_band_label(i: usize, n: usize) -> String {
    let (from, to) = torque_band_range(i);
    if i == 0 {
        format!("< {to} Nm")
    } else if i + 1 == n {
        format!("≥ {from} Nm")
    } else {
        format!("{from}–{to} Nm")
    }
}

/// Recorded usage of one drive unit.
#[derive(Debug, Clone, PartialEq)]
pub struct DriveUnitUsage {
    /// DoIP address.
    pub ecu: u16,
    /// "Rear" or "Front".
    pub name: &'static str,
    /// Powered time, seconds.
    pub powered_s: Option<u32>,
    /// Seconds per temperature band (`0x49B4`, coldest first; most likely the
    /// estimated inverter temperature; edges unknown).
    pub thermal_bands: Vec<u32>,
    /// Seconds per torque band (`0x49B6`, most negative first; see
    /// [`torque_band_range`]).
    pub torque_bands: Vec<u32>,
    /// Seconds per grid cell (`0x4A84`), row-major, [`GRID_ROWS`] ×
    /// [`GRID_COLS`]; empty if not read or another size.
    pub time_grid: Vec<u32>,
    /// Peak temperature per grid cell (`0x4A85`), `None` = never visited;
    /// empty if not read or another size.
    pub peak_grid: Vec<Option<f32>>,
}

impl DriveUnitUsage {
    /// Operating time in seconds: the total of the temperature bands.
    pub fn operating_s(&self) -> Option<u64> {
        (!self.thermal_bands.is_empty()).then(|| self.thermal_bands.iter().map(|&s| s as u64).sum())
    }

    /// Whether the temperature and torque histograms cover the same time (as
    /// they did on our car, to within a few seconds) and have the band counts
    /// seen so far. If not, the layout may differ on this car and the bands
    /// shouldn't be trusted.
    pub fn consistent(&self) -> bool {
        let torque: u64 = self.torque_bands.iter().map(|&s| s as u64).sum();
        if self.thermal_bands.len() != 10 || self.torque_bands.len() != 14 {
            return false;
        }
        match self.operating_s() {
            Some(thermal) if torque > 0 => thermal.abs_diff(torque) <= 60 + thermal / 1000,
            _ => false,
        }
    }

    /// Whether both grids have the expected 14 × 16 layout.
    pub fn grids_ok(&self) -> bool {
        self.time_grid.len() == GRID_ROWS * GRID_COLS
            && self.peak_grid.len() == GRID_ROWS * GRID_COLS
    }

    /// Share of operating time spent regenerating (torque below 0 Nm),
    /// percent; `None` without torque bands.
    pub fn regen_share(&self) -> Option<f32> {
        let total: u64 = self.torque_bands.iter().map(|&s| s as u64).sum();
        (total > 0 && self.torque_bands.len() > TORQUE_ZERO_BAND).then(|| {
            let regen: u64 = self.torque_bands[..TORQUE_ZERO_BAND]
                .iter()
                .map(|&s| s as u64)
                .sum();
            100.0 * regen as f32 / total as f32
        })
    }

    /// Share of operating time per band, percent.
    pub fn shares(bands: &[u32]) -> Vec<f32> {
        let total: u64 = bands.iter().map(|&s| s as u64).sum();
        bands
            .iter()
            .map(|&s| {
                if total == 0 {
                    0.0
                } else {
                    100.0 * s as f32 / total as f32
                }
            })
            .collect()
    }
}

/// Decode a block of big-endian u32 bins; `None` if not a whole number.
pub fn decode_bins(data: &[u8]) -> Option<Vec<u32>> {
    (!data.is_empty() && data.len().is_multiple_of(4)).then(|| {
        data.as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    })
}

/// Read the recorded usage of both drive units (all ECUs in parallel).
/// Units that don't answer are left out.
pub fn read_drive_usage<B: Bus>(bus: &mut B) -> Vec<DriveUnitUsage> {
    let units = [(IEM, "Rear"), (IHFA, "Front")];
    let pairs = units.iter().flat_map(|&(e, _)| {
        [
            (e, POWERED_DID),
            (e, THERMAL_BANDS_DID),
            (e, TORQUE_BANDS_DID),
            (e, TIME_GRID_DID),
            (e, PEAK_TEMP_GRID_DID),
        ]
    });
    let v = BatchReader::new(pairs).read(bus);
    units
        .iter()
        .filter_map(|&(ecu, name)| {
            let get = |did| v.get(&(ecu, did));
            let usage = DriveUnitUsage {
                ecu,
                name,
                powered_s: get(POWERED_DID)
                    .filter(|d| d.len() == 4)
                    .map(|d| u32::from_be_bytes([d[0], d[1], d[2], d[3]])),
                thermal_bands: get(THERMAL_BANDS_DID)
                    .and_then(|d| decode_bins(d))
                    .unwrap_or_default(),
                torque_bands: get(TORQUE_BANDS_DID)
                    .and_then(|d| decode_bins(d))
                    .unwrap_or_default(),
                time_grid: get(TIME_GRID_DID)
                    .and_then(|d| decode_bins(d))
                    .filter(|g| g.len() == GRID_ROWS * GRID_COLS)
                    .unwrap_or_default(),
                peak_grid: get(PEAK_TEMP_GRID_DID)
                    .and_then(|d| decode_peak_grid(d))
                    .filter(|g| g.len() == GRID_ROWS * GRID_COLS)
                    .unwrap_or_default(),
            };
            (usage.powered_s.is_some() || !usage.thermal_bands.is_empty()).then_some(usage)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Rear unit on our car, 2026-11-21 after the hard drive.
    fn rear() -> DriveUnitUsage {
        DriveUnitUsage {
            ecu: IEM,
            name: "Rear",
            powered_s: Some(0x0054_3048),
            thermal_bands: decode_bins(&hex("00000CE9000DBE240016EBE70011D799000270F700000B6000000084000000020000000000000000")).unwrap(),
            time_grid: Vec::new(),
            peak_grid: Vec::new(),
            torque_bands: decode_bins(&hex("0000000000000000000000010000003300000E5B00011B65000A66500027DDB000044BCA0001128300003931000004FF000000F600000000")).unwrap(),
        }
    }

    #[test]
    fn rear_unit_totals_and_shares() {
        let r = rear();
        assert_eq!(r.thermal_bands.len(), 10);
        assert_eq!(r.torque_bands.len(), 14);
        assert_eq!(r.operating_s(), Some(3_738_474));
        assert!(
            r.consistent(),
            "temperature and torque bands cover the same time"
        );
        assert_eq!(r.powered_s.unwrap() / 3600, 1532); // 1,532.6 h
        let thermal = DriveUnitUsage::shares(&r.thermal_bands);
        assert!((thermal[2] - 40.2).abs() < 0.1);
        assert!(
            thermal[6..].iter().all(|&s| s < 0.01),
            "almost no time in the hottest bands"
        );
        let torque = DriveUnitUsage::shares(&r.torque_bands);
        assert!((torque[7] - 69.9).abs() < 0.1, "most time at 0–50 Nm");
        let regen = r.regen_share().unwrap();
        assert!((regen - 20.3).abs() < 0.1, "regen share {regen}");
    }

    #[test]
    fn grid_axes_and_peak_values() {
        assert_eq!(grid_row_range(7), (0, 40));
        assert_eq!(grid_row_range(13), (240, 280));
        assert_eq!(grid_col_range(1), (0, 1000));
        assert_eq!(grid_col_range(7), (6000, 7000));
        assert_eq!(grid_col_label(0), "reverse");
        assert_eq!(grid_col_label(6), "5000–6000 rpm");
        // -1000.0 = 0xC47A0000 (never visited); 77.6 is a visited cell.
        let mut raw = 0xC47A_0000u32.to_be_bytes().to_vec();
        raw.extend(77.6f32.to_be_bytes());
        let g = decode_peak_grid(&raw).unwrap();
        assert_eq!(g[0], None);
        assert!((g[1].unwrap() - 77.6).abs() < 1e-4);
        assert_eq!(decode_peak_grid(&[1, 2, 3]), None);
        let mut r = rear();
        assert!(!r.grids_ok());
        r.time_grid = vec![0; 224];
        r.peak_grid = vec![None; 224];
        assert!(r.grids_ok());
    }

    #[test]
    fn torque_bands_are_50_nm_around_zero() {
        assert_eq!(torque_band_range(7), (0, 50));
        assert_eq!(torque_band_range(6), (-50, 0));
        assert_eq!(torque_band_range(12), (250, 300));
        assert_eq!(torque_band_label(7, 14), "0–50 Nm");
        assert_eq!(torque_band_label(0, 14), "< -300 Nm");
        assert_eq!(torque_band_label(13, 14), "≥ 300 Nm");
    }

    #[test]
    fn inconsistent_layouts_are_flagged() {
        let mut r = rear();
        r.torque_bands[7] /= 2;
        assert!(!r.consistent());
        let mut r = rear();
        r.torque_bands.push(0);
        assert!(!r.consistent(), "a different band count isn't trusted");
        assert_eq!(decode_bins(&[1, 2, 3]), None);
    }

    // Reads the five histogram DIDs from IEM and IHFA only, decodes them,
    // leaves out a unit that doesn't answer, stays within the in-flight cap.
    #[test]
    fn reads_drive_usage_from_both_units_only() {
        let be = |v: &[u32]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        let mut bus = crate::testbus::TestBus::new()
            .with(IEM, POWERED_DID, be(&[5_518_800]))
            .with(IEM, THERMAL_BANDS_DID, be(&[100; 10]))
            .with(IEM, TORQUE_BANDS_DID, be(&[50; 14]))
            .with(IEM, TIME_GRID_DID, be(&[1; GRID_ROWS * GRID_COLS]))
            .with(
                IEM,
                PEAK_TEMP_GRID_DID,
                [0xC4u8, 0x7A, 0x00, 0x00].repeat(GRID_ROWS * GRID_COLS),
            ); // −1000.0
        let units = read_drive_usage(&mut bus);
        assert_eq!(units.len(), 1, "front unit silent");
        let rear = &units[0];
        assert_eq!(
            (rear.ecu, rear.name, rear.powered_s),
            (IEM, "Rear", Some(5_518_800))
        );
        assert_eq!(rear.operating_s(), Some(1000));
        assert_eq!(rear.torque_bands.len(), 14);
        assert!(rear.grids_ok());
        assert!(rear.peak_grid.iter().all(Option::is_none), "-1000 = never");
        let dids = [
            POWERED_DID,
            THERMAL_BANDS_DID,
            TORQUE_BANDS_DID,
            TIME_GRID_DID,
            PEAK_TEMP_GRID_DID,
        ];
        let expected: std::collections::BTreeSet<(u16, u16)> = [IEM, IHFA]
            .iter()
            .flat_map(|&e| dids.map(|d| (e, d)))
            .collect();
        assert_eq!(bus.asked(), expected);
        assert!(bus.max_in_flight <= crate::bus::SAFE_MAX_IN_FLIGHT);
    }
}
