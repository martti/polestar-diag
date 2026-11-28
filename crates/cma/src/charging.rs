//! Lifetime charging statistics from the OBC (`0x1634`, "BCCM-B+ChargerCtrl").
//!
//! Found on a 2022 Polestar 2 (2026-11-21) by sweeping before, during and
//! after one AC and one DC charge:
//!
//! | DID | Content | Evidence |
//! |---|---|---|
//! | `0xEE20` | AC charging sessions | 390 → 391 after the AC charge stopped, 392 after a short automatic restart; unchanged by the DC charge |
//! | `0xEE24` | DC charging sessions | 22 → 23 after the DC charge; unchanged by the AC charge |
//! | `0xEE2E` | two lifetime totals: AC (bytes 0–3) and DC (bytes 4–7) | AC field +1 after ~2 kWh of AC, DC field +5 after 10.07 kWh of DC |
//!
//! The session counters include short restarts (when the cable relocks and
//! charging resumes), so they read a little above the number of plug-ins.
//!
//! The `0xEE2E` totals are **unconfirmed**: the AC field fits lifetime AC
//! energy in kWh (13,329 kWh over 58,994 km = 22.6 kWh/100 km at the plug,
//! against 20–22 kWh/100 km while driving), the DC field steps of about
//! 2 kWh. One more charge of known size would settle the units.

use crate::bus::Bus;
use crate::fastread::BatchReader;

/// OBC DoIP address.
pub const OBC: u16 = 0x1634;
/// AC charging sessions (u16).
pub const AC_SESSIONS_DID: u16 = 0xEE20;
/// DC charging sessions (u16).
pub const DC_SESSIONS_DID: u16 = 0xEE24;
/// Lifetime totals: AC (u32) then DC (u32), units unconfirmed.
pub const TOTALS_DID: u16 = 0xEE2E;

/// Lifetime charging statistics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChargeStats {
    /// AC charging sessions (`0xEE20`).
    pub ac_sessions: Option<u16>,
    /// DC charging sessions (`0xEE24`).
    pub dc_sessions: Option<u16>,
    /// AC lifetime total from `0xEE2E`, probably kWh (unconfirmed).
    pub ac_total_raw: Option<u32>,
    /// DC lifetime total from `0xEE2E`, probably ~2 kWh steps (unconfirmed).
    pub dc_total_raw: Option<u32>,
}

impl ChargeStats {
    /// AC + DC sessions, if both were read.
    pub fn total_sessions(&self) -> Option<u32> {
        Some(self.ac_sessions? as u32 + self.dc_sessions? as u32)
    }
}

/// Decode a 2-byte session counter (`0xEE20`, `0xEE24`).
pub fn decode_sessions(data: &[u8]) -> Option<u16> {
    (data.len() == 2).then(|| u16::from_be_bytes([data[0], data[1]]))
}

/// Decode the two lifetime totals in `0xEE2E` (8 bytes: u32 AC, u32 DC).
pub fn decode_totals(data: &[u8]) -> Option<(u32, u32)> {
    (data.len() == 8).then(|| {
        (
            u32::from_be_bytes([data[0], data[1], data[2], data[3]]),
            u32::from_be_bytes([data[4], data[5], data[6], data[7]]),
        )
    })
}

/// Read the charging statistics from the OBC (the two counters share the
/// composite `0xEDC2`, so the batch reader fetches them in one request).
pub fn read_charge_stats<B: Bus>(bus: &mut B) -> ChargeStats {
    let v = BatchReader::new([
        (OBC, AC_SESSIONS_DID),
        (OBC, DC_SESSIONS_DID),
        (OBC, TOTALS_DID),
    ])
    .read(bus);
    let get = |did| v.get(&(OBC, did));
    let totals = get(TOTALS_DID).and_then(|d| decode_totals(d));
    ChargeStats {
        ac_sessions: get(AC_SESSIONS_DID).and_then(|d| decode_sessions(d)),
        dc_sessions: get(DC_SESSIONS_DID).and_then(|d| decode_sessions(d)),
        ac_total_raw: totals.map(|t| t.0),
        dc_total_raw: totals.map(|t| t.1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::BusEvent;
    use std::collections::HashMap;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn decodes_counters_and_totals_from_the_car() {
        // OBC on 2026-11-21: before the AC charge, after it, after the DC charge.
        assert_eq!(decode_sessions(&hex("0186")), Some(390));
        assert_eq!(decode_sessions(&hex("0188")), Some(392));
        assert_eq!(decode_sessions(&hex("0017")), Some(23));
        assert_eq!(decode_totals(&hex("0000341100000099")), Some((13329, 153)));
        assert_eq!(decode_totals(&hex("000034110000009E")), Some((13329, 158)));
        assert_eq!(decode_sessions(&hex("01")), None);
        assert_eq!(decode_totals(&hex("00003411")), None);
    }

    /// Fake OBC with the post-DC values; answers single and composite reads.
    struct FakeObc(HashMap<u16, Vec<u8>>, Vec<(u16, Vec<u8>)>, usize);

    impl Bus for FakeObc {
        fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            self.2 += 1;
            let mut r = vec![0x62];
            for c in uds[1..].chunks(2) {
                let did = u16::from_be_bytes([c[0], c[1]]);
                if let Some(d) = self.0.get(&did) {
                    r.extend_from_slice(c);
                    r.extend_from_slice(d);
                }
            }
            self.1.push((
                target,
                if r.len() > 1 {
                    r
                } else {
                    vec![0x7F, 0x22, 0x31]
                },
            ));
            Ok(())
        }
        fn next_event(&mut self) -> transport::Result<BusEvent> {
            self.1
                .pop()
                .map(|(source, data)| BusEvent::Message { source, data })
                .ok_or(transport::Error::Timeout("fake"))
        }
    }

    #[test]
    fn reads_stats_through_the_composite() {
        let layout = crate::composite::for_ecu(OBC)
            .find(|l| l.contains(AC_SESSIONS_DID))
            .unwrap();
        // Build the composite from per-DID values (all members present).
        let mut members: HashMap<u16, Vec<u8>> = layout
            .parts
            .iter()
            .map(|&(d, l)| (d, vec![0; l as usize]))
            .collect();
        members.insert(AC_SESSIONS_DID, hex("0188"));
        members.insert(DC_SESSIONS_DID, hex("0017"));
        let composite: Vec<u8> = layout
            .parts
            .iter()
            .flat_map(|&(d, _)| d.to_be_bytes().into_iter().chain(members[&d].clone()))
            .collect();
        let mut dids = members.clone();
        dids.insert(layout.did, composite);
        dids.insert(TOTALS_DID, hex("000034110000009E"));
        let mut obc = FakeObc(dids, Vec::new(), 0);
        let s = read_charge_stats(&mut obc);
        assert_eq!(s.ac_sessions, Some(392));
        assert_eq!(s.dc_sessions, Some(23));
        assert_eq!(s.total_sessions(), Some(415));
        assert_eq!((s.ac_total_raw, s.dc_total_raw), (Some(13329), Some(158)));
        assert_eq!(obc.2, 2, "composite + 0xEE2E");
    }
}
