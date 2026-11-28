//! Reading the pack's cell data from the BECM without assuming its layout.
//!
//! Only the 78 kWh pack (108 cell groups = 27 modules × 4) has been
//! verified. Other packs (e.g. the 96-group LFP pack on 2024+ single-motor
//! cars) are handled by taking counts from the car and refusing to show
//! per-cell numbers when the sources disagree; see [`read_cells`](crate::battery::read_cells).

use transport::uds::read_data_by_identifier;
use transport::{DiagnosticTransport, Error};

use crate::decode::{
    self, CellLayout, CellSeries, PackCellVoltages, MODULE_VOLTAGE_DID_END,
    MODULE_VOLTAGE_DID_START,
};

/// BECM DoIP address.
pub const BECM: u16 = 0x1635;

/// NRC `requestOutOfRange`: the DID doesn't exist on this ECU.
const NRC_OUT_OF_RANGE: u8 = 0x31;

/// Result of reading the per-module cell voltages.
#[derive(Debug, Clone, Default)]
pub struct ModuleVoltagesRead {
    /// Positional pack (module *i* + 1 at index *i*), trimmed after the last
    /// module DID that exists.
    pub pack: PackCellVoltages,
    /// Modules that exist but couldn't be read: (module number, DID, error).
    pub errors: Vec<(usize, u16, String)>,
}

impl ModuleVoltagesRead {
    /// Cell count implied by the module DIDs (modules × 4), only when every
    /// module was read.
    pub fn module_cells(&self) -> Option<usize> {
        self.pack.is_complete().then(|| self.pack.modules.len() * 4)
    }
}

/// Read the per-module cell voltages `0x4B10..=0x4B2A`.
///
/// Module slots keep their DID position. Trailing DIDs that answer
/// `requestOutOfRange` are taken to mean the pack has fewer modules and are
/// dropped; any other failure leaves a `None` and an entry in `errors`.
pub fn read_module_voltages<T: DiagnosticTransport>(t: &mut T) -> ModuleVoltagesRead {
    let mut out = ModuleVoltagesRead::default();
    let mut last_existing = 0;
    for (i, did) in (MODULE_VOLTAGE_DID_START..=MODULE_VOLTAGE_DID_END).enumerate() {
        let module = i + 1;
        let slot = match read_data_by_identifier(t, BECM, did) {
            Ok(data) => {
                last_existing = module;
                match decode::decode_module_cell_voltages(&data) {
                    Ok(m) => Some(m),
                    Err(e) => {
                        out.errors.push((module, did, e.to_string()));
                        None
                    }
                }
            }
            Err(Error::UdsNegative {
                nrc: NRC_OUT_OF_RANGE,
                ..
            }) => None,
            Err(e) => {
                last_existing = module;
                out.errors.push((module, did, e.to_string()));
                None
            }
        };
        out.pack.modules.push(slot);
    }
    out.pack.modules.truncate(last_existing);
    out
}

/// Read the per-cell series (0.1 mV voltages, SoH, capacity) and check that
/// they describe one layout. On a mismatch the series come back empty and
/// the layout says why. `module_cells` is
/// [`ModuleVoltagesRead::module_cells`], if the module voltages were read.
pub fn read_cells<T: DiagnosticTransport>(
    t: &mut T,
    module_cells: Option<usize>,
) -> (CellSeries, CellLayout) {
    let mut read = |did, decode: fn(&[u8]) -> Result<Vec<f32>, decode::DecodeError>| {
        read_data_by_identifier(t, BECM, did)
            .ok()
            .and_then(|d| decode(&d).ok())
    };
    CellSeries {
        voltages_mv: read(
            decode::CELL_VOLTAGES_FINE_DID,
            decode::decode_cell_voltages_fine,
        ),
        soh_pct: read(decode::CELL_SOH_DID, decode::decode_cell_soh),
        capacity_ah: read(decode::CELL_CAPACITY_DID, decode::decode_cell_capacity),
    }
    .checked(module_cells)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Fake BECM: DIDs in `dids` answer with their bytes, DIDs in `broken`
    /// time out, everything else answers requestOutOfRange.
    struct FakeBecm {
        dids: HashMap<u16, Vec<u8>>,
        broken: Vec<u16>,
        pending: Option<transport::Result<Vec<u8>>>,
    }

    impl FakeBecm {
        /// A pack with `modules` modules of 4 cells at 3600 mV, and per-cell
        /// series with `cells` entries each (SoH 90 %, capacity 180 Ah).
        fn pack(modules: u16, cells: [usize; 3]) -> Self {
            let mut dids = HashMap::new();
            for m in 0..modules {
                dids.insert(0x4B10 + m, [0x0E, 0x10].repeat(4));
            }
            dids.insert(
                decode::CELL_VOLTAGES_FINE_DID,
                [0x8C, 0xA0].repeat(cells[0]),
            ); // 3600.0 mV
            dids.insert(
                decode::CELL_SOH_DID,
                [&[0u8][..], &[0x23, 0x28].repeat(cells[1])].concat(),
            ); // 90.00 %
            dids.insert(decode::CELL_CAPACITY_DID, [0x46, 0x50].repeat(cells[2])); // 180.00 Ah
            FakeBecm {
                dids,
                broken: vec![],
                pending: None,
            }
        }
    }

    impl DiagnosticTransport for FakeBecm {
        fn send(&mut self, _target: u16, uds: &[u8]) -> transport::Result<()> {
            let did = u16::from_be_bytes([uds[1], uds[2]]);
            self.pending = Some(if self.broken.contains(&did) {
                Err(Error::Timeout("fake"))
            } else {
                Ok(match self.dids.get(&did) {
                    Some(d) => [&[0x62, uds[1], uds[2]][..], d].concat(),
                    None => vec![0x7F, 0x22, NRC_OUT_OF_RANGE],
                })
            });
            Ok(())
        }
        fn recv(&mut self) -> transport::Result<(u16, Vec<u8>)> {
            self.pending.take().unwrap().map(|r| (BECM, r))
        }
    }

    #[test]
    fn verified_108_cell_pack() {
        let mut car = FakeBecm::pack(27, [108, 108, 108]);
        let mv = read_module_voltages(&mut car);
        assert!(mv.errors.is_empty());
        assert_eq!(mv.module_cells(), Some(108));
        let (cells, layout) = read_cells(&mut car, mv.module_cells());
        assert!(layout.is_verified_108());
        assert_eq!(cells.soh_pct.as_ref().unwrap().len(), 108);
        assert!((cells.nominal_capacity_ah().unwrap() - 200.0).abs() < 0.01);
    }

    #[test]
    fn smaller_pack_is_read_with_its_own_count() {
        // A 96-group pack: 24 module DIDs exist, 0x4B28..=0x4B2A don't.
        let mut car = FakeBecm::pack(24, [96, 96, 96]);
        let mv = read_module_voltages(&mut car);
        assert_eq!(mv.pack.modules.len(), 24);
        assert_eq!(mv.module_cells(), Some(96));
        let (cells, layout) = read_cells(&mut car, mv.module_cells());
        assert_eq!(layout, CellLayout::Cells(96));
        assert!(!layout.is_verified_108());
        assert_eq!(cells.capacity_ah.unwrap().len(), 96);
    }

    #[test]
    fn mismatched_series_are_dropped() {
        let mut car = FakeBecm::pack(27, [108, 120, 108]);
        let mv = read_module_voltages(&mut car);
        let (cells, layout) = read_cells(&mut car, mv.module_cells());
        assert_eq!(cells, CellSeries::default());
        match layout {
            CellLayout::Mismatch(why) => assert!(why.contains("cell SoH: 120"), "{why}"),
            other => panic!("expected mismatch, got {other:?}"),
        }
    }

    #[test]
    fn a_failed_module_keeps_later_numbering() {
        let mut car = FakeBecm::pack(27, [108, 108, 108]);
        car.broken.push(0x4B14); // module 5 times out
        let mv = read_module_voltages(&mut car);
        assert_eq!(mv.pack.modules.len(), 27);
        assert!(mv.pack.modules[4].is_none());
        assert_eq!(mv.pack.present().nth(4).map(|(n, _)| n), Some(6));
        assert_eq!(mv.errors.len(), 1);
        assert_eq!(mv.errors[0].0, 5);
        // Incomplete module read: it doesn't vote on the layout.
        assert_eq!(mv.module_cells(), None);
        let (_, layout) = read_cells(&mut car, mv.module_cells());
        assert!(layout.is_verified_108());
    }

    #[test]
    fn longer_module_payload_is_rejected_not_truncated() {
        let mut car = FakeBecm::pack(27, [108, 108, 108]);
        car.dids.insert(0x4B10, [0x0E, 0x10].repeat(6)); // 6 cells: unknown layout
        let mv = read_module_voltages(&mut car);
        assert!(mv.pack.modules[0].is_none());
        assert!(mv.errors[0].2.contains("unexpected length"));
    }
}
