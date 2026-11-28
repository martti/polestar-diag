//! Raw, pipelined access to the diagnostic bus: the request engine every
//! multi-ECU read uses (batched reads, sweeps).
//!
//! [`exchange`](crate::bus::exchange) keeps several requests outstanding (at most one per ECU,
//! at most [`SAFE_MAX_IN_FLIGHT`](crate::bus::SAFE_MAX_IN_FLIGHT) in all), matches replies to requests
//! even when they arrive out of order, handles responsePending, and keeps
//! track of late replies so they aren't taken for the next request.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde::Serialize;
use transport::connection::{diagnostic_message, Connection};
use transport::doip::Payload;

const SID_SESSION: u8 = 0x10;
const SID_RDBI: u8 = 0x22;
const NRC_PENDING: u8 = 0x78;

/// How long a request may wait for its reply before it counts as failed
/// (the connection's read timeout is 2 s; P2* allows up to 5 s after a
/// responsePending, which resets this clock by keeping the ECU busy).
pub const REQUEST_TIMEOUT: Duration = Duration::from_millis(1500);

// ---------------------------------------------------------------------------
// Bus: raw, pipelinable access to the DoIP connection
// ---------------------------------------------------------------------------

/// One event from the bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusEvent {
    /// A UDS message from an ECU (response or NRC).
    Message {
        /// ECU address.
        source: u16,
        /// UDS bytes, starting with the SID.
        data: Vec<u8>,
    },
    /// The gateway refused to forward our message to `source` (DoIP 0x8003).
    Nack {
        /// ECU the message was meant for.
        source: u16,
    },
    /// Something irrelevant (positive ack, message for another tester, ...).
    Ignored,
}

/// Most requests outstanding at once across all ECUs, for every read path
/// that queries several ECUs (batched reads, sweeps). Kept small so
/// diagnostic traffic stays a light load on the car's networks.
pub const SAFE_MAX_IN_FLIGHT: usize = 4;

/// Fire-and-forget access to the diagnostic bus. Unlike
/// [`transport::DiagnosticTransport`], `post` doesn't wait for anything, so
/// several requests (to different ECUs) can be in flight at once.
pub trait Bus {
    /// Send a UDS request without waiting for an ack or response.
    fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()>;
    /// Wait for the next event. Returns an error on timeout.
    fn next_event(&mut self) -> transport::Result<BusEvent>;
}

impl Bus for Connection {
    fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
        let msg = diagnostic_message(self.tester_address, target, uds.to_vec());
        self.send_raw(&msg)
    }

    fn next_event(&mut self) -> transport::Result<BusEvent> {
        let tester = self.tester_address;
        Ok(match self.recv_raw()?.payload {
            Payload::DiagnosticMessage(m) if m.target_address == tester => BusEvent::Message {
                source: m.source_address,
                data: m.user_data,
            },
            Payload::Other {
                payload_type: 0x8003,
                bytes,
            } if bytes.len() >= 4 => BusEvent::Nack {
                source: u16::from_be_bytes([bytes[0], bytes[1]]),
            },
            _ => BusEvent::Ignored,
        })
    }
}

// ---------------------------------------------------------------------------
// Request engine
// ---------------------------------------------------------------------------

/// A UDS request to one ECU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// ECU address.
    pub ecu: u16,
    /// UDS bytes, starting with the SID.
    pub uds: Vec<u8>,
}

/// What came back for one [`Request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Positive response (UDS bytes, starting with SID + 0x40).
    Positive(Vec<u8>),
    /// Negative response code.
    Negative(u8),
    /// Timed out, refused by the gateway, or couldn't be sent.
    NoReply,
}

/// Whether `resp` answers `req` (as opposed to being a stale reply to an
/// earlier request).
fn answers(req: &[u8], resp: &[u8]) -> bool {
    match resp {
        [0x7F, sid, ..] => *sid == req[0],
        [sid, rest @ ..] if *sid == req[0].wrapping_add(0x40) => {
            // Positive RDBI starts with one of the requested DIDs (with
            // several DIDs, ECUs leave out the ones they don't have, so it
            // isn't always the first); 0x10 echoes the subfunction.
            match req[0] {
                SID_RDBI => rest.len() >= 2 && req[1..].chunks(2).any(|d| d == &rest[..2]),
                SID_SESSION => rest.first() == req.get(1),
                _ => true,
            }
        }
        _ => false,
    }
}

/// Send `reqs` and collect the replies (in request order), keeping at most
/// `max_in_flight` requests outstanding and never more than one per ECU.
///
/// `max_in_flight = 1` is plain sequential request/response. When the bus
/// times out, only requests that have waited at least [`REQUEST_TIMEOUT`]
/// fail; younger ones (to ECUs that may still answer) stay in flight, so
/// one silent ECU doesn't cost the others their replies.
pub fn exchange<B: Bus>(bus: &mut B, reqs: &[Request], max_in_flight: usize) -> Vec<Reply> {
    exchange_with_timeout(bus, reqs, max_in_flight, REQUEST_TIMEOUT)
}

/// Replies still owed by ECUs for requests that timed out, per ECU.
///
/// ECUs answer requests in order, so a late reply to a timed-out request
/// arrives before the reply to the next one. A late negative reply carries
/// no DID, so without this it would be taken as the answer to whatever was
/// sent next (for a batched sweep: all of a batch's DIDs counted as
/// missing). Keep one across calls that talk to the same ECUs.
#[derive(Debug, Clone, Default)]
pub struct LateReplies(HashMap<u16, u32>);

impl LateReplies {
    /// Replies `ecu` is believed to still owe.
    pub fn owed(&self, ecu: u16) -> u32 {
        self.0.get(&ecu).copied().unwrap_or(0)
    }

    fn add(&mut self, ecu: u16) {
        *self.0.entry(ecu).or_default() += 1;
    }

    /// Consume one owed reply; false if none was owed.
    fn take(&mut self, ecu: u16) -> bool {
        match self.0.get_mut(&ecu) {
            Some(n) if *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        }
    }

    fn clear(&mut self, ecu: u16) {
        self.0.remove(&ecu);
    }
}

/// [`exchange`] with a custom per-request timeout.
pub fn exchange_with_timeout<B: Bus>(
    bus: &mut B,
    reqs: &[Request],
    max_in_flight: usize,
    timeout: Duration,
) -> Vec<Reply> {
    exchange_tracking_late(
        bus,
        reqs,
        max_in_flight,
        timeout,
        &mut LateReplies::default(),
    )
}

/// [`exchange_with_timeout`], carrying owed late replies across calls.
pub fn exchange_tracking_late<B: Bus>(
    bus: &mut B,
    reqs: &[Request],
    max_in_flight: usize,
    timeout: Duration,
    late: &mut LateReplies,
) -> Vec<Reply> {
    let mut replies = vec![Reply::NoReply; reqs.len()];
    let mut order: Vec<u16> = Vec::new();
    let mut queues: HashMap<u16, VecDeque<usize>> = HashMap::new();
    for (i, r) in reqs.iter().enumerate() {
        if !queues.contains_key(&r.ecu) {
            order.push(r.ecu);
        }
        queues.entry(r.ecu).or_default().push_back(i);
    }
    // Per ECU: request index, when sent (or last 0x78), and whether a
    // negative reply was already skipped as a late one for this request.
    let mut in_flight: HashMap<u16, (usize, Instant, bool)> = HashMap::new();
    let mut next_ecu = 0usize;
    let max_in_flight = max_in_flight.max(1);

    loop {
        // Fill free slots, round-robin over ECUs that have work and are idle.
        let mut scanned = 0;
        while in_flight.len() < max_in_flight && scanned < order.len() {
            let ecu = order[next_ecu % order.len()];
            next_ecu += 1;
            scanned += 1;
            if in_flight.contains_key(&ecu) {
                continue;
            }
            if let Some(i) = queues.get_mut(&ecu).and_then(VecDeque::pop_front) {
                if bus.post(ecu, &reqs[i].uds).is_ok() {
                    in_flight.insert(ecu, (i, Instant::now(), false));
                }
                scanned = 0;
            }
        }
        if in_flight.is_empty() {
            break;
        }
        match bus.next_event() {
            Ok(BusEvent::Message { source, data }) => 'msg: {
                let Some(&(i, _, skipped)) = in_flight.get(&source) else {
                    // Nothing in flight to this ECU: a late reply.
                    late.take(source);
                    break 'msg;
                };
                if !answers(&reqs[i].uds, &data) {
                    late.take(source);
                    break 'msg;
                }
                if data.len() >= 3 && data[0] == 0x7F && data[2] == NRC_PENDING {
                    // Still working on it: restart this request's clock.
                    in_flight.insert(source, (i, Instant::now(), skipped));
                    break 'msg;
                }
                if data[0] == 0x7F && !skipped && late.take(source) {
                    // Probably the late answer to a timed-out request; the
                    // real one follows. Skip at most one per request.
                    if let Some(e) = in_flight.get_mut(&source) {
                        e.2 = true;
                    }
                    break 'msg;
                }
                // ECUs answer in order: nothing older is still coming.
                late.clear(source);
                replies[i] = if data[0] == 0x7F {
                    Reply::Negative(data.get(2).copied().unwrap_or(0))
                } else {
                    Reply::Positive(data)
                };
                in_flight.remove(&source);
            }
            Ok(BusEvent::Nack { source }) => {
                in_flight.remove(&source);
            }
            Ok(BusEvent::Ignored) | Err(_) => {}
        }
        // Expire requests after every event, not only on a read timeout:
        // keepalive acks and other ECUs' replies can keep the bus busy
        // enough that it never times out while one ECU stays silent.
        in_flight.retain(|&ecu, (_, sent, skipped)| {
            let alive = sent.elapsed() < timeout;
            // A request whose skipped "late" reply was really its own
            // doesn't leave anything owed.
            if !alive && !*skipped {
                late.add(ecu);
            }
            alive
        });
    }
    replies
}

// ---------------------------------------------------------------------------
// Building and parsing requests
// ---------------------------------------------------------------------------

/// A DID on an ECU, with the payload length learned from a plain read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Target {
    /// ECU address.
    pub ecu: u16,
    /// DID.
    pub did: u16,
    /// Payload length in bytes.
    pub len: usize,
}

/// A `0x22` request for one or more DIDs.
pub fn rdbi(ecu: u16, dids: &[u16]) -> Request {
    let mut uds = vec![SID_RDBI];
    for d in dids {
        uds.extend_from_slice(&d.to_be_bytes());
    }
    Request { ecu, uds }
}

/// Split a multi-DID response (`62 D1 data1 D2 data2 ...`) using the known
/// lengths. `None` if the layout doesn't match.
pub fn parse_multi(resp: &[u8], targets: &[Target]) -> Option<Vec<Vec<u8>>> {
    let mut rest = resp.strip_prefix(&[SID_RDBI + 0x40])?;
    let mut out = Vec::with_capacity(targets.len());
    for t in targets {
        if rest.len() < 2 + t.len || rest[..2] != t.did.to_be_bytes() {
            return None;
        }
        out.push(rest[2..2 + t.len].to_vec());
        rest = &rest[2 + t.len..];
    }
    rest.is_empty().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulated car: DID values per ECU and a multi-DID limit. Responses
    /// are queued and, to exercise pipelining, delivered newest-first when
    /// several are pending.
    struct FakeBus {
        dids: HashMap<(u16, u16), Vec<u8>>,
        max_multi: HashMap<u16, usize>,
        queue: Vec<(u16, Vec<u8>)>,
        max_seen_in_flight: usize,
        in_flight: usize,
    }

    impl FakeBus {
        fn new() -> Self {
            FakeBus {
                dids: HashMap::new(),
                max_multi: HashMap::new(),
                queue: Vec::new(),
                max_seen_in_flight: 0,
                in_flight: 0,
            }
        }

        fn respond(&self, ecu: u16, uds: &[u8]) -> Vec<u8> {
            let neg = |nrc: u8| vec![0x7F, uds[0], nrc];
            if uds[0] != SID_RDBI {
                return neg(0x11);
            }
            let dids: Vec<u16> = uds[1..]
                .chunks(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            if dids.len() > self.max_multi.get(&ecu).copied().unwrap_or(1) {
                return neg(0x13);
            }
            let mut r = vec![0x62];
            for d in dids {
                let Some(data) = self.dids.get(&(ecu, d)) else {
                    return neg(0x31);
                };
                r.extend_from_slice(&d.to_be_bytes());
                r.extend_from_slice(data);
            }
            r
        }
    }

    impl Bus for FakeBus {
        fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            self.in_flight += 1;
            self.max_seen_in_flight = self.max_seen_in_flight.max(self.in_flight);
            let r = self.respond(target, uds);
            self.queue.push((target, r));
            Ok(())
        }

        fn next_event(&mut self) -> transport::Result<BusEvent> {
            match self.queue.pop() {
                Some((source, data)) => {
                    self.in_flight -= 1;
                    Ok(BusEvent::Message { source, data })
                }
                None => Err(transport::Error::Timeout("fake")),
            }
        }
    }

    fn car() -> FakeBus {
        let mut b = FakeBus::new();
        for (did, v) in [
            (0x4801u16, vec![1, 2]),
            (0x4802, vec![3]),
            (0x4803, vec![4, 5, 6]),
            (0x4804, vec![7, 8]),
        ] {
            b.dids.insert((0x1635, did), v);
        }
        b.dids.insert((0x1637, 0x4A00), vec![9, 9, 9, 9]);
        b.dids.insert((0x1637, 0x4A01), vec![8, 8]);
        b
    }

    #[test]
    fn exchange_matches_out_of_order_replies() {
        let mut b = car();
        let reqs = vec![
            rdbi(0x1635, &[0x4801]),
            rdbi(0x1637, &[0x4A00]),
            rdbi(0x1635, &[0x4802]),
        ];
        let r = exchange(&mut b, &reqs, 8);
        assert_eq!(r[0], Reply::Positive(vec![0x62, 0x48, 0x01, 1, 2]));
        assert_eq!(r[1], Reply::Positive(vec![0x62, 0x4A, 0x00, 9, 9, 9, 9]));
        assert_eq!(r[2], Reply::Positive(vec![0x62, 0x48, 0x02, 3]));
        // Never more than one in flight per ECU: 2 ECUs -> at most 2.
        assert_eq!(b.max_seen_in_flight, 2);
    }

    /// Bus where one ECU never answers and the others answer only after a
    /// delay, so a timeout happens while their requests are in flight.
    struct SlowBus {
        silent: u16,
        pending: Vec<(Instant, u16, Vec<u8>)>,
    }

    impl Bus for SlowBus {
        fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            if target != self.silent {
                let mut r = vec![0x62, uds[1], uds[2]];
                r.push(0x01);
                self.pending
                    .push((Instant::now() + Duration::from_millis(30), target, r));
            }
            Ok(())
        }
        fn next_event(&mut self) -> transport::Result<BusEvent> {
            // Report a timeout first, before the slow replies are due.
            if let Some(pos) = self
                .pending
                .iter()
                .position(|(due, _, _)| Instant::now() >= *due)
            {
                let (_, source, data) = self.pending.remove(pos);
                return Ok(BusEvent::Message { source, data });
            }
            std::thread::sleep(Duration::from_millis(10));
            Err(transport::Error::Timeout("fake"))
        }
    }

    #[test]
    fn a_silent_ecu_does_not_cost_others_their_replies() {
        let mut bus = SlowBus {
            silent: 0x1BBC,
            pending: Vec::new(),
        };
        let reqs = vec![
            rdbi(0x1BBC, &[0x4800]),
            rdbi(0x1635, &[0x4801]),
            rdbi(0x1637, &[0x4A00]),
        ];
        let r = exchange(&mut bus, &reqs, 3);
        assert_eq!(r[0], Reply::NoReply);
        assert!(matches!(r[1], Reply::Positive(_)));
        assert!(matches!(r[2], Reply::Positive(_)));
    }

    /// Bus that is always busy (keepalive acks) and never times out.
    struct BusyBus;

    impl Bus for BusyBus {
        fn post(&mut self, _: u16, _: &[u8]) -> transport::Result<()> {
            Ok(())
        }
        fn next_event(&mut self) -> transport::Result<BusEvent> {
            std::thread::sleep(Duration::from_millis(2));
            Ok(BusEvent::Ignored)
        }
    }

    #[test]
    fn requests_expire_even_when_the_bus_never_times_out() {
        let started = Instant::now();
        let r = exchange_with_timeout(
            &mut BusyBus,
            &[rdbi(0x1BBC, &[0x4800])],
            1,
            Duration::from_millis(30),
        );
        assert_eq!(r, vec![Reply::NoReply]);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// One ECU answering in order: each post takes the next scripted
    /// (delay, reply); `None` means the request is lost.
    struct ScriptBus {
        script: VecDeque<(u64, Option<Vec<u8>>)>,
        due: Vec<(Instant, Vec<u8>)>,
    }

    impl Bus for ScriptBus {
        fn post(&mut self, _: u16, _: &[u8]) -> transport::Result<()> {
            let (delay, reply) = self.script.pop_front().expect("unscripted request");
            if let Some(reply) = reply {
                let after = self.due.last().map_or(Instant::now(), |d| d.0);
                let at = (Instant::now() + Duration::from_millis(delay)).max(after);
                self.due.push((at, reply));
            }
            Ok(())
        }
        fn next_event(&mut self) -> transport::Result<BusEvent> {
            if self.due.first().is_some_and(|d| Instant::now() >= d.0) {
                let (_, data) = self.due.remove(0);
                return Ok(BusEvent::Message {
                    source: 0x1635,
                    data,
                });
            }
            std::thread::sleep(Duration::from_millis(2));
            Err(transport::Error::Timeout("fake"))
        }
    }

    #[test]
    fn a_late_negative_reply_is_not_taken_for_the_next_request() {
        let t = Duration::from_millis(40);
        let mut bus = ScriptBus {
            script: VecDeque::from([
                (60, Some(vec![0x7F, 0x22, 0x31])),      // A: answered too late
                (0, Some(vec![0x62, 0x48, 0x01, 0xAA])), // B (a batch): has a hit
            ]),
            due: Vec::new(),
        };
        let mut late = LateReplies::default();
        let a = exchange_tracking_late(&mut bus, &[rdbi(0x1635, &[0x4800])], 1, t, &mut late);
        assert_eq!(a, vec![Reply::NoReply]);
        assert_eq!(late.owed(0x1635), 1);
        let b = exchange_tracking_late(
            &mut bus,
            &[rdbi(0x1635, &[0x4801, 0x4802])],
            1,
            t,
            &mut late,
        );
        assert_eq!(b, vec![Reply::Positive(vec![0x62, 0x48, 0x01, 0xAA])]);
        assert_eq!(late.owed(0x1635), 0);
    }

    #[test]
    fn a_lost_request_costs_at_most_one_extra_timeout() {
        let t = Duration::from_millis(40);
        let mut bus = ScriptBus {
            script: VecDeque::from([
                (0, None),                         // A: lost, never answered
                (0, Some(vec![0x7F, 0x22, 0x31])), // B: skipped as A's late reply
                (0, Some(vec![0x7F, 0x22, 0x31])), // C: taken normally
            ]),
            due: Vec::new(),
        };
        let mut late = LateReplies::default();
        let mut one = |did| {
            exchange_tracking_late(&mut bus, &[rdbi(0x1635, &[did])], 1, t, &mut late).remove(0)
        };
        assert_eq!(one(0x4800), Reply::NoReply);
        assert_eq!(one(0x4801), Reply::NoReply);
        assert_eq!(one(0x4802), Reply::Negative(0x31));
    }

    #[test]
    fn exchange_sequential_keeps_one_in_flight() {
        let mut b = car();
        let reqs = vec![rdbi(0x1635, &[0x4801]), rdbi(0x1637, &[0x4A00])];
        exchange(&mut b, &reqs, 1);
        assert_eq!(b.max_seen_in_flight, 1);
    }

    #[test]
    fn answers_rejects_stale_messages() {
        assert!(answers(&[0x22, 0x48, 0x01], &[0x62, 0x48, 0x01, 0]));
        assert!(!answers(&[0x22, 0x48, 0x01], &[0x62, 0x48, 0x02, 0]));
        assert!(answers(&[0x22, 0x48, 0x01], &[0x7F, 0x22, 0x31]));
        assert!(answers(&[0x10, 0x03], &[0x50, 0x03, 0, 50, 1, 244]));
        assert!(!answers(&[0x10, 0x03], &[0x50, 0x01, 0, 50, 1, 244]));
        // Multi-DID request where the first DID doesn't exist.
        assert!(answers(
            &[0x22, 0x00, 0x01, 0xF1, 0x86],
            &[0x62, 0xF1, 0x86, 0x01]
        ));
        assert!(!answers(
            &[0x22, 0x00, 0x01, 0xF1, 0x86],
            &[0x62, 0xF1, 0x90, 0x01]
        ));
    }

    #[test]
    fn parse_multi_splits_by_length() {
        let ts = [
            Target {
                ecu: 1,
                did: 0x4801,
                len: 2,
            },
            Target {
                ecu: 1,
                did: 0x4802,
                len: 1,
            },
        ];
        let resp = [0x62, 0x48, 0x01, 1, 2, 0x48, 0x02, 3];
        assert_eq!(parse_multi(&resp, &ts), Some(vec![vec![1, 2], vec![3]]));
        assert_eq!(parse_multi(&resp[..7], &ts), None);
        assert_eq!(
            parse_multi(&[0x62, 0x48, 0x02, 3, 0x48, 0x01, 1, 2], &ts),
            None
        );
    }
}
