//! Odometer readings from every ECU (`0xDD01`).
//!
//! Many ECUs keep their own copy of the odometer: on a 2022 Polestar 2,
//! 33 ECUs answered `0xDD01` (3 bytes, big-endian km) on 2026-11-21, all
//! agreeing. A copy that disagrees with the rest can mean a replaced or
//! swapped module, or a reset odometer. Copies can lag the DIM by a few
//! km if an ECU hasn't synced since the last drive, so agreement is judged
//! within [`TOLERANCE_KM`](crate::odometer::TOLERANCE_KM).

use crate::bus::Bus;
use crate::fastread::BatchReader;

/// Odometer DID.
pub const ODOMETER_DID: u16 = 0xDD01;
/// DIM (instrument cluster), whose reading is shown to the driver.
pub const DIM: u16 = 0x1801;
/// Copies within this many km of the reference count as agreeing.
pub const TOLERANCE_KM: u32 = 10;

/// One ECU's odometer copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdometerReading {
    /// DoIP address.
    pub ecu: u16,
    /// Short name.
    pub name: String,
    /// Kilometres.
    pub km: u32,
}

/// All odometer copies and how well they agree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdometerCheck {
    /// Readings, in registry order.
    pub readings: Vec<OdometerReading>,
}

impl OdometerCheck {
    /// The reference value: the DIM's reading if present, else the most
    /// common value.
    pub fn reference_km(&self) -> Option<u32> {
        if let Some(r) = self.readings.iter().find(|r| r.ecu == DIM) {
            return Some(r.km);
        }
        let mut counts: Vec<(u32, usize)> = Vec::new();
        for r in &self.readings {
            match counts.iter_mut().find(|(k, _)| *k == r.km) {
                Some(c) => c.1 += 1,
                None => counts.push((r.km, 1)),
            }
        }
        counts
            .into_iter()
            .max_by_key(|&(k, n)| (n, k))
            .map(|(k, _)| k)
    }

    /// Readings more than [`TOLERANCE_KM`] from the reference.
    pub fn outliers(&self) -> Vec<&OdometerReading> {
        let Some(reference) = self.reference_km() else {
            return Vec::new();
        };
        self.readings
            .iter()
            .filter(|r| r.km.abs_diff(reference) > TOLERANCE_KM)
            .collect()
    }

    /// Number of readings within the tolerance of the reference.
    pub fn agreeing(&self) -> usize {
        self.readings.len() - self.outliers().len()
    }

    /// Lowest and highest reading.
    pub fn range(&self) -> Option<(u32, u32)> {
        let min = self.readings.iter().map(|r| r.km).min()?;
        let max = self.readings.iter().map(|r| r.km).max()?;
        Some((min, max))
    }
}

/// Decode a `0xDD01` payload (3 bytes, big-endian km).
pub fn decode_km(data: &[u8]) -> Option<u32> {
    (data.len() == 3).then(|| u32::from_be_bytes([0, data[0], data[1], data[2]]))
}

/// Read `0xDD01` from `ecus` (all in parallel); ECUs that don't answer are
/// left out.
pub fn read_odometers<B: Bus>(bus: &mut B, ecus: &[u16]) -> OdometerCheck {
    let v = BatchReader::new(ecus.iter().map(|&e| (e, ODOMETER_DID)))
        .with_composites(false)
        .read(bus);
    OdometerCheck {
        readings: ecus
            .iter()
            .filter_map(|&ecu| {
                let km = decode_km(v.get(&(ecu, ODOMETER_DID))?)?;
                let name = crate::ecu::lookup(ecu)
                    .map_or_else(|| format!("0x{ecu:04X}"), |e| e.short_name.to_string());
                Some(OdometerReading { ecu, name, km })
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(ecu: u16, km: u32) -> OdometerReading {
        OdometerReading {
            ecu,
            name: format!("0x{ecu:04X}"),
            km,
        }
    }

    #[test]
    fn decodes_km() {
        // 2026-11-21 morning: 33 ECUs answered 00 E6 4A.
        assert_eq!(decode_km(&[0x00, 0xE6, 0x4A]), Some(58_954));
        assert_eq!(decode_km(&[0xE6, 0x4A]), None);
    }

    #[test]
    fn all_agree_like_our_car() {
        let mut readings: Vec<_> = (0..32).map(|i| reading(0x1000 + i, 58_954)).collect();
        readings.push(reading(DIM, 58_954));
        let c = OdometerCheck { readings };
        assert_eq!(c.reference_km(), Some(58_954));
        assert_eq!(c.agreeing(), 33);
        assert!(c.outliers().is_empty());
    }

    #[test]
    fn small_lag_agrees_large_gap_is_an_outlier() {
        let c = OdometerCheck {
            readings: vec![
                reading(DIM, 59_010),
                reading(0x1A01, 59_004),
                reading(0x1C01, 41_200),
            ],
        };
        assert_eq!(c.agreeing(), 2);
        assert_eq!(c.outliers()[0].km, 41_200);
        assert_eq!(c.range(), Some((41_200, 59_010)));
    }

    #[test]
    fn without_dim_the_most_common_value_is_the_reference() {
        let c = OdometerCheck {
            readings: vec![reading(1, 100), reading(2, 100), reading(3, 500)],
        };
        assert_eq!(c.reference_km(), Some(100));
    }

    // Reads 0xDD01 from the given ECUs only, decodes km, names known ECUs,
    // drops silent ones, and keeps at most SAFE_MAX_IN_FLIGHT outstanding.
    #[test]
    fn reads_odometers_from_the_given_ecus_within_the_cap() {
        let ecus: Vec<u16> = crate::ecu::addresses().collect();
        let mut bus = crate::testbus::TestBus::new();
        for &e in &ecus[1..] {
            bus.dids.insert((e, ODOMETER_DID), vec![0x00, 0xE6, 0x4A]);
        }
        bus.dids
            .insert((0x1A01, ODOMETER_DID), vec![0x00, 0xE6, 0x40]); // CEM 10 km behind
        let c = read_odometers(&mut bus, &ecus);
        assert_eq!(c.readings.len(), ecus.len() - 1, "first ECU silent");
        let cem = c.readings.iter().find(|r| r.ecu == 0x1A01).unwrap();
        assert_eq!((cem.name.as_str(), cem.km), ("CEM", 58_944));
        assert_eq!(c.reference_km(), Some(58_954));
        let expected: std::collections::BTreeSet<(u16, u16)> =
            ecus.iter().map(|&e| (e, ODOMETER_DID)).collect();
        assert_eq!(bus.asked(), expected);
        assert!(
            bus.max_in_flight <= crate::bus::SAFE_MAX_IN_FLIGHT,
            "{} in flight",
            bus.max_in_flight
        );
    }
}
