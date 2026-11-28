//! Fast batched reads: several DIDs per `0x22` request, with one request in
//! flight per ECU and all ECUs queried at once.
//!
//! The 2026-11-21 speed test on a 2022 Polestar 2 measured this at 5.4×
//! the throughput of one-DID-at-a-time reads (204 vs 38 values/s over the
//! 43 live-data DIDs). Every ECU tested accepted several DIDs per request;
//! the BECM accepted 8 and refused 16, hence [`DEFAULT_MAX_PER_REQUEST`](crate::fastread::DEFAULT_MAX_PER_REQUEST).
//!
//! At most [`SAFE_MAX_IN_FLIGHT`](crate::bus::SAFE_MAX_IN_FLIGHT) requests are outstanding at once across
//! all ECUs (one per ECU was too many for the car, see that constant).
//!
//! A multi-DID response is `62 DID₁ data₁ DID₂ data₂ …` with no lengths, so
//! the reader must know each DID's length. [`BatchReader`](crate::fastread::BatchReader) learns them from
//! a first round of single reads (or takes them up front), and falls back
//! to single reads for any ECU that refuses a batch or answers in a layout
//! that doesn't parse, re-reading the affected DIDs in the same call.

use std::collections::{HashMap, HashSet};

use crate::bus::{exchange, parse_multi, rdbi, Bus, Reply, Request, Target, SAFE_MAX_IN_FLIGHT};
use crate::composite::{self, CompositeLayout};

/// DIDs per request. The BECM accepted 8 and refused 16 in the speed test.
pub const DEFAULT_MAX_PER_REQUEST: usize = 8;

/// Negative responses that are temporary (busy, conditions not correct) and
/// say nothing about whether the ECU accepts batches.
fn is_transient_nrc(nrc: u8) -> bool {
    matches!(nrc, 0x21 | 0x22 | 0x78)
}

/// Reads a fixed set of (ECU, DID) pairs repeatedly, as fast as the ECUs
/// allow.
#[derive(Debug, Clone)]
pub struct BatchReader {
    targets: Vec<(u16, u16)>,
    lens: HashMap<(u16, u16), usize>,
    single_only: HashSet<u16>,
    max_per_request: usize,
    use_composites: bool,
    broken_composites: HashSet<(u16, u16)>,
}

impl BatchReader {
    /// A reader for `pairs` (duplicates are dropped, order kept).
    pub fn new(pairs: impl IntoIterator<Item = (u16, u16)>) -> Self {
        let mut targets = Vec::new();
        for p in pairs {
            if !targets.contains(&p) {
                targets.push(p);
            }
        }
        BatchReader {
            targets,
            lens: HashMap::new(),
            single_only: HashSet::new(),
            max_per_request: DEFAULT_MAX_PER_REQUEST,
            use_composites: true,
            broken_composites: HashSet::new(),
        }
    }

    /// Declare a DID's payload length up front, so the first read can
    /// already be batched.
    pub fn with_len(mut self, ecu: u16, did: u16, len: usize) -> Self {
        self.lens.insert((ecu, did), len);
        self
    }

    /// Change the batch size (1 turns batching off).
    pub fn with_max_per_request(mut self, n: usize) -> Self {
        self.max_per_request = n.max(1);
        self
    }

    /// Read through composite DIDs ([`crate::composite`]) where at least
    /// two wanted DIDs share one (on by default).
    pub fn with_composites(mut self, on: bool) -> Self {
        self.use_composites = on;
        self
    }

    /// ECUs that refused batching and are read one DID at a time.
    pub fn single_only_ecus(&self) -> impl Iterator<Item = u16> + '_ {
        self.single_only.iter().copied()
    }

    /// Read every target once. Returns the payload (bytes after the echoed
    /// DID) of each DID that answered.
    pub fn read<B: Bus>(&mut self, bus: &mut B) -> HashMap<(u16, u16), Vec<u8>> {
        let mut out = HashMap::new();
        let mut ecus: Vec<u16> = Vec::new();
        for &(ecu, _) in &self.targets {
            if !ecus.contains(&ecu) {
                ecus.push(ecu);
            }
        }

        // Composites covering at least two wanted DIDs replace those reads.
        let mut composites: Vec<&'static CompositeLayout> = Vec::new();
        let mut covered: HashSet<(u16, u16)> = HashSet::new();
        if self.use_composites {
            for &ecu in &ecus {
                for layout in composite::for_ecu(ecu) {
                    if self.broken_composites.contains(&(ecu, layout.did)) {
                        continue;
                    }
                    let wanted: Vec<(u16, u16)> = self
                        .targets
                        .iter()
                        .copied()
                        .filter(|&(e, d)| {
                            e == ecu && layout.contains(d) && !covered.contains(&(e, d))
                        })
                        .collect();
                    if wanted.len() >= 2 {
                        covered.extend(wanted);
                        composites.push(layout);
                    }
                }
            }
        }

        // One round: composites alone (they can be large), batches where
        // lengths are known and the ECU allows it, single reads otherwise.
        let mut reqs = Vec::new();
        let mut groups: Vec<Vec<Target>> = Vec::new();
        let mut comp_of: Vec<Option<&'static CompositeLayout>> = Vec::new();
        for layout in &composites {
            reqs.push(rdbi(layout.ecu, &[layout.did]));
            groups.push(Vec::new());
            comp_of.push(Some(layout));
        }
        for &ecu in &ecus {
            let mut batchable = Vec::new();
            for &(e, did) in self
                .targets
                .iter()
                .filter(|(e, d)| *e == ecu && !covered.contains(&(*e, *d)))
            {
                match self.lens.get(&(e, did)) {
                    Some(&len) if self.max_per_request > 1 && !self.single_only.contains(&ecu) => {
                        batchable.push(Target { ecu, did, len })
                    }
                    _ => {
                        reqs.push(rdbi(ecu, &[did]));
                        groups.push(vec![Target {
                            ecu,
                            did,
                            len: usize::MAX,
                        }]);
                        comp_of.push(None);
                    }
                }
            }
            for chunk in batchable.chunks(self.max_per_request) {
                let dids: Vec<u16> = chunk.iter().map(|t| t.did).collect();
                reqs.push(rdbi(ecu, &dids));
                groups.push(chunk.to_vec());
                comp_of.push(None);
            }
        }
        let replies = exchange(bus, &reqs, ecus.len().clamp(1, SAFE_MAX_IN_FLIGHT));

        let mut retry: Vec<(u16, u16)> = Vec::new();
        for ((group, reply), comp) in groups.iter().zip(&replies).zip(&comp_of) {
            if let Some(layout) = comp {
                // No reply or a temporary refusal: just skip it this round;
                // only a reply in an unknown layout (or a definite "no such
                // DID") marks the composite broken for good.
                if matches!(reply, Reply::NoReply)
                    || matches!(reply, Reply::Negative(n) if is_transient_nrc(*n))
                {
                    retry.extend(
                        self.targets
                            .iter()
                            .copied()
                            .filter(|&(e, d)| e == layout.ecu && layout.contains(d)),
                    );
                    continue;
                }
                let parts = match reply {
                    Reply::Positive(r) if r.len() >= 3 => composite::split(layout, &r[3..]),
                    _ => None,
                };
                match parts {
                    Some(parts) => {
                        for (did, data) in parts {
                            if self.targets.contains(&(layout.ecu, did)) {
                                out.insert((layout.ecu, did), data.to_vec());
                            }
                        }
                    }
                    None => {
                        // Not the layout we know: read its members directly.
                        self.broken_composites.insert((layout.ecu, layout.did));
                        retry.extend(
                            self.targets
                                .iter()
                                .copied()
                                .filter(|&(e, d)| e == layout.ecu && layout.contains(d)),
                        );
                    }
                }
                continue;
            }
            let ecu = group[0].ecu;
            let single_unknown = group.len() == 1 && group[0].len == usize::MAX;
            match reply {
                Reply::Positive(r) if single_unknown => {
                    if r.len() >= 3 {
                        let data = r[3..].to_vec();
                        self.lens.insert((ecu, group[0].did), data.len());
                        out.insert((ecu, group[0].did), data);
                    }
                }
                Reply::Positive(r) => match parse_multi(r, group) {
                    Some(values) => {
                        for (t, v) in group.iter().zip(values) {
                            out.insert((t.ecu, t.did), v);
                        }
                    }
                    None => {
                        // Layout changed (a length differs): relearn singly.
                        for t in group {
                            self.lens.remove(&(t.ecu, t.did));
                            retry.push((t.ecu, t.did));
                        }
                    }
                },
                Reply::Negative(nrc) if group.len() > 1 => {
                    // Only a refusal of the batch itself (format, length,
                    // out of range) switches the ECU to single reads for good;
                    // a temporary one (busy, conditions not correct) doesn't.
                    if !is_transient_nrc(*nrc) {
                        self.single_only.insert(ecu);
                    }
                    retry.extend(group.iter().map(|t| (t.ecu, t.did)));
                }
                // A single DID that doesn't answer, or no reply at all:
                // nothing to retry this time.
                _ => {}
            }
        }

        if !retry.is_empty() {
            let reqs: Vec<Request> = retry.iter().map(|&(e, d)| rdbi(e, &[d])).collect();
            let n_ecus = retry.iter().map(|(e, _)| *e).collect::<HashSet<_>>().len();
            for (&(ecu, did), reply) in
                retry
                    .iter()
                    .zip(exchange(bus, &reqs, n_ecus.clamp(1, SAFE_MAX_IN_FLIGHT)))
            {
                if let Reply::Positive(r) = reply {
                    if r.len() >= 3 {
                        self.lens.insert((ecu, did), r.len() - 3);
                        out.insert((ecu, did), r[3..].to_vec());
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::BusEvent;

    /// Fake car: DIDs per ECU, a per-ECU batch limit (requests above it get
    /// NRC 0x13), replies delivered newest-first. Counts requests.
    struct FakeCar {
        dids: HashMap<(u16, u16), Vec<u8>>,
        max_multi: HashMap<u16, usize>,
        queue: Vec<(u16, Vec<u8>)>,
        requests: usize,
        max_outstanding: usize,
        /// ECUs that answer their next multi-DID request with NRC 0x21 (busy).
        busy_once: Vec<u16>,
    }

    impl FakeCar {
        fn new() -> Self {
            let mut dids = HashMap::new();
            for i in 0..12u16 {
                dids.insert((0x1635, 0x4800 + i), vec![i as u8, 0xAA]);
            }
            dids.insert((0x1637, 0x4A00), vec![1, 2, 3, 4]);
            dids.insert((0x1637, 0x4A01), vec![5, 6, 7, 8]);
            FakeCar {
                dids,
                max_multi: HashMap::new(),
                queue: Vec::new(),
                requests: 0,
                max_outstanding: 0,
                busy_once: Vec::new(),
            }
        }
    }

    impl Bus for FakeCar {
        fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            self.requests += 1;
            let dids: Vec<u16> = uds[1..]
                .chunks(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            let limit = self.max_multi.get(&target).copied().unwrap_or(8);
            let busy = dids.len() > 1 && self.busy_once.contains(&target);
            if busy {
                self.busy_once.retain(|&e| e != target);
            }
            let resp = if busy {
                vec![0x7F, 0x22, 0x21]
            } else if dids.len() > limit {
                vec![0x7F, 0x22, 0x13]
            } else {
                let mut r = vec![0x62];
                let mut ok = false;
                for d in dids {
                    if let Some(v) = self.dids.get(&(target, d)) {
                        r.extend_from_slice(&d.to_be_bytes());
                        r.extend_from_slice(v);
                        ok = true;
                    }
                }
                if ok {
                    r
                } else {
                    vec![0x7F, 0x22, 0x31]
                }
            };
            self.queue.push((target, resp));
            self.max_outstanding = self.max_outstanding.max(self.queue.len());
            Ok(())
        }
        fn next_event(&mut self) -> transport::Result<BusEvent> {
            match self.queue.pop() {
                Some((source, data)) => Ok(BusEvent::Message { source, data }),
                None => Err(transport::Error::Timeout("fake")),
            }
        }
    }

    fn pairs() -> Vec<(u16, u16)> {
        let mut p: Vec<(u16, u16)> = (0..12).map(|i| (0x1635, 0x4800 + i)).collect();
        p.extend([(0x1637, 0x4A00), (0x1637, 0x4A01), (0x1637, 0x4AFF)]);
        p
    }

    #[test]
    fn never_more_than_the_safe_number_of_requests_in_flight() {
        let mut car = FakeCar::new();
        // 40 ECUs with one DID each, like the odometer read over the registry.
        let ecus: Vec<u16> = (0..40).map(|i| 0x1000 + i).collect();
        for &e in &ecus {
            car.dids.insert((e, 0xDD01), vec![0, 0xE6, 0x87]);
        }
        let got = BatchReader::new(ecus.iter().map(|&e| (e, 0xDD01)))
            .with_composites(false)
            .read(&mut car);
        assert_eq!(got.len(), 40);
        assert!(
            car.max_outstanding <= SAFE_MAX_IN_FLIGHT,
            "{} in flight",
            car.max_outstanding
        );
    }

    #[test]
    fn a_busy_reply_doesnt_stop_batching() {
        let mut car = FakeCar::new();
        let mut r = BatchReader::new(pairs());
        r.read(&mut car); // learn lengths
        car.busy_once.push(0x1635);
        let busy_round = r.read(&mut car);
        assert_eq!(
            busy_round.len(),
            14,
            "busy batch re-read singly the same round"
        );
        assert_eq!(r.single_only_ecus().count(), 0, "busy (0x21) is temporary");
        car.requests = 0;
        r.read(&mut car);
        assert_eq!(car.requests, 4, "back to batches");
    }

    #[test]
    fn learns_lengths_then_batches() {
        let mut car = FakeCar::new();
        let mut r = BatchReader::new(pairs());
        let first = r.read(&mut car);
        assert_eq!(first.len(), 14); // 0x4AFF doesn't exist
        assert_eq!(car.requests, 15); // learning round: one per DID
        car.requests = 0;
        let second = r.read(&mut car);
        assert_eq!(second, first);
        // BECM 12 DIDs -> 2 batches; IEM 2 known -> 1 batch; 0x4AFF single.
        assert_eq!(car.requests, 4);
        assert_eq!(second[&(0x1637, 0x4A01)], vec![5, 6, 7, 8]);
    }

    #[test]
    fn known_lengths_batch_from_the_start() {
        let mut car = FakeCar::new();
        let mut r = BatchReader::new([(0x1637, 0x4A00), (0x1637, 0x4A01)])
            .with_len(0x1637, 0x4A00, 4)
            .with_len(0x1637, 0x4A01, 4);
        assert_eq!(r.read(&mut car).len(), 2);
        assert_eq!(car.requests, 1);
    }

    #[test]
    fn refused_batches_fall_back_to_singles_in_the_same_read() {
        let mut car = FakeCar::new();
        car.max_multi.insert(0x1635, 1); // BECM refuses any batch
        let mut r = BatchReader::new(pairs());
        r.read(&mut car); // learn
        let values = r.read(&mut car);
        assert_eq!(values.len(), 14, "nothing lost to the refusal");
        assert_eq!(r.single_only_ecus().collect::<Vec<_>>(), vec![0x1635]);
        car.requests = 0;
        r.read(&mut car);
        assert_eq!(car.requests, 12 + 1 + 1); // BECM singly, IEM batch, 0x4AFF
    }

    /// Add BECM composite 0xEDC1 (DA81 + DA82 + 4895) to the fake car.
    fn with_composite(car: &mut FakeCar, valid: bool) {
        car.dids.insert((0x1635, 0xDA81), vec![0x2E, 0x70]);
        car.dids.insert((0x1635, 0xDA82), vec![0x27, 0xCE]);
        car.dids.insert((0x1635, 0x4895), vec![0x55]);
        let tag = if valid { 0x48 } else { 0x49 }; // invalid: wrong member tag
        car.dids.insert(
            (0x1635, 0xEDC1),
            vec![
                0xDA, 0x81, 0x2E, 0x70, 0xDA, 0x82, 0x27, 0xCE, tag, 0x95, 0x55,
            ],
        );
    }

    #[test]
    fn reads_members_through_a_composite() {
        let mut car = FakeCar::new();
        with_composite(&mut car, true);
        let mut r = BatchReader::new([(0x1635, 0xDA81), (0x1635, 0xDA82), (0x1635, 0x4895)]);
        let v = r.read(&mut car);
        assert_eq!(car.requests, 1, "one composite read");
        assert_eq!(v[&(0x1635, 0xDA82)], vec![0x27, 0xCE]);
        assert_eq!(v[&(0x1635, 0x4895)], vec![0x55]);
    }

    #[test]
    fn a_mismatching_composite_falls_back_to_direct_reads() {
        let mut car = FakeCar::new();
        with_composite(&mut car, false);
        let mut r = BatchReader::new([(0x1635, 0xDA81), (0x1635, 0x4895)]);
        let v = r.read(&mut car);
        assert_eq!(v[&(0x1635, 0xDA81)], vec![0x2E, 0x70], "nothing lost");
        assert_eq!(v[&(0x1635, 0x4895)], vec![0x55]);
        car.requests = 0;
        r.read(&mut car);
        assert_eq!(car.requests, 1, "composite skipped, members batched");
    }

    #[test]
    fn a_changed_length_is_relearned() {
        let mut car = FakeCar::new();
        let mut r = BatchReader::new([(0x1637, 0x4A00), (0x1637, 0x4A01)])
            .with_len(0x1637, 0x4A00, 2) // wrong: really 4 bytes
            .with_len(0x1637, 0x4A01, 4);
        let values = r.read(&mut car);
        assert_eq!(values[&(0x1637, 0x4A00)], vec![1, 2, 3, 4]);
        car.requests = 0;
        r.read(&mut car);
        assert_eq!(car.requests, 1, "batched again with the right length");
    }

    // A batch size of 1 means single reads; 0 is clamped to 1.
    #[test]
    fn max_per_request_limits_batch_size() {
        let mut car = FakeCar::new();
        let mut r = BatchReader::new(pairs()).with_max_per_request(4);
        r.read(&mut car); // learn
        car.requests = 0;
        r.read(&mut car);
        // BECM 12 DIDs -> 3 batches of 4; IEM 2 -> 1 batch; 0x4AFF single.
        assert_eq!(car.requests, 3 + 1 + 1);
        let mut single = BatchReader::new(pairs()).with_max_per_request(0);
        single.read(&mut car);
        car.requests = 0;
        assert_eq!(single.read(&mut car).len(), 14);
        assert_eq!(car.requests, 15, "one request per DID");
    }
}
