//! Software identification for every ECU: part numbers and any readable
//! version strings.
//!
//! On a 2022 Polestar 2 (2026-11-21, 41 ECUs) every ECU reports its part
//! numbers through the composite DID `0xEDA0`; a few also report readable
//! version text in `0xF194`, `0xF195` and `0xF1F0..=0xF1FE` (e.g. TCAM
//! `"3.15.102.0"`, VCU1 `"VCU1_SWID0032.1.0_2.66.20_SDB7611"`). None of them
//! reports the car's release number ("5.0.10") in this range.
//!
//! Releases are identified by the set of software part numbers: comparing
//! two reads shows which ECUs an update changed. Serial numbers (in
//! `0xEDA0`) are kept in [`EcuSoftware::serial`](crate::ident::EcuSoftware::serial); screens and exports
//! should hide them unless the user asks, since they identify the car.

use crate::bus::Bus;
use crate::eda0::{self, PartNumber};
use crate::fastread::BatchReader;
use std::collections::HashMap;

/// Composite identification DID (part numbers + serial).
pub const IDENT_DID: u16 = 0xEDA0;
/// The ECU's own description, e.g. `"BCCM-B+ChargerCtrl"` (OBC).
pub const DESCRIPTION_DID: u16 = 0xF80A;

/// DIDs that may hold readable version text, with what ISO 14229-1 calls
/// them (the `0xF1F0` range is manufacturer-specific).
pub const VERSION_TEXT_DIDS: &[(u16, &str)] = &[
    (0xF194, "supplier software number"),
    (0xF195, "supplier software version"),
    (0xF1F0, "manufacturer 0xF1F0"),
    (0xF1F1, "manufacturer 0xF1F1"),
    (0xF1F2, "manufacturer 0xF1F2"),
    (0xF1F3, "manufacturer 0xF1F3"),
    (0xF1F4, "manufacturer 0xF1F4"),
    (0xF1FB, "manufacturer 0xF1FB"),
    (0xF1FC, "manufacturer 0xF1FC"),
    (0xF1FD, "manufacturer 0xF1FD"),
    (0xF1FE, "manufacturer 0xF1FE"),
];

/// Version DIDs read only on the ECU they were found on: `(ECU, DID, label)`.
/// They are never sent to other ECUs.
pub const ECU_VERSION_DIDS: &[(u16, u16, &str)] = &[
    (0x1A01, 0x4448, "software build"),      // CEM
    (0x1602, 0x4448, "software build"),      // VCU1
    (0x1602, 0xFD07, "manufacturer 0xFD07"), // VCU1
    (0x1634, 0xFD07, "manufacturer 0xFD07"), // OBC
    (0x1634, 0xFD08, "manufacturer 0xFD08"),
    (0x1634, 0xFD09, "manufacturer 0xFD09"),
    (0x1634, 0xFD16, "manufacturer 0xFD16"),
    (0x1201, 0xDA00, "software build"), // IHU
    (0x1201, 0xDA02, "Android build fingerprint"),
    (0x1201, 0xDA04, "security patch level"),
    (0x1021, 0xCF48, "modem firmware"), // TCAM
];

/// One readable version string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionText {
    /// The DID it came from.
    pub did: u16,
    /// What the DID is (see [`VERSION_TEXT_DIDS`]).
    pub label: &'static str,
    /// The text; several strings in one DID are joined with `" · "`.
    pub text: String,
}

/// Software identification of one ECU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcuSoftware {
    /// DoIP address.
    pub address: u16,
    /// Short name from the registry, or the hex address.
    pub name: String,
    /// The ECU's own description (`0xF80A`), e.g. `"HPCM-HybridPtCtrl"`.
    pub description: Option<String>,
    /// Diagnostic part number (`0xF120`).
    pub diag_part: Option<PartNumber>,
    /// Hardware part number (`0xF12A`).
    pub hw_part: Option<PartNumber>,
    /// Software part numbers (`0xF12E`).
    pub sw_parts: Vec<PartNumber>,
    /// ECU serial number (`0xF18C`, from `0xEDA0`). Identifies the car:
    /// show it only when the user asks.
    pub serial: Option<PartNumber>,
    /// Readable version strings, if the ECU has any.
    pub versions: Vec<VersionText>,
}

/// Pull readable text out of a DID payload: runs of at least 4 printable
/// ASCII characters, trimmed and joined with `" · "`. Short runs are
/// skipped because BCD part numbers often contain a few printable bytes,
/// and the payload is treated as text only if at least 90 % of its
/// meaningful bytes (not `00`, `FF` or space) are printable: real version
/// strings score 0.94-1.0, binary data that happens to contain a printable
/// run (e.g. BECM `0xFD09`, cell voltages) scores 0.2-0.4.
pub fn extract_text(data: &[u8]) -> Option<String> {
    let meaningful: Vec<u8> = data
        .iter()
        .copied()
        .filter(|b| !matches!(b, 0x00 | 0xFF | 0x20))
        .collect();
    let printable = meaningful
        .iter()
        .filter(|b| (0x21..0x7F).contains(*b))
        .count();
    if meaningful.is_empty() || printable * 10 < meaningful.len() * 9 {
        return None;
    }
    let mut runs = Vec::new();
    let mut cur = String::new();
    for &b in data.iter().chain(std::iter::once(&0u8)) {
        if (0x20..0x7F).contains(&b) {
            cur.push(b as char);
        } else {
            let t = cur.trim();
            if t.len() >= 4 {
                runs.push(t.to_string());
            }
            cur.clear();
        }
    }
    (!runs.is_empty()).then(|| runs.join(" · "))
}

/// DIDs read from one ECU: the identification block, the generic version
/// range, the ECU's own version DIDs, and the description where seen (OBC).
pub fn software_dids(ecu: u16) -> Vec<u16> {
    std::iter::once(IDENT_DID)
        .chain(VERSION_TEXT_DIDS.iter().map(|(d, _)| *d))
        .chain(
            ECU_VERSION_DIDS
                .iter()
                .filter(|(e, _, _)| *e == ecu)
                .map(|&(_, d, _)| d),
        )
        .chain((ecu == 0x1634).then_some(DESCRIPTION_DID))
        .collect()
}

/// Build one ECU's entry from the values read; `None` if it gave nothing.
fn assemble(address: u16, values: &HashMap<(u16, u16), Vec<u8>>) -> Option<EcuSoftware> {
    let ident = values
        .get(&(address, IDENT_DID))
        .and_then(|d| eda0::parse(d).ok());
    let mut versions: Vec<VersionText> = Vec::new();
    let own = ECU_VERSION_DIDS
        .iter()
        .filter(|(e, _, _)| *e == address)
        .map(|&(_, d, l)| (d, l));
    for (did, label) in VERSION_TEXT_DIDS.iter().copied().chain(own) {
        let Some(text) = values.get(&(address, did)).and_then(|d| extract_text(d)) else {
            continue;
        };
        // Some ECUs repeat the same text in several DIDs.
        if !versions.iter().any(|v| v.text == text) {
            versions.push(VersionText { did, label, text });
        }
    }
    let description = values
        .get(&(address, DESCRIPTION_DID))
        .and_then(|d| extract_text(d));
    if ident.is_none() && versions.is_empty() && description.is_none() {
        return None;
    }
    let ident = ident.unwrap_or_default();
    Some(EcuSoftware {
        address,
        name: crate::ecu::lookup(address)
            .map_or_else(|| format!("0x{address:04X}"), |e| e.short_name.to_string()),
        description,
        diag_part: ident.diagnum,
        hw_part: ident.hwnum,
        sw_parts: ident.swnums,
        serial: ident.sernum,
        versions,
    })
}

/// Read the software identification of `ecus` with batched reads (at most
/// [`crate::bus::SAFE_MAX_IN_FLIGHT`] outstanding). ECUs that answer
/// nothing are left out.
///
/// Prefer [`read_software_guarded`] on a real car: it reads one ECU at a
/// time and stops at the first sign of trouble.
pub fn read_software<B: Bus>(bus: &mut B, ecus: &[u16]) -> Vec<EcuSoftware> {
    let pairs = ecus
        .iter()
        .flat_map(|&e| software_dids(e).into_iter().map(move |d| (e, d)));
    let values = BatchReader::new(pairs).with_composites(false).read(bus);
    ecus.iter()
        .filter_map(|&address| assemble(address, &values))
        .collect()
}

/// Modules that must keep answering during a guarded read: the CEM (body
/// and power control, routes many ECUs) and the VGM (the DoIP gateway).
/// Checked with `0xF186` (active session), which every ECU answers.
pub const GUARD_MODULES: [(u16, &str); 2] = [(0x1A01, "CEM"), (0x1002, "VGM")];

/// DID used for the guard check.
pub const GUARD_DID: u16 = 0xF186;

/// Pause between requests in a guarded read.
pub const GUARDED_PAUSE: std::time::Duration = std::time::Duration::from_millis(25);

/// Why a guarded read stopped early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadAbort {
    /// A guard module stopped answering.
    GuardSilent {
        /// The module's short name.
        module: &'static str,
        /// The error seen.
        error: String,
    },
    /// An ECU didn't answer a request at all (a refusal would be fine).
    NoAnswer {
        /// The ECU.
        ecu: u16,
        /// The DID asked.
        did: u16,
        /// The error seen.
        error: String,
    },
}

impl std::fmt::Display for ReadAbort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadAbort::GuardSilent { module, error } => {
                write!(f, "{module} stopped answering ({error})")
            }
            ReadAbort::NoAnswer { ecu, did, error } => {
                let name = crate::ecu::lookup(*ecu)
                    .map_or_else(|| format!("0x{ecu:04X}"), |e| e.short_name.to_string());
                write!(f, "{name} didn't answer 0x{did:04X} ({error})")
            }
        }
    }
}

/// Result of a guarded read: what was read before any stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardedSoftware {
    /// ECUs read completely, in order.
    pub software: Vec<EcuSoftware>,
    /// ECUs finished (with or without data).
    pub ecus_done: usize,
    /// Why the read stopped early, if it did.
    pub aborted: Option<ReadAbort>,
}

/// Whether an error means "no answer" (stop) rather than a refusal (fine).
fn is_silence(e: &transport::Error) -> bool {
    !matches!(e, transport::Error::UdsNegative { .. })
}

/// Read software identification one request at a time, stopping at the
/// first sign of trouble.
///
/// Before each ECU, every [`GUARD_MODULES`] entry must answer [`GUARD_DID`];
/// any request that gets no answer at all (timeout, I/O, malformed reply)
/// stops the whole read. A negative response (the ECU doesn't have the DID)
/// is normal. Requests are spaced by [`GUARDED_PAUSE`]. `progress` gets
/// (ECUs done, total, ECU being read). The caller should drop the
/// connection after an abort so nothing else is sent.
pub fn read_software_guarded<T: transport::DiagnosticTransport>(
    transport: &mut T,
    ecus: &[u16],
    mut progress: impl FnMut(usize, usize, u16),
) -> GuardedSoftware {
    use transport::uds::read_data_by_identifier as rdbi;
    let mut values = HashMap::new();
    let mut out = GuardedSoftware {
        software: Vec::new(),
        ecus_done: 0,
        aborted: None,
    };
    for (i, &ecu) in ecus.iter().enumerate() {
        progress(i, ecus.len(), ecu);
        for &(module_ecu, module) in &GUARD_MODULES {
            if let Err(e) = rdbi(transport, module_ecu, GUARD_DID) {
                if is_silence(&e) {
                    out.aborted = Some(ReadAbort::GuardSilent {
                        module,
                        error: e.to_string(),
                    });
                    return out;
                }
            }
            std::thread::sleep(GUARDED_PAUSE);
        }
        for did in software_dids(ecu) {
            match rdbi(transport, ecu, did) {
                Ok(data) => {
                    values.insert((ecu, did), data);
                }
                Err(e) if is_silence(&e) => {
                    out.aborted = Some(ReadAbort::NoAnswer {
                        ecu,
                        did,
                        error: e.to_string(),
                    });
                    return out;
                }
                Err(_) => {}
            }
            std::thread::sleep(GUARDED_PAUSE);
        }
        if let Some(sw) = assemble(ecu, &values) {
            out.software.push(sw);
        }
        out.ecus_done = i + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::BusEvent;
    use std::collections::VecDeque;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn extracts_version_text() {
        // VCU1 0xF1F2 shape: NUL-separated strings with padding.
        let mut b = b"VCU1_SWID0032.1.0_2.66.20_SDB7611".to_vec();
        b.extend_from_slice(&[0, 0, 0]);
        b.extend_from_slice(b"M02_25W08D4\0PS2 AWD   \0\0");
        assert_eq!(
            extract_text(&b).as_deref(),
            Some("VCU1_SWID0032.1.0_2.66.20_SDB7611 · M02_25W08D4 · PS2 AWD")
        );
        // CEM 0xF1F0: "1.127" padded with spaces.
        assert_eq!(
            extract_text(b"1.127               ").as_deref(),
            Some("1.127")
        );
        // BCD part number with a stray printable byte or two: no text.
        assert_eq!(extract_text(&hex("3243151341410020")), None);
        // Binary data with an accidental printable run (like BECM 0xFD09).
        let mut bin = vec![0x14, 0x9B, 0x09, 0x9B, 0x25, 0x9B, 0x0E, 0x9B];
        bin.extend_from_slice(b"eCxS!");
        bin.extend_from_slice(&[0x9B, 0x2B, 0x9B, 0x16, 0x9A, 0xE9, 0x9B, 0x1A, 0x9A, 0xEA]);
        assert_eq!(extract_text(&bin), None);
        assert_eq!(extract_text(&[]), None);
    }

    /// Fake network: answers RDBI from a table, NRC 0x31 otherwise; records
    /// every (ECU, DID) asked.
    struct Fake(
        HashMap<(u16, u16), Vec<u8>>,
        Vec<(u16, Vec<u8>)>,
        Vec<(u16, u16)>,
    );

    impl Bus for Fake {
        fn post(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            let did = u16::from_be_bytes([uds[1], uds[2]]);
            self.2.push((target, did));
            let resp = match self.0.get(&(target, did)) {
                Some(d) => [&[0x62, uds[1], uds[2]][..], d].concat(),
                None => vec![0x7F, 0x22, 0x31],
            };
            self.1.push((target, resp));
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
    fn reads_parts_and_versions_per_ecu() {
        let mut net = HashMap::new();
        // CEM EDA0 from the eda0 module's test shape: diagnum + one swnum.
        net.insert(
            (0x1A01, IDENT_DID),
            [
                &hex("F120")[..],
                &hex("31665196205342"),
                &hex("F12E01"),
                &hex("32470405204141"),
                &hex("F18C12345678"),
            ]
            .concat(),
        );
        net.insert((0x1A01, 0xF1F0), b"1.127               ".to_vec());
        net.insert(
            (0x1A01, 0x4448),
            b"jenkins-ci_cem_lib_build-3712\0\0\0".to_vec(),
        );
        net.insert((0x1634, 0xF80A), b"BCCM-B+ChargerCtrl\0\0".to_vec());
        // Same text in two DIDs: shown once.
        net.insert(
            (0x1634, 0xFD07),
            b"7360, 2390, 404, 11b, 3.15.102.0".to_vec(),
        );
        net.insert(
            (0x1634, 0xF195),
            b"7360, 2390, 404, 11b, 3.15.102.0".to_vec(),
        );
        let mut bus = Fake(net, Vec::new(), Vec::new());
        let sw = read_software(&mut bus, &[0x1A01, 0x1634, 0x1BBC]);
        assert_eq!(sw.len(), 2, "silent ECU left out");
        let cem = &sw[0];
        assert_eq!(cem.name, "CEM");
        assert_eq!(cem.diag_part.as_ref().unwrap().display(), "000031665196 SB");
        assert_eq!(cem.sw_parts.len(), 1);
        assert_eq!(cem.serial.as_ref().unwrap().display(), "000012345678");
        assert_eq!(cem.versions[0].text, "1.127");
        assert_eq!(cem.versions[1].text, "jenkins-ci_cem_lib_build-3712");
        let obc = &sw[1];
        assert_eq!(obc.diag_part, None);
        assert_eq!(obc.description.as_deref(), Some("BCCM-B+ChargerCtrl"));
        assert_eq!(obc.versions.len(), 1, "duplicate text dropped");
        assert_eq!(obc.versions[0].label, "supplier software version");
        assert!(obc.versions[0].text.ends_with("3.15.102.0"));
        // ECU-specific DIDs went only to their own ECU.
        let asked = |e: u16, d: u16| bus.2.contains(&(e, d));
        assert!(asked(0x1A01, 0x4448) && asked(0x1634, 0xFD07) && asked(0x1634, 0xF80A));
        assert!(
            !asked(0x1A01, 0xDA00)
                && !asked(0x1BBC, 0xCF48)
                && !asked(0x1A01, 0xFD07)
                && !asked(0x1A01, 0xF80A)
        );
    }

    /// Fake sequential transport: answers from a table, NRC 0x31 for
    /// unknown DIDs, silence (timeout) for ECUs in `silent`.
    struct SeqFake {
        table: HashMap<(u16, u16), Vec<u8>>,
        silent: Vec<u16>,
        pending: VecDeque<(u16, Option<Vec<u8>>)>,
        asked: Vec<(u16, u16)>,
    }

    impl transport::DiagnosticTransport for SeqFake {
        fn send(&mut self, target: u16, uds: &[u8]) -> transport::Result<()> {
            let did = u16::from_be_bytes([uds[1], uds[2]]);
            self.asked.push((target, did));
            let resp = if self.silent.contains(&target) {
                None
            } else {
                Some(match self.table.get(&(target, did)) {
                    Some(d) => [&[0x62, uds[1], uds[2]][..], d].concat(),
                    None => vec![0x7F, 0x22, 0x31],
                })
            };
            self.pending.push_back((target, resp));
            Ok(())
        }
        fn recv(&mut self) -> transport::Result<(u16, Vec<u8>)> {
            match self.pending.pop_front() {
                Some((src, Some(r))) => Ok((src, r)),
                _ => Err(transport::Error::Timeout("fake")),
            }
        }
    }

    fn seq_fake() -> SeqFake {
        let mut table = HashMap::new();
        table.insert((0x1A01, 0xF186), vec![1]);
        table.insert((0x1002, 0xF186), vec![1]);
        table.insert((0x1A01, 0xF1F0), b"1.127               ".to_vec());
        table.insert(
            (0x1634, 0xF195),
            b"7360, 2390, 404, 11b, 3.15.102.0".to_vec(),
        );
        SeqFake {
            table,
            silent: Vec::new(),
            pending: VecDeque::new(),
            asked: Vec::new(),
        }
    }

    #[test]
    fn guarded_read_reads_one_at_a_time_and_checks_the_guards() {
        let mut t = seq_fake();
        let mut seen = Vec::new();
        let r = read_software_guarded(&mut t, &[0x1A01, 0x1634], |done, total, ecu| {
            seen.push((done, total, ecu))
        });
        assert_eq!(r.aborted, None);
        assert_eq!(r.ecus_done, 2);
        assert_eq!(r.software.len(), 2);
        assert_eq!(seen, [(0, 2, 0x1A01), (1, 2, 0x1634)]);
        // Guards checked before each ECU; ECU-specific DIDs only to their ECU.
        assert_eq!(
            t.asked
                .iter()
                .filter(|&&a| a == (0x1002, GUARD_DID))
                .count(),
            2
        );
        assert!(!t.asked.contains(&(0x1A01, 0xDA00)) && t.asked.contains(&(0x1634, 0xFD07)));
    }

    #[test]
    fn guarded_read_stops_when_a_guard_or_an_ecu_goes_silent() {
        let mut t = seq_fake();
        t.silent.push(0x1002);
        let r = read_software_guarded(&mut t, &[0x1A01, 0x1634], |_, _, _| {});
        assert!(matches!(
            r.aborted,
            Some(ReadAbort::GuardSilent { module: "VGM", .. })
        ));
        assert_eq!(r.ecus_done, 0);
        assert!(
            t.asked.iter().all(|(e, _)| *e != 0x1634),
            "nothing sent after the stop"
        );

        let mut t = seq_fake();
        t.silent.push(0x1634);
        let r = read_software_guarded(&mut t, &[0x1A01, 0x1634, 0x1201], |_, _, _| {});
        assert_eq!(r.ecus_done, 1);
        assert_eq!(r.software.len(), 1, "what was read before the stop is kept");
        assert!(matches!(
            r.aborted,
            Some(ReadAbort::NoAnswer {
                ecu: 0x1634,
                did: IDENT_DID,
                ..
            })
        ));
        assert!(r
            .aborted
            .unwrap()
            .to_string()
            .contains("OBC didn't answer 0xEDA0"));
        assert!(
            t.asked.iter().all(|(e, _)| *e != 0x1201),
            "next ECU never asked"
        );
    }

    // ECU-specific version DIDs go only to their own ECU.
    #[test]
    fn software_dids_add_only_the_ecus_own_version_dids() {
        let generic = 1 + VERSION_TEXT_DIDS.len();
        let cem = software_dids(0x1A01);
        assert_eq!(cem[0], IDENT_DID);
        assert_eq!(cem.len(), generic + 1);
        assert!(cem.contains(&0x4448));
        let obc = software_dids(0x1634);
        assert_eq!(
            obc.len(),
            generic + 4 + 1,
            "four version DIDs + description"
        );
        assert_eq!(obc.last(), Some(&DESCRIPTION_DID));
        let other = software_dids(0x1635); // BECM: nothing ECU-specific
        assert_eq!(other.len(), generic);
        assert!(
            !other.contains(&0x4448)
                && !other.contains(&0xFD07)
                && !other.contains(&DESCRIPTION_DID)
        );
    }
}
