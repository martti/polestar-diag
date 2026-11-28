//! Factory option list (CEM `0xC010`).
//!
//! 256 bytes, one per option index: `0` = not offered on this car,
//! `1` = supported (the car is built to carry it) but not fitted, `2` =
//! fitted at the factory. On a 2022 Polestar 2 (2026-11-21) every byte was
//! 0, 1 or 2 (74 / 106 / 76); another car of the same model in a public
//! screenshot had the same 74 "not offered", which fits the meaning.
//!
//! Which option each index stands for is mostly unknown, so indexes are
//! numbered. Names are added only once checked against a car
//! ([`option_name`](crate::build_options::option_name)).

use crate::bus::Bus;
use crate::fastread::BatchReader;

/// Central electronic module.
pub const CEM: u16 = 0x1A01;
/// Option list DID.
pub const BUILD_LIST_DID: u16 = 0xC010;

/// State of one option index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionState {
    /// Not offered on this car (`0`).
    Absent,
    /// Supported by the car's build but not fitted (`1`).
    Supported,
    /// Fitted at the factory (`2`).
    Fitted,
    /// Any other byte value (not seen so far).
    Unknown(u8),
}

impl OptionState {
    /// Decode one byte.
    pub fn from_byte(b: u8) -> Self {
        match b {
            0 => Self::Absent,
            1 => Self::Supported,
            2 => Self::Fitted,
            other => Self::Unknown(other),
        }
    }

    /// Short label, e.g. "fitted".
    pub fn label(self) -> &'static str {
        match self {
            Self::Absent => "not offered",
            Self::Supported => "supported, not fitted",
            Self::Fitted => "fitted",
            Self::Unknown(_) => "unknown code",
        }
    }
}

/// The decoded option list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildOptions {
    /// One state per option index.
    pub states: Vec<OptionState>,
}

/// Counts per state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OptionCounts {
    /// Fitted at the factory.
    pub fitted: usize,
    /// Supported but not fitted.
    pub supported: usize,
    /// Not offered.
    pub absent: usize,
    /// Unrecognised codes.
    pub unknown: usize,
}

impl BuildOptions {
    /// Decode the raw `0xC010` payload; `None` if empty.
    pub fn decode(data: &[u8]) -> Option<Self> {
        (!data.is_empty()).then(|| Self {
            states: data.iter().map(|&b| OptionState::from_byte(b)).collect(),
        })
    }

    /// How many indexes are in each state.
    pub fn counts(&self) -> OptionCounts {
        let mut c = OptionCounts::default();
        for s in &self.states {
            match s {
                OptionState::Fitted => c.fitted += 1,
                OptionState::Supported => c.supported += 1,
                OptionState::Absent => c.absent += 1,
                OptionState::Unknown(_) => c.unknown += 1,
            }
        }
        c
    }

    /// Indexes in the given state.
    pub fn indexes(&self, state: OptionState) -> Vec<usize> {
        self.states
            .iter()
            .enumerate()
            .filter(|(_, &s)| s == state)
            .map(|(i, _)| i)
            .collect()
    }
}

/// Name of an option index, for the few that have been checked against a
/// car. `0x02` = dual motor: reads "fitted" on our dual-motor car (both
/// drive units answer).
pub fn option_name(index: usize) -> Option<&'static str> {
    match index {
        0x02 => Some("Dual motor (AWD)"),
        _ => None,
    }
}

/// Read the option list from the CEM.
pub fn read_build_options<B: Bus>(bus: &mut B) -> Option<BuildOptions> {
    let v = BatchReader::new([(CEM, BUILD_LIST_DID)])
        .with_composites(false)
        .read(bus);
    BuildOptions::decode(v.get(&(CEM, BUILD_LIST_DID))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic list: same byte values and layout rules as the car's.
    fn sample() -> Vec<u8> {
        let mut d = vec![0u8; 256];
        for (i, b) in d.iter_mut().enumerate().take(182) {
            *b = if i % 3 == 2 || i == 2 { 2 } else { 1 };
        }
        d
    }

    #[test]
    fn decodes_states_and_counts() {
        let o = BuildOptions::decode(&sample()).unwrap();
        assert_eq!(o.states.len(), 256);
        let c = o.counts();
        assert_eq!(c.fitted + c.supported + c.absent + c.unknown, 256);
        assert_eq!(c.absent, 74);
        assert_eq!(c.unknown, 0);
        assert_eq!(o.states[2], OptionState::Fitted);
        assert!(o.indexes(OptionState::Fitted).contains(&2));
        assert_eq!(option_name(2), Some("Dual motor (AWD)"));
        assert_eq!(option_name(3), None);
    }

    #[test]
    fn unknown_codes_and_empty_payloads() {
        let o = BuildOptions::decode(&[0, 1, 2, 7]).unwrap();
        assert_eq!(o.states[3], OptionState::Unknown(7));
        assert_eq!(o.counts().unknown, 1);
        assert_eq!(OptionState::Supported.label(), "supported, not fitted");
        assert_eq!(BuildOptions::decode(&[]), None);
    }

    // Reads only CEM 0xC010, decodes it, one request at a time.
    #[test]
    fn reads_the_option_list_from_the_cem_only() {
        let mut bus = crate::testbus::TestBus::new().with(CEM, BUILD_LIST_DID, sample());
        let o = read_build_options(&mut bus).unwrap();
        assert_eq!(o.counts().absent, 74);
        assert_eq!(bus.asked(), [(CEM, BUILD_LIST_DID)].into());
        assert!(bus.max_in_flight <= crate::bus::SAFE_MAX_IN_FLIGHT);
        assert_eq!(
            read_build_options(&mut crate::testbus::TestBus::new()),
            None,
            "CEM silent on 0xC010"
        );
    }
}
