//! Learned consumption per speed band (VCU1).
//!
//! The bands follow the **displayed** speed: the speedometer reads about
//! 4 % above the true speed logged from the drive units (85 km/h displayed
//! = 82 true, 106 = 102; checked
//! 2026-11-22: a 102-103 km/h hold added a sample to the 105-110 km/h band,
//! 88-89 km/h to 90-95 km/h).
//!
//! VCU1 (`0x1602`) keeps a table of how much energy the car uses at each
//! speed, learned from driving, which it uses to estimate range. Found on a
//! 2022 Polestar 2 on 2026-11-21 and confirmed by re-reading it after two
//! drives: a steady 85 km/h cruise added samples to the 85–90 km/h band
//! and raised its value; city driving added to the 30–60 km/h bands.
//!
//! - `0xEE95`: 32 × u16 big-endian, consumption in 0.1 kWh/100 km.
//! - `0xEE96`: 32 × u16 big-endian, samples learned per band.
//!
//! Band *i* covers *i*×5 to *i*×5+5 km/h (0–160 km/h). Bands with no
//! samples hold a default or extrapolated value, so treat them as such.

use crate::bus::Bus;
use crate::fastread::BatchReader;

/// VCU1 DoIP address.
pub const VCU1: u16 = 0x1602;
/// Learned consumption per band, 0.1 kWh/100 km.
pub const TABLE_DID: u16 = 0xEE95;
/// Samples per band.
pub const SAMPLES_DID: u16 = 0xEE96;
/// Number of speed bands.
pub const BANDS: usize = 32;
/// Width of each band, km/h.
pub const BAND_KMH: u16 = 5;

/// One speed band.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    /// Lower edge, km/h.
    pub from_kmh: u16,
    /// Upper edge, km/h.
    pub to_kmh: u16,
    /// Learned consumption, kWh/100 km.
    pub kwh_per_100km: f32,
    /// Samples behind the value (0 = default / extrapolated).
    pub samples: u16,
}

/// The whole learned table.
#[derive(Debug, Clone, PartialEq)]
pub struct LearnedConsumption {
    /// The 32 bands, slowest first.
    pub bands: Vec<Band>,
}

impl LearnedConsumption {
    /// Build from the two DID payloads; `None` unless both hold 32 u16s.
    pub fn decode(table: &[u8], samples: &[u8]) -> Option<LearnedConsumption> {
        if table.len() != BANDS * 2 || samples.len() != BANDS * 2 {
            return None;
        }
        let u16_at = |b: &[u8], i: usize| u16::from_be_bytes([b[2 * i], b[2 * i + 1]]);
        Some(LearnedConsumption {
            bands: (0..BANDS)
                .map(|i| Band {
                    from_kmh: i as u16 * BAND_KMH,
                    to_kmh: (i as u16 + 1) * BAND_KMH,
                    kwh_per_100km: u16_at(table, i) as f32 / 10.0,
                    samples: u16_at(samples, i),
                })
                .collect(),
        })
    }

    /// Total samples learned.
    pub fn total_samples(&self) -> u32 {
        self.bands.iter().map(|b| b.samples as u32).sum()
    }

    /// Bands that have samples (the learned part of the curve).
    pub fn learned(&self) -> impl Iterator<Item = &Band> {
        self.bands.iter().filter(|b| b.samples > 0)
    }

    /// Sample-weighted average consumption, kWh/100 km.
    pub fn weighted_average(&self) -> Option<f32> {
        let n = self.total_samples();
        (n > 0).then(|| {
            self.bands
                .iter()
                .map(|b| b.kwh_per_100km * b.samples as f32)
                .sum::<f32>()
                / n as f32
        })
    }

    /// The band covering `kmh`, if within 0–160 km/h.
    pub fn band_for(&self, kmh: f32) -> Option<&Band> {
        if kmh < 0.0 {
            return None;
        }
        self.bands.get((kmh / BAND_KMH as f32) as usize)
    }
}

/// Read the learned table from VCU1 (both DIDs in one batched request).
pub fn read_learned_consumption<B: Bus>(bus: &mut B) -> Option<LearnedConsumption> {
    let v = BatchReader::new([(VCU1, TABLE_DID), (VCU1, SAMPLES_DID)])
        .with_len(VCU1, TABLE_DID, BANDS * 2)
        .with_len(VCU1, SAMPLES_DID, BANDS * 2)
        .read(bus);
    LearnedConsumption::decode(v.get(&(VCU1, TABLE_DID))?, v.get(&(VCU1, SAMPLES_DID))?)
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

    // VCU1 on our car, 2026-11-21 13:07 and again at 16:15 after two drives.
    const TABLE_1307: &str = "0091008800830084007D00760081007A007F008B00920095009E009F00A500A300A700A900B200B900CE00CC00DE00ED00EC01100120012F013F014D015E0171";
    const SAMPLES_1307: &str = "0000000100010012001600540051004E0071009700E6010F005D004E008400C7042F05F3016100CB044B008C0023001400430005000000000000000000000000";
    const TABLE_1615: &str = "0091008800830084007D007600810079007F008B00910095009E009F00A500A200A700AB00B200B900CE00CC00DE00ED00EC01100120012F013F014D015E0171";
    const SAMPLES_1615: &str = "0000000100010012001600540053004F0071009700E70110005D004E008400C8043105FD016100CB044B008C0023001400430005000000000000000000000000";

    #[test]
    fn decodes_the_cars_table() {
        let t = LearnedConsumption::decode(&hex(TABLE_1307), &hex(SAMPLES_1307)).unwrap();
        assert_eq!(t.bands.len(), 32);
        let b17 = t.band_for(87.0).unwrap();
        assert_eq!(
            (b17.from_kmh, b17.to_kmh, b17.kwh_per_100km, b17.samples),
            (85, 90, 16.9, 1523)
        );
        assert_eq!(t.total_samples(), 6068);
        assert!((t.weighted_average().unwrap() - 17.3).abs() < 0.05);
        assert_eq!(
            t.learned().last().unwrap().to_kmh,
            130,
            "no samples above 130 km/h"
        );
        assert_eq!(t.bands[31].kwh_per_100km, 36.9);
        assert_eq!(t.band_for(161.0), None);
    }

    #[test]
    fn todays_drives_landed_in_the_right_bands() {
        let a = LearnedConsumption::decode(&hex(TABLE_1307), &hex(SAMPLES_1307)).unwrap();
        let b = LearnedConsumption::decode(&hex(TABLE_1615), &hex(SAMPLES_1615)).unwrap();
        let gained: Vec<(u16, u16)> = a
            .bands
            .iter()
            .zip(&b.bands)
            .filter(|(x, y)| y.samples > x.samples)
            .map(|(x, y)| (x.from_kmh, y.samples - x.samples))
            .collect();
        // 85 km/h cruise -> 85-90 km/h band; city driving -> 30-60 km/h.
        assert!(gained.contains(&(85, 10)));
        assert!(gained.iter().any(|&(kmh, _)| (30..60).contains(&kmh)));
        assert_eq!(b.band_for(85.0).unwrap().kwh_per_100km, 17.1);
    }

    #[test]
    fn rejects_wrong_lengths() {
        assert_eq!(
            LearnedConsumption::decode(&hex(TABLE_1307)[..62], &hex(SAMPLES_1307)),
            None
        );
    }

    // Reads only VCU1 0xEE95 + 0xEE96, in one batched request, and decodes them.
    #[test]
    fn reads_learned_consumption_from_vcu1_in_one_request() {
        let table: Vec<u8> = (0..BANDS as u16)
            .flat_map(|i| (150 + i).to_be_bytes())
            .collect();
        let mut samples = vec![0u8; BANDS * 2];
        samples[2 * 17 + 1] = 4; // 85–90 km/h: 4 samples
        let mut bus = crate::testbus::TestBus::new()
            .with(VCU1, TABLE_DID, table)
            .with(VCU1, SAMPLES_DID, samples);
        let lc = read_learned_consumption(&mut bus).unwrap();
        assert_eq!(lc.total_samples(), 4);
        assert!((lc.weighted_average().unwrap() - 16.7).abs() < 1e-4);
        assert_eq!(bus.requests, vec![(VCU1, vec![TABLE_DID, SAMPLES_DID])]);
        assert!(bus.max_in_flight <= crate::bus::SAFE_MAX_IN_FLIGHT);
        let mut partial = crate::testbus::TestBus::new().with(VCU1, TABLE_DID, vec![0; BANDS * 2]);
        assert_eq!(
            read_learned_consumption(&mut partial),
            None,
            "needs both tables"
        );
    }
}
