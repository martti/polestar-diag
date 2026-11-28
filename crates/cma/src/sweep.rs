//! Full-range DID sweeps and sweep diffs, for discovering undocumented data.
//!
//! A *sweep* asks one or more ECUs for every DID in a range (by default
//! `0x0000..=0xFFFF`) with `ReadDataByIdentifier` and records each one that
//! answers, along with its raw bytes. Sweeps are saved as JSON
//! ([`SweepFile`](crate::sweep::SweepFile)) labelled with the car's state at the time ("parked",
//! "ac-charging", "driving", ...).
//!
//! A *diff* ([`diff`](crate::sweep::diff)) compares two sweeps taken in different states. DIDs
//! whose bytes change with the state are the live signals worth decoding;
//! the byte positions that changed narrow down where the value sits.
//!
//! # Privacy
//!
//! By default a sweep redacts identifying payloads: the DIDs in
//! [`PRIVATE_DIDS`](crate::sweep::PRIVATE_DIDS) and any payload that contains the car's VIN. A redacted
//! hit keeps its DID and length (both useful for discovery) but drops the
//! bytes. Pass [`SweepOptions::include_private`](crate::sweep::SweepOptions::include_private) to keep everything, e.g.
//! for a sweep that never leaves your own machine.

use std::collections::{BTreeMap, HashMap};

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use transport::uds::service;
use transport::DiagnosticTransport;

use crate::bus::{
    exchange_tracking_late, exchange_with_timeout, Bus, LateReplies, Reply, Request,
    REQUEST_TIMEOUT,
};

/// Version of the JSON layout written by this module.
pub const SWEEP_FORMAT_VERSION: u32 = 1;

/// DIDs whose payloads identify the car or its owner. Redacted by default.
/// Each entry is `(DID, reason)`; private on every ECU unless listed in
/// [`PRIVATE_DIDS_ON`] instead.
pub const PRIVATE_DIDS: &[(u16, &str)] = &[
    (0xF190, "VIN"),
    (0xF18C, "ECU serial number"),
    (0xEDA0, "identification block (contains serial number)"),
    (0xF114, "factory record (contains VIN and order number)"),
    (0xFD45, "GPS position"),
    (0xFD44, "GNSS stream (location)"),
    (
        0xEE52,
        "component ID (CEM; looks like a serial / production code)",
    ),
    // Found on the TCAM and IHU of a 2022 Polestar 2 (2026-11-21).
    (0x45FD, "SIM card number (ICCID)"),
    (0x4600, "SIM subscriber ID (IMSI)"),
    (0xCF05, "modem IMEI"),
    (0xD085, "eSIM ID (EID)"),
    (0xA009, "phone number"),
    (0xE502, "position (text)"),
    (0xE504, "position fix details"),
    (0x4659, "network registration incl. cell ID"),
    (0x4682, "connectivity details"),
    (0x4733, "network status incl. SIM country/network"),
];

/// DIDs private only on one ECU, because the same number means something
/// harmless elsewhere: `(ECU, DID, reason)`. IHU 0xD903 is the drive-cycle
/// connectivity log; on the DIM the same DID is the service-used counter.
pub const PRIVATE_DIDS_ON: &[(u16, u16, &str)] =
    &[(0x1201, 0xD903, "drive-cycle connectivity log (times)")];

/// Why `did` on `ecu` is on the private lists, if it is.
pub fn private_reason(ecu: u16, did: u16) -> Option<&'static str> {
    PRIVATE_DIDS
        .iter()
        .find(|(d, _)| *d == did)
        .map(|(_, why)| *why)
        .or_else(|| {
            PRIVATE_DIDS_ON
                .iter()
                .find(|(e, d, _)| *e == ecu && *d == did)
                .map(|(_, _, why)| *why)
        })
}

/// Consecutive transport failures (timeouts, I/O errors) after which an
/// ECU is considered asleep or gone and the sweep moves on.
pub const MAX_CONSECUTIVE_ERRORS: u32 = 8;

/// How many replies to read after one request while skipping stale ones
/// (late answers to an earlier, timed-out request).
const MAX_STALE_REPLIES: usize = 4;

/// A complete sweep, as stored on disk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SweepFile {
    /// Layout version, [`SWEEP_FORMAT_VERSION`] when written by this build.
    pub format: u32,
    /// Version of the tool that wrote the file.
    pub tool_version: String,
    /// Start time, seconds since the Unix epoch.
    pub created_unix: u64,
    /// The car's state during the sweep, e.g. `"parked"` or `"ac-charging"`.
    pub label: String,
    /// Free-form notes (outside temperature, SoC, what was switched on, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Whether identifying payloads were redacted.
    pub redacted: bool,
    /// One entry per swept ECU, in sweep order.
    pub ecus: Vec<EcuSweep>,
}

/// Results of sweeping one ECU.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EcuSweep {
    /// DoIP logical address.
    #[serde(with = "hex_u16")]
    pub address: u16,
    /// Short name from the ECU registry, or the hex address if unknown.
    pub name: String,
    /// Inclusive DID ranges that were requested.
    pub ranges: Vec<DidRange>,
    /// False if the sweep stopped early (ECU stopped answering, or the
    /// user interrupted it). `last_did` says how far it got.
    pub complete: bool,
    /// Last DID that was requested.
    #[serde(with = "hex_u16")]
    pub last_did: u16,
    /// Wall-clock time spent on this ECU, in milliseconds.
    pub elapsed_ms: u64,
    /// DIDs that returned a positive response.
    pub hits: Vec<DidHit>,
    /// DIDs that exist but refused to answer in the default session
    /// (security access denied, conditions not correct, ...).
    pub restricted: Vec<DidRestricted>,
    /// Number of transport errors (timeouts, I/O, protocol mismatches).
    pub errors: u32,
    /// Batch size used for discovery, if batched (see
    /// [`check_batch_support`]); absent for one-by-one sweeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<u8>,
}

/// An inclusive DID range.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct DidRange {
    /// First DID.
    #[serde(with = "hex_u16")]
    pub start: u16,
    /// Last DID (inclusive).
    #[serde(with = "hex_u16")]
    pub end: u16,
}

impl DidRange {
    /// The full 16-bit DID space.
    pub const FULL: DidRange = DidRange {
        start: 0x0000,
        end: 0xFFFF,
    };

    /// Number of DIDs in the range.
    pub fn len(&self) -> u32 {
        self.end as u32 - self.start as u32 + 1
    }

    /// Always false: an inclusive range holds at least one DID.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Parse `"0x4000-0x4FFF"`, `"4000-4FFF"` or a single DID `"0xF190"`.
    pub fn parse(s: &str) -> Result<DidRange, String> {
        let (a, b) = match s.split_once('-') {
            Some((a, b)) => (a, b),
            None => (s, s),
        };
        let start = parse_hex_u16(a)?;
        let end = parse_hex_u16(b)?;
        if start > end {
            return Err(format!(
                "range start 0x{start:04X} is after end 0x{end:04X}"
            ));
        }
        Ok(DidRange { start, end })
    }
}

/// One DID that answered.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DidHit {
    /// The DID.
    #[serde(with = "hex_u16")]
    pub did: u16,
    /// Payload length in bytes (after the echoed DID).
    pub len: usize,
    /// Payload as uppercase hex, or `None` if redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// Why the payload was redacted, if it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted: Option<String>,
}

impl DidHit {
    /// Decode the hex payload back to bytes. `None` if redacted or malformed.
    pub fn bytes(&self) -> Option<Vec<u8>> {
        self.data.as_deref().and_then(decode_hex)
    }
}

/// One DID that exists but refused to answer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DidRestricted {
    /// The DID.
    #[serde(with = "hex_u16")]
    pub did: u16,
    /// Negative response code returned.
    #[serde(with = "hex_u8")]
    pub nrc: u8,
}

/// Options for [`sweep_ecu`].
#[derive(Debug, Clone, Default)]
pub struct SweepOptions {
    /// Keep identifying payloads instead of redacting them.
    pub include_private: bool,
    /// The car's VIN, if known. Any payload containing it is redacted
    /// (unless `include_private` is set).
    pub vin: Option<String>,
}

/// Progress callback result: keep going or stop this ECU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Continue sweeping.
    Continue,
    /// Stop now; the ECU is marked incomplete.
    Stop,
}

/// Outcome of a single DID read, as seen by the sweep.
enum ReadOutcome {
    Hit(Vec<u8>),
    /// DID exists but access is restricted.
    Restricted(u8),
    /// DID does not exist (or the service is unsupported).
    Absent,
    /// Transport-level failure.
    Failed,
}

/// NRCs meaning "this DID exists but won't answer now".
fn is_restricted_nrc(nrc: u8) -> bool {
    matches!(
        nrc,
        0x14 // responseTooLong
        | 0x22 // conditionsNotCorrect
        | 0x33 // securityAccessDenied
        | 0x7E // subFunctionNotSupportedInActiveSession
        | 0x7F // serviceNotSupportedInActiveSession
    )
}

/// Read one DID, skipping stale replies from earlier timed-out requests.
///
/// `late` counts replies the ECU still owes for earlier reads that timed
/// out. A late negative reply carries no DID, so while one is owed the
/// first negative reply is skipped (at most one per read) instead of being
/// recorded against this DID.
fn read_did<T: DiagnosticTransport>(t: &mut T, ecu: u16, did: u16, late: &mut u32) -> ReadOutcome {
    let request = [
        service::READ_DATA_BY_IDENTIFIER,
        (did >> 8) as u8,
        did as u8,
    ];
    if t.send(ecu, &request).is_err() {
        return ReadOutcome::Failed;
    }
    let mut skipped = false;
    for _ in 0..MAX_STALE_REPLIES {
        let (source, resp) = match t.recv() {
            Ok(r) => r,
            Err(_) => {
                if !skipped {
                    *late += 1;
                }
                return ReadOutcome::Failed;
            }
        };
        if source != ecu {
            continue; // stale reply from another ECU
        }
        match resp.as_slice() {
            [0x62, hi, lo, data @ ..] => {
                if u16::from_be_bytes([*hi, *lo]) == did {
                    *late = 0;
                    return ReadOutcome::Hit(data.to_vec());
                }
                // Positive reply for an earlier DID: stale, read again.
                *late = late.saturating_sub(1);
            }
            [0x7F, 0x22, nrc, ..] => {
                if *late > 0 && !skipped {
                    *late -= 1;
                    skipped = true;
                    continue;
                }
                *late = 0;
                return if is_restricted_nrc(*nrc) {
                    ReadOutcome::Restricted(*nrc)
                } else {
                    ReadOutcome::Absent
                };
            }
            _ => return ReadOutcome::Failed,
        }
    }
    ReadOutcome::Failed
}

/// Whether a payload's text looks like personal data: SIM/eSIM numbers
/// (89 followed by 16+ digits), IMSI/IMEI (exactly 15 digits), phone
/// numbers (`+` and 8+ digits) or coordinates written as text (`lat…`
/// followed by a decimal number). Catches these in DIDs not (yet) listed
/// in [`PRIVATE_DIDS`].
pub fn looks_personal(data: &[u8]) -> Option<&'static str> {
    let n = data.len();
    let mut i = 0;
    while i < n {
        let c = data[i];
        if c == b'+' && i + 1 < n && data[i + 1].is_ascii_digit() {
            let digits = data[i + 1..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if digits >= 8 {
                return Some("looks like a phone number");
            }
        }
        if c.is_ascii_digit() && (i == 0 || !data[i - 1].is_ascii_digit()) {
            let run = data[i..].iter().take_while(|b| b.is_ascii_digit()).count();
            if data[i..].starts_with(b"89") && run >= 18 {
                return Some("looks like a SIM/eSIM number");
            }
            if run == 15 {
                return Some("looks like an IMSI/IMEI");
            }
            i += run;
            continue;
        }
        if data[i..].len() >= 3 && data[i..i + 3].eq_ignore_ascii_case(b"lat") {
            // "lat", "lat1", "latitude" ... then up to 3 separators, a number with 3+ decimals.
            let mut j = i + 3;
            while j < n && (data[j].is_ascii_alphabetic() || data[j].is_ascii_digit()) && j < i + 10
            {
                j += 1;
            }
            let start = j;
            while j < n && j < start + 3 && matches!(data[j], b':' | b'=' | b' ' | b'"') {
                j += 1;
            }
            if j < n && data[j] == b'-' {
                j += 1;
            }
            let int = data[j.min(n)..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            let k = j + int;
            if int >= 1 && k < n && data[k] == b'.' {
                let dec = data[k + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                if dec >= 3 {
                    return Some("looks like coordinates");
                }
            }
        }
        i += 1;
    }
    None
}

/// Why a payload should be redacted, if it should.
fn redaction_reason(ecu: u16, did: u16, data: &[u8], opts: &SweepOptions) -> Option<String> {
    if opts.include_private {
        return None;
    }
    if let Some(why) = private_reason(ecu, did) {
        return Some(why.to_string());
    }
    if let Some(why) = looks_personal(data) {
        return Some(why.to_string());
    }
    if let Some(vin) = opts.vin.as_deref() {
        let vin = vin.as_bytes();
        if !vin.is_empty() && data.windows(vin.len()).any(|w| w == vin) {
            return Some("contains VIN".to_string());
        }
    }
    None
}

/// Sweep `ranges` on one ECU.
///
/// `progress` is called before each request with the DID about to be read
/// and the hit count so far; returning [`Flow::Stop`] ends the sweep early.
/// The sweep also stops after [`MAX_CONSECUTIVE_ERRORS`] transport failures
/// in a row.
pub fn sweep_ecu<T, F>(
    t: &mut T,
    ecu: u16,
    ranges: &[DidRange],
    opts: &SweepOptions,
    mut progress: F,
) -> EcuSweep
where
    T: DiagnosticTransport,
    F: FnMut(u16, usize) -> Flow,
{
    let started = std::time::Instant::now();
    let name = crate::ecu::lookup(ecu)
        .map_or_else(|| format!("0x{ecu:04X}"), |e| e.short_name.to_string());
    let mut out = EcuSweep {
        address: ecu,
        name,
        ranges: ranges.to_vec(),
        complete: true,
        last_did: ranges.first().map_or(0, |r| r.start),
        elapsed_ms: 0,
        hits: Vec::new(),
        restricted: Vec::new(),
        errors: 0,
        batch: None,
    };
    let mut consecutive_errors = 0u32;
    let mut late = 0u32;

    'outer: for range in ranges {
        for did in range.start..=range.end {
            if progress(did, out.hits.len()) == Flow::Stop {
                out.complete = false;
                break 'outer;
            }
            out.last_did = did;
            match read_did(t, ecu, did, &mut late) {
                ReadOutcome::Hit(data) => {
                    consecutive_errors = 0;
                    let redacted = redaction_reason(ecu, did, &data, opts);
                    out.hits.push(DidHit {
                        did,
                        len: data.len(),
                        data: if redacted.is_some() {
                            None
                        } else {
                            Some(encode_hex(&data))
                        },
                        redacted,
                    });
                }
                ReadOutcome::Restricted(nrc) => {
                    consecutive_errors = 0;
                    out.restricted.push(DidRestricted { did, nrc });
                }
                ReadOutcome::Absent => consecutive_errors = 0,
                ReadOutcome::Failed => {
                    out.errors += 1;
                    consecutive_errors += 1;
                    if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                        out.complete = false;
                        break 'outer;
                    }
                }
            }
        }
    }
    out.elapsed_ms = started.elapsed().as_millis() as u64;
    out
}

/// Build per-ECU DID ranges covering only what answered (hits and
/// restricted DIDs) in an earlier sweep, merging consecutive DIDs.
///
/// A full-range sweep of every ECU takes hours; re-sweeping only the DIDs
/// a baseline found takes minutes, which makes it practical to capture
/// many car states.
pub fn ranges_from(baseline: &SweepFile) -> Vec<(u16, Vec<DidRange>)> {
    baseline
        .ecus
        .iter()
        .map(|e| {
            let mut dids: Vec<u16> = e
                .hits
                .iter()
                .map(|h| h.did)
                .chain(e.restricted.iter().map(|r| r.did))
                .collect();
            dids.sort_unstable();
            dids.dedup();
            let mut ranges: Vec<DidRange> = Vec::new();
            for did in dids {
                match ranges.last_mut() {
                    Some(r) if r.end != u16::MAX && r.end + 1 == did => r.end = did,
                    _ => ranges.push(DidRange {
                        start: did,
                        end: did,
                    }),
                }
            }
            (e.address, ranges)
        })
        .filter(|(_, r)| !r.is_empty())
        .collect()
}

// ---------------------------------------------------------------------------
// Parallel sweep
// ---------------------------------------------------------------------------

/// Default number of ECUs swept at once by [`sweep_parallel`] (one request
/// in flight each); kept at [`crate::bus::SAFE_MAX_IN_FLIGHT`].
pub const DEFAULT_PARALLEL: usize = crate::bus::SAFE_MAX_IN_FLIGHT;

/// Default DIDs per batch for ECUs that pass [`check_batch_support`]. The
/// BECM accepted 8 DIDs per request in the 2026-11-21 speed test.
pub const DEFAULT_BATCH: usize = 8;

/// Largest number of requests sent to one ECU per round.
const MAX_CHUNK: usize = 256;
/// First and post-error round size: small, so a silent ECU is found fast.
const MIN_CHUNK: usize = 8;

/// Progress of a parallel sweep, reported after each round.
#[derive(Debug, Clone)]
pub struct ParallelProgress {
    /// ECUs being swept right now.
    pub active: Vec<String>,
    /// ECUs finished so far.
    pub finished: usize,
    /// ECUs in the whole plan.
    pub total_ecus: usize,
    /// DIDs resolved so far, all ECUs together.
    pub done: u64,
    /// DIDs in the whole plan.
    pub total: u64,
    /// Hits so far, all ECUs together.
    pub hits: usize,
}

/// One unit of work for an ECU: a single DID, or a batch whose DIDs are
/// re-read singly unless the ECU says none of them exist.
enum Work {
    Single(u16),
    Batch(Vec<u16>),
}

/// One ECU being swept.
struct ActiveEcu {
    result: EcuSweep,
    ranges: Vec<DidRange>,
    /// Next range index and DID within it; `None` when exhausted.
    cursor: Option<(usize, u16)>,
    /// DIDs to re-read one by one (from batches that weren't all absent).
    pending: std::collections::VecDeque<u16>,
    /// DIDs already retried once after a timeout.
    retried: std::collections::HashSet<u16>,
    /// DIDs that timed out twice and were given up on.
    gave_up: Vec<u16>,
    batch: usize,
    chunk: usize,
    consecutive_errors: u32,
    started: Instant,
}

impl ActiveEcu {
    fn new(ecu: u16, ranges: &[DidRange], batch: usize) -> Self {
        let name = crate::ecu::lookup(ecu)
            .map_or_else(|| format!("0x{ecu:04X}"), |e| e.short_name.to_string());
        ActiveEcu {
            result: EcuSweep {
                address: ecu,
                name,
                ranges: ranges.to_vec(),
                complete: true,
                last_did: ranges.first().map_or(0, |r| r.start),
                elapsed_ms: 0,
                hits: Vec::new(),
                restricted: Vec::new(),
                errors: 0,
                batch: (batch > 1).then_some(batch as u8),
            },
            ranges: ranges.to_vec(),
            cursor: ranges.first().map(|r| (0, r.start)),
            pending: Default::default(),
            retried: Default::default(),
            gave_up: Vec::new(),
            batch: batch.max(1),
            chunk: MIN_CHUNK,
            consecutive_errors: 0,
            started: Instant::now(),
        }
    }

    fn next_did(&mut self) -> Option<u16> {
        let (ri, did) = self.cursor?;
        let r = self.ranges[ri];
        self.cursor = if did < r.end {
            Some((ri, did + 1))
        } else {
            self.ranges.get(ri + 1).map(|n| (ri + 1, n.start))
        };
        Some(did)
    }

    /// Up to `self.chunk` requests: pending re-reads first, then new DIDs
    /// (batched if this ECU supports it).
    fn next_work(&mut self) -> Vec<Work> {
        let mut out = Vec::new();
        while out.len() < self.chunk {
            if let Some(did) = self.pending.pop_front() {
                out.push(Work::Single(did));
                continue;
            }
            if self.batch == 1 {
                match self.next_did() {
                    Some(did) => out.push(Work::Single(did)),
                    None => break,
                }
            } else {
                let n = self.batch;
                let dids: Vec<u16> = std::iter::from_fn(|| self.next_did()).take(n).collect();
                if dids.is_empty() {
                    break;
                }
                out.push(Work::Batch(dids));
            }
        }
        out
    }

    fn finished(&self) -> bool {
        (self.cursor.is_none() && self.pending.is_empty())
            || self.consecutive_errors >= MAX_CONSECUTIVE_ERRORS
    }

    fn finish(mut self) -> EcuSweep {
        if self.cursor.is_some()
            || !self.pending.is_empty()
            || !self.gave_up.is_empty()
            || self.consecutive_errors >= MAX_CONSECUTIVE_ERRORS
        {
            self.result.complete = false;
            // Don't claim coverage of DIDs still waiting to be re-read or
            // that never answered.
            if let Some(&first) = self.pending.iter().chain(&self.gave_up).min() {
                self.result.last_did = self.result.last_did.min(first.saturating_sub(1));
            }
        }
        self.result.hits.sort_by_key(|h| h.did);
        self.result.restricted.sort_by_key(|r| r.did);
        self.result.elapsed_ms = self.started.elapsed().as_millis() as u64;
        self.result
    }

    /// Record the answer to a single-DID read.
    fn record_single(&mut self, did: u16, reply: &Reply, opts: &SweepOptions) -> bool {
        match reply {
            Reply::Positive(r) if r.len() >= 3 => {
                let data = &r[3..];
                let redacted = redaction_reason(self.result.address, did, data, opts);
                self.result.hits.push(DidHit {
                    did,
                    len: data.len(),
                    data: if redacted.is_some() {
                        None
                    } else {
                        Some(encode_hex(data))
                    },
                    redacted,
                });
                true
            }
            Reply::Negative(nrc) => {
                if is_restricted_nrc(*nrc) {
                    self.result
                        .restricted
                        .push(DidRestricted { did, nrc: *nrc });
                }
                false
            }
            _ => false,
        }
    }
}

/// NRC `requestOutOfRange`.
const NRC_OUT_OF_RANGE: u8 = 0x31;

fn rdbi_request(ecu: u16, dids: &[u16]) -> Request {
    let mut uds = vec![service::READ_DATA_BY_IDENTIFIER];
    for d in dids {
        uds.extend_from_slice(&d.to_be_bytes());
    }
    Request { ecu, uds }
}

/// DIDs tried as "known to exist" by [`check_batch_support`] (answered by
/// all 41 ECUs on a 2022 Polestar 2).
const CHECK_PRESENT: [u16; 2] = [0xF186, 0xEDA0];
/// DIDs tried as "known to be missing".
const CHECK_MISSING: [u16; 4] = [0x0000, 0x0001, 0x0002, 0x0003];

/// Decide per ECU whether batched discovery is safe: the ECU must answer a
/// batch of one existing and one missing DID (in both orders) with the
/// existing DID, and a batch of missing DIDs with `requestOutOfRange`. An
/// ECU that rejects a whole batch because one DID is missing would make
/// batched sweeps silently miss hits, so it gets single reads.
pub fn check_batch_support<B: Bus>(bus: &mut B, ecus: &[u16]) -> HashMap<u16, bool> {
    check_batch_support_with_timeout(bus, ecus, REQUEST_TIMEOUT)
}

fn check_batch_support_with_timeout<B: Bus>(
    bus: &mut B,
    ecus: &[u16],
    timeout: Duration,
) -> HashMap<u16, bool> {
    // Step 1: find one existing and two missing DIDs per ECU.
    let probe: Vec<u16> = CHECK_PRESENT
        .iter()
        .chain(&CHECK_MISSING)
        .copied()
        .collect();
    let reqs: Vec<Request> = ecus
        .iter()
        .flat_map(|&e| probe.iter().map(move |&d| rdbi_request(e, &[d])))
        .collect();
    let replies = exchange_with_timeout(
        bus,
        &reqs,
        ecus.len().clamp(1, crate::bus::SAFE_MAX_IN_FLIGHT),
        timeout,
    );
    let mut found: HashMap<u16, (Option<u16>, Vec<u16>)> = HashMap::new();
    for (req, reply) in reqs.iter().zip(&replies) {
        let did = u16::from_be_bytes([req.uds[1], req.uds[2]]);
        let entry = found.entry(req.ecu).or_insert((None, Vec::new()));
        match reply {
            Reply::Positive(_) if CHECK_PRESENT.contains(&did) && entry.0.is_none() => {
                entry.0 = Some(did)
            }
            Reply::Negative(NRC_OUT_OF_RANGE) if CHECK_MISSING.contains(&did) => entry.1.push(did),
            _ => {}
        }
    }

    // Step 2: the three test batches.
    let mut tests: Vec<(u16, Request)> = Vec::new();
    for (&ecu, (present, missing)) in &found {
        if let (Some(p), [m1, m2, ..]) = (present, missing.as_slice()) {
            tests.push((ecu, rdbi_request(ecu, &[*p, *m1])));
            tests.push((ecu, rdbi_request(ecu, &[*m1, *p])));
            tests.push((ecu, rdbi_request(ecu, &[*m1, *m2])));
        }
    }
    let reqs: Vec<Request> = tests.iter().map(|(_, r)| r.clone()).collect();
    let replies = exchange_with_timeout(
        bus,
        &reqs,
        ecus.len().clamp(1, crate::bus::SAFE_MAX_IN_FLIGHT),
        timeout,
    );

    let mut out: HashMap<u16, bool> = ecus.iter().map(|&e| (e, false)).collect();
    for (chunk, reqs) in replies.chunks(3).zip(tests.chunks(3)) {
        let ecu = reqs[0].0;
        let present = found[&ecu].0.unwrap();
        let echoes = |r: &Reply| matches!(r, Reply::Positive(b) if b.len() >= 3 && b[1..3] == present.to_be_bytes());
        let ok = chunk.len() == 3
            && echoes(&chunk[0])
            && echoes(&chunk[1])
            && chunk[2] == Reply::Negative(NRC_OUT_OF_RANGE);
        out.insert(ecu, ok);
    }
    out
}

/// Sweep several ECUs at once: one request in flight per ECU, up to
/// `max_parallel` ECUs at a time. Results match [`sweep_ecu`] (same
/// classification, redaction and consecutive-error cut-off).
///
/// `batch` gives a batch size per ECU (missing ECUs and 1 mean single
/// reads). Only use sizes > 1 for ECUs that passed
/// [`check_batch_support`]: a batch answered with `requestOutOfRange` is
/// taken as "none of these exist"; any other answer gets the batch's DIDs
/// re-read one by one, so hits always come from single reads.
///
/// `on_done` receives each ECU's result as soon as it finishes, so callers
/// can save incrementally. `progress` runs after every round; returning
/// [`Flow::Stop`] ends the sweep with the active ECUs marked incomplete.
/// Returns true if stopped early.
pub fn sweep_parallel<B, P, D>(
    bus: &mut B,
    plan: &[(u16, Vec<DidRange>)],
    opts: &SweepOptions,
    max_parallel: usize,
    batch: &HashMap<u16, usize>,
    progress: P,
    on_done: D,
) -> bool
where
    B: Bus,
    P: FnMut(&ParallelProgress) -> Flow,
    D: FnMut(EcuSweep),
{
    sweep_parallel_with_timeout(
        bus,
        plan,
        opts,
        max_parallel,
        batch,
        REQUEST_TIMEOUT,
        progress,
        on_done,
    )
}

#[allow(clippy::too_many_arguments)]
fn sweep_parallel_with_timeout<B, P, D>(
    bus: &mut B,
    plan: &[(u16, Vec<DidRange>)],
    opts: &SweepOptions,
    max_parallel: usize,
    batch: &HashMap<u16, usize>,
    timeout: Duration,
    mut progress: P,
    mut on_done: D,
) -> bool
where
    B: Bus,
    P: FnMut(&ParallelProgress) -> Flow,
    D: FnMut(EcuSweep),
{
    let total: u64 = plan
        .iter()
        .flat_map(|(_, r)| r)
        .map(|r| r.len() as u64)
        .sum();
    let mut queue = plan.iter();
    let mut active: Vec<ActiveEcu> = Vec::new();
    let (mut done, mut finished, mut hits) = (0u64, 0usize, 0usize);
    let mut late = LateReplies::default();

    loop {
        while active.len() < max_parallel.max(1) {
            match queue.next() {
                Some((ecu, ranges)) => {
                    let b = batch.get(ecu).copied().unwrap_or(1);
                    active.push(ActiveEcu::new(*ecu, ranges, b));
                }
                None => break,
            }
        }
        if active.is_empty() {
            return false;
        }

        // One round: a chunk of work per active ECU, all in flight together.
        let mut reqs = Vec::new();
        let mut owner: Vec<(usize, Work)> = Vec::new();
        for (ai, a) in active.iter_mut().enumerate() {
            for w in a.next_work() {
                let dids = match &w {
                    Work::Single(d) => vec![*d],
                    Work::Batch(ds) => ds.clone(),
                };
                reqs.push(rdbi_request(a.result.address, &dids));
                owner.push((ai, w));
            }
        }
        let replies = exchange_tracking_late(bus, &reqs, active.len(), timeout, &mut late);

        let mut round_errors = vec![false; active.len()];
        for ((ai, work), reply) in owner.into_iter().zip(&replies) {
            let a = &mut active[ai];
            if a.consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                // Given up on this ECU; keep unresolved DIDs pending so it
                // is reported incomplete.
                match work {
                    Work::Single(d) => a.pending.push_back(d),
                    Work::Batch(ds) => a.pending.extend(ds),
                }
                continue;
            }
            if matches!(reply, Reply::NoReply) {
                a.result.errors += 1;
                a.consecutive_errors += 1;
                round_errors[ai] = true;
                match work {
                    // Retry later (one by one for a batch); if the ECU has
                    // gone silent, these stay pending and it's reported
                    // incomplete.
                    // A single DID is retried once, then given up on.
                    Work::Single(d) if a.retried.insert(d) => a.pending.push_back(d),
                    Work::Single(d) => a.gave_up.push(d),
                    Work::Batch(ds) => a.pending.extend(ds),
                }
                continue;
            }
            a.consecutive_errors = 0;
            match work {
                Work::Single(did) => {
                    done += 1;
                    a.result.last_did = a.result.last_did.max(did);
                    if a.record_single(did, reply, opts) {
                        hits += 1;
                    }
                }
                Work::Batch(ds) => {
                    if *reply == Reply::Negative(NRC_OUT_OF_RANGE) {
                        done += ds.len() as u64;
                        a.result.last_did = a.result.last_did.max(*ds.last().unwrap());
                    } else {
                        // Something in there: resolve each DID singly.
                        a.pending.extend(ds);
                    }
                }
            }
        }
        // Grow rounds for ECUs that answered everything; shrink on errors.
        for (a, had_errors) in active.iter_mut().zip(round_errors) {
            a.chunk = if had_errors {
                MIN_CHUNK
            } else {
                (a.chunk * 2).min(MAX_CHUNK)
            };
        }

        let mut i = 0;
        while i < active.len() {
            if active[i].finished() {
                on_done(active.remove(i).finish());
                finished += 1;
            } else {
                i += 1;
            }
        }

        let p = ParallelProgress {
            active: active.iter().map(|a| a.result.name.clone()).collect(),
            finished,
            total_ecus: plan.len(),
            done,
            total,
            hits,
        };
        if progress(&p) == Flow::Stop {
            for a in active.drain(..) {
                let mut r = a.finish();
                r.complete = false;
                on_done(r);
            }
            return true;
        }
    }
}

/// UDS default diagnostic session.
pub const SESSION_DEFAULT: u8 = 0x01;
/// UDS extended diagnostic session.
pub const SESSION_EXTENDED: u8 = 0x03;

/// Switch `ecu` to a diagnostic session (`0x10`). Some DIDs only answer in
/// the extended session; the ECU falls back to the default session by
/// itself a few seconds after tester-present messages stop, but callers
/// should switch back explicitly when done.
pub fn set_session<B: Bus>(bus: &mut B, ecu: u16, session: u8) -> Result<(), String> {
    let req = Request {
        ecu,
        uds: vec![service::DIAGNOSTIC_SESSION_CONTROL, session],
    };
    match exchange_with_timeout(bus, &[req], 1, REQUEST_TIMEOUT).remove(0) {
        Reply::Positive(r) if r.get(1) == Some(&session) => Ok(()),
        Reply::Positive(_) => Err("unexpected session in the reply".to_string()),
        Reply::Negative(nrc) => Err(format!(
            "NRC 0x{nrc:02X} ({})",
            transport::uds::nrc_name(nrc)
        )),
        Reply::NoReply => Err("no reply".to_string()),
    }
}

/// Read the VIN from the CEM (or any ECU that answers `0xF190`), for
/// payload redaction. Returns `None` if no ECU answers.
pub fn read_vin<T: DiagnosticTransport>(t: &mut T, ecus: &[u16]) -> Option<String> {
    for &ecu in ecus {
        if let ReadOutcome::Hit(data) = read_did(t, ecu, 0xF190, &mut 0) {
            let vin: String = data
                .iter()
                .filter(|b| b.is_ascii_alphanumeric())
                .map(|&b| b as char)
                .collect();
            if vin.len() == 17 {
                return Some(vin);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Diff
// ---------------------------------------------------------------------------

/// How one DID differs between two sweeps.
#[derive(Debug, Clone, PartialEq)]
pub enum ChangeKind {
    /// Present in both with the same length; these byte offsets differ.
    Changed {
        /// Offsets (0-based) of the bytes that differ.
        offsets: Vec<usize>,
    },
    /// Present in both, but the payload length changed.
    LengthChanged,
    /// Answered only in the first sweep.
    OnlyInA,
    /// Answered only in the second sweep.
    OnlyInB,
}

/// One differing DID.
#[derive(Debug, Clone, PartialEq)]
pub struct DidChange {
    /// ECU address.
    pub ecu: u16,
    /// ECU short name.
    pub ecu_name: String,
    /// The DID.
    pub did: u16,
    /// What changed.
    pub kind: ChangeKind,
    /// Payload in the first sweep (`None` if absent or redacted).
    pub a: Option<Vec<u8>>,
    /// Payload in the second sweep (`None` if absent or redacted).
    pub b: Option<Vec<u8>>,
}

/// Summary of a diff, alongside the per-DID changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiffSummary {
    /// ECUs present in both sweeps.
    pub common_ecus: usize,
    /// DIDs that answered in both sweeps with identical bytes.
    pub unchanged: usize,
    /// DIDs that could not be compared because one side was redacted.
    pub redacted: usize,
}

/// Compare two sweeps. Only ECUs present in both are compared; DIDs outside
/// the range one sweep covered are not reported as missing.
pub fn diff(a: &SweepFile, b: &SweepFile) -> (Vec<DidChange>, DiffSummary) {
    let mut changes = Vec::new();
    let mut summary = DiffSummary::default();

    for ea in &a.ecus {
        let Some(eb) = b.ecus.iter().find(|e| e.address == ea.address) else {
            continue;
        };
        summary.common_ecus += 1;
        let covered_by = |e: &EcuSweep, did: u16| {
            e.ranges.iter().any(|r| (r.start..=r.end).contains(&did))
                && (e.complete || did <= e.last_did)
        };
        let map_a: BTreeMap<u16, &DidHit> = ea.hits.iter().map(|h| (h.did, h)).collect();
        let map_b: BTreeMap<u16, &DidHit> = eb.hits.iter().map(|h| (h.did, h)).collect();
        let mut dids: Vec<u16> = map_a.keys().chain(map_b.keys()).copied().collect();
        dids.sort_unstable();
        dids.dedup();

        for did in dids {
            let ha = map_a.get(&did);
            let hb = map_b.get(&did);
            let bytes_a = ha.and_then(|h| h.bytes());
            let bytes_b = hb.and_then(|h| h.bytes());
            let kind = match (ha, hb) {
                (Some(x), Some(y)) => {
                    if x.redacted.is_some() || y.redacted.is_some() {
                        summary.redacted += 1;
                        continue;
                    }
                    match (&bytes_a, &bytes_b) {
                        (Some(pa), Some(pb)) if pa.len() == pb.len() => {
                            let offsets: Vec<usize> =
                                (0..pa.len()).filter(|&i| pa[i] != pb[i]).collect();
                            if offsets.is_empty() {
                                summary.unchanged += 1;
                                continue;
                            }
                            ChangeKind::Changed { offsets }
                        }
                        _ => ChangeKind::LengthChanged,
                    }
                }
                (Some(_), None) if covered_by(eb, did) => ChangeKind::OnlyInA,
                (None, Some(_)) if covered_by(ea, did) => ChangeKind::OnlyInB,
                _ => continue,
            };
            changes.push(DidChange {
                ecu: ea.address,
                ecu_name: ea.name.clone(),
                did,
                kind,
                a: bytes_a,
                b: bytes_b,
            });
        }
    }
    (changes, summary)
}

// ---------------------------------------------------------------------------
// Hex helpers
// ---------------------------------------------------------------------------

/// Uppercase hex without separators.
pub fn encode_hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02X}")).collect()
}

/// Decode hex (whitespace allowed). `None` if malformed.
pub fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

/// Parse `0x1A01` / `1A01` as a u16.
pub fn parse_hex_u16(s: &str) -> Result<u16, String> {
    let t = s.trim();
    let t = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    u16::from_str_radix(t, 16).map_err(|e| format!("bad hex value '{s}': {e}"))
}

mod hex_u16 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &u16, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("0x{v:04X}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
        let s = String::deserialize(d)?;
        super::parse_hex_u16(&s).map_err(serde::de::Error::custom)
    }
}

mod hex_u8 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &u8, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("0x{v:02X}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
        let s = String::deserialize(d)?;
        let t = s.strip_prefix("0x").unwrap_or(&s);
        u8::from_str_radix(t, 16).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, VecDeque};
    use transport::Error;

    /// Fake ECU network: `(ecu, did) -> response`. Unknown DIDs get NRC 0x31.
    struct FakeCar {
        dids: HashMap<(u16, u16), Vec<u8>>,
        nrcs: HashMap<(u16, u16), u8>,
        /// ECUs that never answer (every recv times out).
        silent: Vec<u16>,
        /// Extra replies to deliver before the real one (simulates stale data).
        stale: VecDeque<(u16, Vec<u8>)>,
        pending: Option<(u16, Vec<u8>)>,
    }

    impl FakeCar {
        fn new() -> Self {
            FakeCar {
                dids: HashMap::new(),
                nrcs: HashMap::new(),
                silent: Vec::new(),
                stale: VecDeque::new(),
                pending: None,
            }
        }
    }

    impl DiagnosticTransport for FakeCar {
        fn send(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            let did = u16::from_be_bytes([uds[1], uds[2]]);
            if self.silent.contains(&target) {
                self.pending = None;
                return Ok(());
            }
            let resp = if let Some(data) = self.dids.get(&(target, did)) {
                let mut r = vec![0x62, uds[1], uds[2]];
                r.extend_from_slice(data);
                r
            } else {
                let nrc = self.nrcs.get(&(target, did)).copied().unwrap_or(0x31);
                vec![0x7F, 0x22, nrc]
            };
            self.pending = Some((target, resp));
            Ok(())
        }

        fn recv(&mut self) -> transport::Result<(u16, Vec<u8>)> {
            if let Some(s) = self.stale.pop_front() {
                return Ok(s);
            }
            self.pending.take().ok_or(Error::Timeout("no reply"))
        }
    }

    fn range(start: u16, end: u16) -> DidRange {
        DidRange { start, end }
    }

    #[test]
    fn records_hits_and_restricted() {
        let mut car = FakeCar::new();
        car.dids.insert((0x1635, 0x4803), vec![0x01, 0x90]);
        car.nrcs.insert((0x1635, 0x4805), 0x33);
        let s = sweep_ecu(
            &mut car,
            0x1635,
            &[range(0x4800, 0x480F)],
            &SweepOptions::default(),
            |_, _| Flow::Continue,
        );
        assert!(s.complete);
        assert_eq!(s.name, "BECM");
        assert_eq!(s.hits.len(), 1);
        assert_eq!(s.hits[0].did, 0x4803);
        assert_eq!(s.hits[0].data.as_deref(), Some("0190"));
        assert_eq!(
            s.restricted,
            vec![DidRestricted {
                did: 0x4805,
                nrc: 0x33
            }]
        );
        assert_eq!(s.last_did, 0x480F);
    }

    #[test]
    fn redacts_private_dids_and_vin_payloads() {
        let vin = "YSMXXXXXXXX000000";
        let mut car = FakeCar::new();
        car.dids.insert((0x1A01, 0xF190), vin.as_bytes().to_vec());
        let mut payload = vec![0x00, 0x01];
        payload.extend_from_slice(vin.as_bytes());
        car.dids.insert((0x1A01, 0xD100), payload);
        car.dids.insert((0x1A01, 0xD101), vec![0xAA]);

        let opts = SweepOptions {
            include_private: false,
            vin: read_vin(&mut car, &[0x1A01]),
        };
        assert_eq!(opts.vin.as_deref(), Some(vin));
        let s = sweep_ecu(
            &mut car,
            0x1A01,
            &[range(0xD100, 0xD101), range(0xF190, 0xF190)],
            &opts,
            |_, _| Flow::Continue,
        );
        let by_did: HashMap<u16, &DidHit> = s.hits.iter().map(|h| (h.did, h)).collect();
        assert_eq!(by_did[&0xD100].data, None);
        assert_eq!(by_did[&0xD100].redacted.as_deref(), Some("contains VIN"));
        assert_eq!(by_did[&0xD100].len, 19);
        assert_eq!(by_did[&0xF190].data, None);
        assert_eq!(by_did[&0xD101].data.as_deref(), Some("AA"));

        let keep = SweepOptions {
            include_private: true,
            vin: Some(vin.into()),
        };
        let s = sweep_ecu(&mut car, 0x1A01, &[range(0xF190, 0xF190)], &keep, |_, _| {
            Flow::Continue
        });
        assert!(s.hits[0].data.is_some());
    }

    #[test]
    fn spots_personal_data_by_pattern() {
        // Made-up values in the shapes seen on the TCAM.
        assert_eq!(
            looks_personal(b"89490200009999999999\0\0"),
            Some("looks like a SIM/eSIM number")
        );
        assert_eq!(
            looks_personal(b"262019999999999"),
            Some("looks like an IMSI/IMEI")
        );
        assert_eq!(
            looks_personal(b"\0\0+35800000000\0"),
            Some("looks like a phone number")
        );
        assert_eq!(
            looks_personal(b"lat1:12.3456 long1:65.4321"),
            Some("looks like coordinates")
        );
        assert_eq!(
            looks_personal(b"\"latitude\": -33.8688"),
            Some("looks like coordinates")
        );
        // Not personal: versions, timestamps, part numbers, short numbers.
        for ok in [
            &b"MODEM9x28_64.01.15_2025-09-11"[..],
            b"ts_start:1759163105719 ts_last:1795260160000",
            b"monotonic:14869852542242 system:1795260159025873517",
            b"324622173246221832423752",
            b"1234567890",
            b"lateral 12",
            b"2026-11-21T11:23:03.000Z",
        ] {
            assert_eq!(looks_personal(ok), None, "{}", String::from_utf8_lossy(ok));
        }
        // Binary data (cell voltages) isn't mistaken for text.
        assert_eq!(looks_personal(&[0x9B, 0x14, 0x9B, 0x09, 0x9B, 0x25]), None);
    }

    #[test]
    fn redaction_uses_patterns_for_unlisted_dids() {
        let opts = SweepOptions::default();
        assert!(redaction_reason(0x1A01, 0x1234, b"imei 352099999999999", &opts).is_some());
        assert!(redaction_reason(0x1A01, 0x1234, b"v10.16.12.12", &opts).is_none());
        let keep = SweepOptions {
            include_private: true,
            vin: None,
        };
        assert!(redaction_reason(0x1A01, 0x1234, b"imei 352099999999999", &keep).is_none());
        // 0xD903 is private on the IHU (connectivity log) but not the DIM (service counter).
        assert!(redaction_reason(0x1201, 0xD903, b"[]", &opts).is_some());
        assert!(redaction_reason(0x1801, 0xD903, &[0, 1, 2], &opts).is_none());
        assert_eq!(
            private_reason(0x1801, 0xF190),
            Some("VIN"),
            "global entries stay global"
        );
    }

    /// Fake ECU that accepts session changes except where refused.
    struct SessionBus {
        refuse: bool,
        session: u8,
        queue: Vec<(u16, Vec<u8>)>,
    }

    impl Bus for SessionBus {
        fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            let r = if self.refuse {
                vec![0x7F, 0x10, 0x22]
            } else {
                self.session = uds[1];
                vec![0x50, uds[1], 0x00, 0x32, 0x01, 0xF4]
            };
            self.queue.push((target, r));
            Ok(())
        }
        fn next_event(&mut self) -> transport::Result<crate::bus::BusEvent> {
            self.queue
                .pop()
                .map(|(source, data)| crate::bus::BusEvent::Message { source, data })
                .ok_or(Error::Timeout("fake"))
        }
    }

    #[test]
    fn switches_sessions_and_reports_refusals() {
        let mut bus = SessionBus {
            refuse: false,
            session: 1,
            queue: vec![],
        };
        assert_eq!(set_session(&mut bus, 0x1635, SESSION_EXTENDED), Ok(()));
        assert_eq!(bus.session, 3);
        assert_eq!(set_session(&mut bus, 0x1635, SESSION_DEFAULT), Ok(()));
        assert_eq!(bus.session, 1);
        let mut strict = SessionBus {
            refuse: true,
            session: 1,
            queue: vec![],
        };
        let err = set_session(&mut strict, 0x1635, SESSION_EXTENDED).unwrap_err();
        assert!(err.contains("0x22"), "{err}");
    }

    #[test]
    fn skips_stale_replies() {
        let mut car = FakeCar::new();
        car.dids.insert((0x1635, 0x4803), vec![0x42]);
        // A late positive reply for another DID, and one from another ECU.
        car.stale.push_back((0x1635, vec![0x62, 0x48, 0x02, 0x99]));
        car.stale.push_back((0x1A01, vec![0x62, 0x48, 0x03, 0x99]));
        let s = sweep_ecu(
            &mut car,
            0x1635,
            &[range(0x4803, 0x4803)],
            &SweepOptions::default(),
            |_, _| Flow::Continue,
        );
        assert_eq!(s.hits.len(), 1);
        assert_eq!(s.hits[0].data.as_deref(), Some("42"));
    }

    #[test]
    fn gives_up_on_silent_ecu() {
        let mut car = FakeCar::new();
        car.silent.push(0x1B61);
        let s = sweep_ecu(
            &mut car,
            0x1B61,
            &[DidRange::FULL],
            &SweepOptions::default(),
            |_, _| Flow::Continue,
        );
        assert!(!s.complete);
        assert_eq!(s.errors, MAX_CONSECUTIVE_ERRORS);
        assert_eq!(s.last_did, (MAX_CONSECUTIVE_ERRORS - 1) as u16);
    }

    #[test]
    fn progress_can_stop_the_sweep() {
        let mut car = FakeCar::new();
        let s = sweep_ecu(
            &mut car,
            0x1635,
            &[range(0, 100)],
            &SweepOptions::default(),
            |did, _| {
                if did == 10 {
                    Flow::Stop
                } else {
                    Flow::Continue
                }
            },
        );
        assert!(!s.complete);
        assert_eq!(s.last_did, 9);
    }

    fn file(label: &str, ecus: Vec<EcuSweep>) -> SweepFile {
        SweepFile {
            format: SWEEP_FORMAT_VERSION,
            tool_version: "test".into(),
            created_unix: 0,
            label: label.into(),
            notes: None,
            redacted: true,
            ecus,
        }
    }

    fn ecu(hits: &[(u16, &str)]) -> EcuSweep {
        EcuSweep {
            address: 0x1635,
            name: "BECM".into(),
            ranges: vec![range(0x4800, 0x48FF)],
            complete: true,
            last_did: 0x48FF,
            elapsed_ms: 0,
            hits: hits
                .iter()
                .map(|(did, hex)| DidHit {
                    did: *did,
                    len: hex.len() / 2,
                    data: Some((*hex).into()),
                    redacted: None,
                })
                .collect(),
            restricted: vec![],
            errors: 0,
            batch: None,
        }
    }

    #[test]
    fn diff_finds_changed_bytes_and_presence() {
        let a = file(
            "parked",
            vec![ecu(&[
                (0x4801, "0011"),
                (0x4802, "AABB"),
                (0x4803, "01"),
                (0x4804, "0102"),
            ])],
        );
        let b = file(
            "charging",
            vec![ecu(&[
                (0x4801, "0011"),
                (0x4802, "AACC"),
                (0x4804, "010203"),
                (0x4805, "FF"),
            ])],
        );
        let (changes, summary) = diff(&a, &b);
        assert_eq!(summary.common_ecus, 1);
        assert_eq!(summary.unchanged, 1);
        let kinds: Vec<(u16, ChangeKind)> = changes.into_iter().map(|c| (c.did, c.kind)).collect();
        assert_eq!(
            kinds,
            vec![
                (0x4802, ChangeKind::Changed { offsets: vec![1] }),
                (0x4803, ChangeKind::OnlyInA),
                (0x4804, ChangeKind::LengthChanged),
                (0x4805, ChangeKind::OnlyInB),
            ]
        );
    }

    #[test]
    fn diff_ignores_dids_outside_the_other_sweeps_coverage() {
        let a = file("a", vec![ecu(&[(0x4880, "01")])]);
        let mut short = ecu(&[]);
        short.complete = false;
        short.last_did = 0x4810; // interrupted before 0x4880
        let b = file("b", vec![short]);
        let (changes, _) = diff(&a, &b);
        assert!(changes.is_empty());
    }

    #[test]
    fn json_round_trip_uses_hex_strings() {
        let mut e = ecu(&[(0x4803, "0190")]);
        e.restricted.push(DidRestricted {
            did: 0x4805,
            nrc: 0x33,
        });
        let f = file("parked", vec![e]);
        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"address\":\"0x1635\""));
        assert!(json.contains("\"did\":\"0x4803\""));
        assert!(json.contains("\"nrc\":\"0x33\""));
        let back: SweepFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, f);
    }

    #[test]
    fn ranges_from_baseline_merges_consecutive_dids() {
        let mut e = ecu(&[
            (0x4801, "00"),
            (0x4802, "00"),
            (0x4803, "00"),
            (0x4810, "00"),
        ]);
        e.restricted.push(DidRestricted {
            did: 0x4804,
            nrc: 0x33,
        });
        let mut empty = ecu(&[]);
        empty.address = 0x1A01;
        let f = file("baseline", vec![e, empty]);
        assert_eq!(
            ranges_from(&f),
            vec![(0x1635, vec![range(0x4801, 0x4804), range(0x4810, 0x4810)])]
        );
    }

    /// Bus version of the fake car for the parallel sweep: answers from a
    /// table, NRC 0x31 otherwise, nothing for silent ECUs. Counts posts.
    struct FakeBusCar {
        car: FakeCar,
        queue: Vec<(u16, Vec<u8>)>,
        posts: std::collections::HashMap<u16, usize>,
        /// ECUs that reject a whole batch if any DID in it is missing.
        reject_mixed: Vec<u16>,
    }

    impl Bus for FakeBusCar {
        fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            *self.posts.entry(target).or_default() += 1;
            let dids: Vec<u16> = uds[1..]
                .chunks(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            if dids.len() == 1 {
                self.car.send(target, uds)?;
                if let Ok(reply) = self.car.recv() {
                    self.queue.push(reply);
                }
                return Ok(());
            }
            if self.car.silent.contains(&target) {
                return Ok(());
            }
            // Multi-DID: answer the DIDs that exist (ISO 14229-1), or reject
            // the whole batch if any is missing (a stricter ECU).
            let present: Vec<u16> = dids
                .iter()
                .copied()
                .filter(|d| self.car.dids.contains_key(&(target, *d)))
                .collect();
            let resp = if present.is_empty()
                || (self.reject_mixed.contains(&target) && present.len() < dids.len())
            {
                vec![0x7F, 0x22, 0x31]
            } else {
                let mut r = vec![0x62];
                for d in present {
                    r.extend_from_slice(&d.to_be_bytes());
                    r.extend_from_slice(&self.car.dids[&(target, d)]);
                }
                r
            };
            self.queue.push((target, resp));
            Ok(())
        }
        fn next_event(&mut self) -> transport::Result<crate::bus::BusEvent> {
            match self.queue.pop() {
                Some((source, data)) => Ok(crate::bus::BusEvent::Message { source, data }),
                None => {
                    std::thread::sleep(Duration::from_millis(1));
                    Err(Error::Timeout("fake"))
                }
            }
        }
    }

    fn bus_car() -> FakeBusCar {
        let mut car = FakeCar::new();
        car.dids.insert((0x1635, 0x4803), vec![0x01, 0x90]);
        car.dids.insert((0x1635, 0x48FF), vec![0x02]);
        car.nrcs.insert((0x1635, 0x4805), 0x33);
        car.dids.insert((0x1A01, 0x4025), vec![0x01, 0xDC]);
        car.dids
            .insert((0x1A01, 0xF190), b"YSMXXXXXXXX000000".to_vec());
        car.silent.push(0x1B61);
        // Every live ECU answers 0xF186 (active session), as on the car.
        for ecu in [0x1635, 0x1A01, 0x1637] {
            car.dids.insert((ecu, 0xF186), vec![0x01]);
        }
        FakeBusCar {
            car,
            queue: Vec::new(),
            posts: Default::default(),
            reject_mixed: vec![],
        }
    }

    #[test]
    fn an_ecu_silent_in_its_last_chunk_is_not_complete() {
        // Fewer DIDs than the error cut-off, all in the first chunk.
        let mut bus = bus_car();
        let plan = vec![(0x1B61, vec![range(0x4800, 0x4802)])];
        let mut out = Vec::new();
        sweep_parallel_with_timeout(
            &mut bus,
            &plan,
            &SweepOptions::default(),
            4,
            &HashMap::new(),
            Duration::from_millis(20),
            |_| Flow::Continue,
            |e| out.push(e),
        );
        assert!(!out[0].complete);
        assert!(out[0].last_did < 0x4800, "no DID claimed as covered");
        assert_eq!(bus.posts[&0x1B61], 6, "each DID retried once");
    }

    #[test]
    fn parallel_sweep_matches_sequential_results() {
        let plan = vec![
            (0x1635, vec![range(0x4800, 0x48FF)]),
            (0x1A01, vec![range(0x4000, 0x40FF), range(0xF190, 0xF190)]),
            (0x1B61, vec![DidRange::FULL]),
        ];
        let mut bus = bus_car();
        let mut done = Vec::new();
        let stopped = sweep_parallel_with_timeout(
            &mut bus,
            &plan,
            &SweepOptions::default(),
            8,
            &HashMap::new(),
            Duration::from_millis(5),
            |_| Flow::Continue,
            |e| done.push(e),
        );
        assert!(!stopped);
        assert_eq!(done.len(), 3);
        let by = |a: u16| done.iter().find(|e| e.address == a).unwrap();
        let becm = by(0x1635);
        assert!(becm.complete);
        assert_eq!(
            becm.hits.iter().map(|h| h.did).collect::<Vec<_>>(),
            vec![0x4803, 0x48FF]
        );
        assert_eq!(
            becm.restricted,
            vec![DidRestricted {
                did: 0x4805,
                nrc: 0x33
            }]
        );
        let cem = by(0x1A01);
        assert_eq!(cem.hits.len(), 2);
        assert_eq!(cem.hits[1].redacted.as_deref(), Some("VIN"));
        assert_eq!(cem.last_did, 0xF190);
        // The silent ECU is given up on after MAX_CONSECUTIVE_ERRORS, having
        // been sent only a small first chunk, not thousands of requests.
        let bms = by(0x1B61);
        assert!(!bms.complete);
        assert_eq!(bms.errors, MAX_CONSECUTIVE_ERRORS);
        assert!(bus.posts[&0x1B61] <= MIN_CHUNK + MAX_CONSECUTIVE_ERRORS as usize);
    }

    #[test]
    fn parallel_sweep_can_be_stopped() {
        let plan = vec![
            (0x1635, vec![DidRange::FULL]),
            (0x1A01, vec![DidRange::FULL]),
        ];
        let mut bus = bus_car();
        let mut done = Vec::new();
        let mut rounds = 0;
        let stopped = sweep_parallel_with_timeout(
            &mut bus,
            &plan,
            &SweepOptions::default(),
            8,
            &HashMap::new(),
            Duration::from_millis(5),
            |p| {
                rounds += 1;
                assert_eq!(p.total, 2 * 65536);
                if rounds == 3 {
                    Flow::Stop
                } else {
                    Flow::Continue
                }
            },
            |e| done.push(e),
        );
        assert!(stopped);
        assert_eq!(done.len(), 2);
        assert!(done.iter().all(|e| !e.complete));
        // Chunks grew 8 -> 16 -> 32 per ECU over three rounds.
        assert!(done.iter().all(|e| e.last_did == 8 + 16 + 32 - 1));
    }

    #[test]
    fn parallel_sweep_runs_at_most_max_parallel_at_once() {
        let plan: Vec<(u16, Vec<DidRange>)> = vec![
            (0x1635, vec![range(0, 20)]),
            (0x1A01, vec![range(0, 20)]),
            (0x1637, vec![range(0, 20)]),
        ];
        let mut bus = bus_car();
        let mut max_active = 0;
        sweep_parallel_with_timeout(
            &mut bus,
            &plan,
            &SweepOptions::default(),
            2,
            &HashMap::new(),
            Duration::from_millis(5),
            |p| {
                max_active = max_active.max(p.active.len());
                Flow::Continue
            },
            |_| {},
        );
        assert!(max_active <= 2);
    }

    #[test]
    fn batch_check_accepts_iso_ecus_and_rejects_strict_or_silent_ones() {
        let mut bus = bus_car();
        bus.reject_mixed.push(0x1A01);
        let ok = check_batch_support_with_timeout(
            &mut bus,
            &[0x1635, 0x1A01, 0x1B61],
            Duration::from_millis(5),
        );
        assert!(ok[&0x1635], "answers partial batches");
        assert!(!ok[&0x1A01], "rejects mixed batches: would hide hits");
        assert!(!ok[&0x1B61], "silent");
    }

    #[test]
    fn batched_sweep_finds_the_same_hits_with_fewer_requests() {
        let plan = vec![
            (0x1635, vec![range(0x4800, 0x48FF)]),
            (0x1A01, vec![range(0x4000, 0x40FF)]),
        ];
        let run = |batch: &HashMap<u16, usize>| {
            let mut bus = bus_car();
            let mut done = Vec::new();
            sweep_parallel_with_timeout(
                &mut bus,
                &plan,
                &SweepOptions::default(),
                8,
                batch,
                Duration::from_millis(5),
                |_| Flow::Continue,
                |e| done.push(e),
            );
            done.sort_by_key(|e| e.address);
            (done, bus.posts)
        };
        let (single, single_posts) = run(&HashMap::new());
        let batch: HashMap<u16, usize> = [(0x1635, 8), (0x1A01, 8)].into();
        let (batched, batched_posts) = run(&batch);
        for (a, b) in single.iter().zip(&batched) {
            assert_eq!(a.hits, b.hits, "{}", a.name);
            assert!(b.complete);
            assert_eq!(b.batch, Some(8));
        }
        // 256 DIDs: 32 batches + 8 re-reads for each batch that held a hit.
        assert_eq!(single_posts[&0x1635], 256);
        assert_eq!(batched_posts[&0x1635], 32 + 2 * 8);
        // Restricted DIDs are still found when they share a batch with a hit.
        assert_eq!(
            batched[0].restricted,
            vec![DidRestricted {
                did: 0x4805,
                nrc: 0x33
            }]
        );
    }

    #[test]
    fn parses_ranges() {
        assert_eq!(
            DidRange::parse("0x4000-0x4FFF").unwrap(),
            range(0x4000, 0x4FFF)
        );
        assert_eq!(DidRange::parse("f190").unwrap(), range(0xF190, 0xF190));
        assert!(DidRange::parse("0x5000-0x4000").is_err());
        assert_eq!(DidRange::FULL.len(), 65536);
    }

    // Hex with optional whitespace; odd length or non-hex digits are rejected.
    #[test]
    fn decodes_hex() {
        assert_eq!(decode_hex("0A ff\n10"), Some(vec![0x0A, 0xFF, 0x10]));
        assert_eq!(decode_hex(""), Some(vec![]));
        assert_eq!(
            decode_hex(&encode_hex(&[1, 2, 0xAB])),
            Some(vec![1, 2, 0xAB])
        );
        assert_eq!(decode_hex("ABC"), None);
        assert_eq!(decode_hex("zz"), None);
    }

    // With or without 0x/0X, surrounding spaces allowed; errors name the input.
    #[test]
    fn parses_hex_u16() {
        assert_eq!(parse_hex_u16("0x1A01"), Ok(0x1A01));
        assert_eq!(parse_hex_u16(" 0Xf190 "), Ok(0xF190));
        assert_eq!(parse_hex_u16("1a01"), Ok(0x1A01));
        assert!(parse_hex_u16("0x10000").is_err());
        assert!(parse_hex_u16("cem").unwrap_err().contains("'cem'"));
    }

    /// Eight ISO-behaving ECUs that all answer 0xF186, as on the car.
    fn eight_ecus() -> (crate::testbus::TestBus, Vec<u16>) {
        let ecus: Vec<u16> = (0..8).map(|i| 0x1600 + i).collect();
        let mut bus = crate::testbus::TestBus::new();
        for &e in &ecus {
            bus.dids.insert((e, 0xF186), vec![0x01]);
        }
        (bus, ecus)
    }

    // Public entry point: accepts ISO ECUs, asks only the check DIDs, stays within the cap.
    #[test]
    fn batch_check_asks_only_check_dids_within_the_cap() {
        let (mut bus, ecus) = eight_ecus();
        let ok = check_batch_support(&mut bus, &ecus);
        assert!(ecus.iter().all(|e| ok[e]), "{ok:?}");
        let allowed: Vec<u16> = CHECK_PRESENT
            .iter()
            .chain(&CHECK_MISSING)
            .copied()
            .collect();
        assert!(bus
            .asked()
            .iter()
            .all(|(e, d)| ecus.contains(e) && allowed.contains(d)));
        assert!(
            bus.max_in_flight <= crate::bus::SAFE_MAX_IN_FLIGHT,
            "{} in flight",
            bus.max_in_flight
        );
    }

    // Public entry point: finds the hits, asks only planned DIDs, stays within the cap.
    #[test]
    fn parallel_sweep_asks_only_planned_dids_within_the_cap() {
        let (mut bus, ecus) = eight_ecus();
        for &e in &ecus {
            bus.dids.insert((e, 0x4803), vec![0x01, 0x90]);
        }
        let plan: Vec<(u16, Vec<DidRange>)> = ecus
            .iter()
            .map(|&e| (e, vec![range(0x4800, 0x481F)]))
            .collect();
        let batch: HashMap<u16, usize> = [(ecus[0], 8)].into();
        let mut done = Vec::new();
        let stopped = sweep_parallel(
            &mut bus,
            &plan,
            &SweepOptions::default(),
            DEFAULT_PARALLEL,
            &batch,
            |_| Flow::Continue,
            |e| done.push(e),
        );
        assert!(!stopped);
        assert_eq!(done.len(), 8);
        for e in &done {
            assert!(e.complete, "{}", e.name);
            assert_eq!(
                e.hits.iter().map(|h| h.did).collect::<Vec<_>>(),
                vec![0x4803]
            );
        }
        assert!(bus
            .asked()
            .iter()
            .all(|(e, d)| ecus.contains(e) && (0x4800..=0x481F).contains(d)));
        assert!(
            bus.max_in_flight <= crate::bus::SAFE_MAX_IN_FLIGHT,
            "{} in flight",
            bus.max_in_flight
        );
    }
}
