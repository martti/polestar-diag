//! Test-only fake car shared by the read-path tests.
//!
//! [`TestBus`] answers `ReadDataByIdentifier` (single or multi-DID, as
//! ISO 14229-1 allows) from a table, over both [`Bus`] and
//! [`DiagnosticTransport`]. It records every request and the most requests
//! ever outstanding at once, so tests can check that a read path asks only
//! the (ECU, DID) pairs it should and stays within
//! [`crate::bus::SAFE_MAX_IN_FLIGHT`] (see that constant for why).

use std::collections::{BTreeSet, HashMap};

use transport::DiagnosticTransport;

use crate::bus::{Bus, BusEvent};

/// Fake car answering RDBI from a table; replies arrive newest-first.
#[derive(Debug, Default)]
pub(crate) struct TestBus {
    /// DID payloads (without the echoed DID) per (ECU, DID).
    pub dids: HashMap<(u16, u16), Vec<u8>>,
    /// Every request: target ECU and the DIDs it asked for.
    pub requests: Vec<(u16, Vec<u16>)>,
    /// Most requests outstanding (sent, reply not yet taken) at once.
    pub max_in_flight: usize,
    queue: Vec<(u16, Vec<u8>)>,
}

impl TestBus {
    /// An empty car.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one DID value (builder style).
    pub fn with(mut self, ecu: u16, did: u16, data: impl Into<Vec<u8>>) -> Self {
        self.dids.insert((ecu, did), data.into());
        self
    }

    /// Every (ECU, DID) pair asked for, sorted and deduplicated.
    pub fn asked(&self) -> BTreeSet<(u16, u16)> {
        self.requests
            .iter()
            .flat_map(|(e, ds)| ds.iter().map(move |&d| (*e, d)))
            .collect()
    }

    /// The reply the car gives to `uds` sent to `ecu`.
    fn respond(&mut self, ecu: u16, uds: &[u8]) -> Vec<u8> {
        if uds.first() != Some(&0x22) || uds.len() < 3 || uds.len().is_multiple_of(2) {
            self.requests.push((ecu, Vec::new()));
            return vec![0x7F, uds.first().copied().unwrap_or(0), 0x11];
        }
        let dids: Vec<u16> = uds[1..]
            .chunks(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        self.requests.push((ecu, dids.clone()));
        let mut r = vec![0x62];
        for d in dids {
            if let Some(v) = self.dids.get(&(ecu, d)) {
                r.extend_from_slice(&d.to_be_bytes());
                r.extend_from_slice(v);
            }
        }
        if r.len() == 1 {
            vec![0x7F, 0x22, 0x31]
        } else {
            r
        }
    }
}

impl Bus for TestBus {
    fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
        let r = self.respond(target, uds);
        self.queue.push((target, r));
        self.max_in_flight = self.max_in_flight.max(self.queue.len());
        Ok(())
    }

    fn next_event(&mut self) -> transport::Result<BusEvent> {
        match self.queue.pop() {
            Some((source, data)) => Ok(BusEvent::Message { source, data }),
            None => Err(transport::Error::Timeout("test bus")),
        }
    }
}

impl DiagnosticTransport for TestBus {
    fn send(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
        self.post(target, uds)
    }

    fn recv(&mut self) -> transport::Result<(u16, Vec<u8>)> {
        match self.queue.pop() {
            Some(r) => Ok(r),
            None => Err(transport::Error::Timeout("test bus")),
        }
    }
}

mod tests {
    use super::*;

    // Multi-DID requests get the DIDs that exist; none at all is NRC 0x31.
    #[test]
    fn answers_multi_did_requests_and_records_them() {
        let mut bus = TestBus::new().with(0x1A01, 0x4028, [1, 2]);
        bus.post(0x1A01, &[0x22, 0x40, 0x28, 0x00, 0x01]).unwrap();
        bus.post(0x1A01, &[0x22, 0x00, 0x01]).unwrap();
        assert_eq!(bus.max_in_flight, 2);
        assert_eq!(
            bus.next_event().unwrap(),
            BusEvent::Message {
                source: 0x1A01,
                data: vec![0x7F, 0x22, 0x31]
            }
        );
        assert_eq!(bus.recv().unwrap(), (0x1A01, vec![0x62, 0x40, 0x28, 1, 2]));
        assert_eq!(bus.asked(), [(0x1A01, 0x0001), (0x1A01, 0x4028)].into());
    }
}
