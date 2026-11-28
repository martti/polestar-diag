//! Probe which ECUs from the platform registry are actually present
//! on the connected vehicle.
//!
//! DoIP discovery only finds the gateway entity, not the modules behind
//! it. To enumerate modules, we ask each address in [`crate::ecu::ECUS`]
//! whether it responds to a low-impact `ReadDataByIdentifier` request
//! for the composite identification DID `0xEDA0`.
//!
//! `0xEDA0` returns a packed structure containing the diagnostic part
//! number, hardware part number, software part numbers, and serial in
//! a single round-trip. Absent ECUs respond with `serviceNotSupported`
//! (NRC 0x11), `requestOutOfRange` (NRC 0x31), or simply don't answer.
//!
//! Verified against pcap captures: 42 of 43 registered ECUs returned
//! valid `0xEDA0` responses; one (PAKM, the Phone-As-Key Module)
//! returned a negative response — marked PAKM=missing on the
//! seed car.

use transport::uds::{read_data_by_identifier, service};
use transport::{DiagnosticTransport, Error};

use crate::ecu::{EcuInfo, ECUS};
use crate::eda0::{self, EcuIdentification};

/// One result from probing a single ECU address.
#[derive(Debug, Clone)]
pub struct EcuProbeResult {
    /// The registry entry that was probed.
    pub ecu: &'static EcuInfo,
    /// Whether the ECU responded to `0x22 0xEDA0` with a positive
    /// response. False if it returned a negative response or the
    /// transport reported no reply.
    pub present: bool,
    /// Parsed identification data if `present` is true and the
    /// response decoded cleanly. May be `None` even when present if the
    /// ECU returns a non-standard `0xEDA0` layout (rare).
    pub identification: Option<EcuIdentification>,
    /// Raw response bytes (after the echoed DID), useful for further
    /// processing or when the standard parser fails. `None` for absent ECUs.
    pub raw_response: Option<Vec<u8>>,
    /// If the probe failed, the reason. Useful for distinguishing
    /// "ECU said no" from "ECU didn't answer".
    pub failure: Option<ProbeFailure>,
}

/// Why a probe didn't return a serial number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFailure {
    /// The ECU returned NRC 0x11 (serviceNotSupported), 0x31
    /// (requestOutOfRange), or 0x7F (serviceNotSupportedInActiveSession).
    /// These are the typical "this address isn't populated" responses.
    NotSupported {
        /// The exact NRC byte returned by the ECU.
        nrc: u8,
    },
    /// The ECU returned some other negative response code — e.g.
    /// security access required (`0x33`). The ECU is present but
    /// won't answer this query without further setup.
    OtherNegative {
        /// The exact NRC byte returned by the ECU.
        nrc: u8,
    },
    /// The transport reported no response. Includes timeout, malformed
    /// frame, gateway refusal, etc.
    NoResponse,
}

/// Probe every ECU in the platform registry. Returns one result per
/// entry, in registry order, regardless of whether the ECU responded.
///
/// Probing is sequential; the function takes ~50ms per address typically,
/// so a full 43-ECU sweep takes ~2 seconds on a real car. For applications
/// that want progress feedback, use [`probe_each`] with a callback.
pub fn probe_all<T: DiagnosticTransport>(transport: &mut T) -> Vec<EcuProbeResult> {
    let mut results = Vec::with_capacity(ECUS.len());
    probe_each(transport, |result| results.push(result));
    results
}

/// Addresses of the ECUs that answer, found one at a time.
///
/// Use this list, not the whole registry, for reads that query many ECUs:
/// asking absent addresses only adds timeouts and load on the gateway (see
/// [`crate::bus::SAFE_MAX_IN_FLIGHT`]).
pub fn present_addresses<T: DiagnosticTransport>(transport: &mut T) -> Vec<u16> {
    probe_all(transport)
        .into_iter()
        .filter(|r| r.present)
        .map(|r| r.ecu.address)
        .collect()
}

/// Probe every ECU, calling `on_result` with each result as it arrives.
///
/// The callback is invoked once per address in registry order. Useful
/// for showing progress in a CLI or GUI without buffering everything.
pub fn probe_each<T, F>(transport: &mut T, mut on_result: F)
where
    T: DiagnosticTransport,
    F: FnMut(EcuProbeResult),
{
    /// Composite identification DID — every ECU we've seen supports it.
    const COMPOSITE_ID_DID: u16 = 0xEDA0;

    for ecu in ECUS {
        let result = probe_one(transport, ecu, COMPOSITE_ID_DID);
        on_result(result);
    }
}

fn probe_one<T: DiagnosticTransport>(
    transport: &mut T,
    ecu: &'static EcuInfo,
    did: u16,
) -> EcuProbeResult {
    match read_data_by_identifier(transport, ecu.address, did) {
        Ok(raw) => {
            let identification = eda0::parse(&raw).ok();
            EcuProbeResult {
                ecu,
                present: true,
                identification,
                raw_response: Some(raw),
                failure: None,
            }
        }
        Err(Error::UdsNegative { service, nrc }) if service == service::READ_DATA_BY_IDENTIFIER => {
            let failure = match nrc {
                // Typical "this ECU isn't here" / "doesn't speak UDS" responses
                0x11 | 0x31 | 0x7F => ProbeFailure::NotSupported { nrc },
                other => ProbeFailure::OtherNegative { nrc: other },
            };
            EcuProbeResult {
                ecu,
                present: false,
                identification: None,
                raw_response: None,
                failure: Some(failure),
            }
        }
        Err(_) => EcuProbeResult {
            ecu,
            present: false,
            identification: None,
            raw_response: None,
            failure: Some(ProbeFailure::NoResponse),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use transport::mock::{Corpus, MockTransport};

    /// Build a one-entry corpus where the request is an EDA0 query to
    /// `target` and the response carries the given payload after a
    /// positive RDBI envelope.
    fn corpus_with_eda0_response(target: u16, payload: &[u8]) -> Corpus {
        let mut blob = Vec::new();
        let request = build_request(target, &[0x22, 0xED, 0xA0]);
        let mut resp_payload = vec![0x62, 0xED, 0xA0];
        resp_payload.extend_from_slice(payload);
        let response = build_response(target, &resp_payload);
        blob.extend_from_slice(&(request.len() as u16).to_le_bytes());
        blob.extend_from_slice(&(response.len() as u16).to_le_bytes());
        blob.extend_from_slice(&request);
        blob.extend_from_slice(&response);
        Corpus::from_bytes(&blob).unwrap()
    }

    /// Build a one-entry corpus where the response is a UDS negative.
    fn corpus_with_negative_response(target: u16, nrc: u8) -> Corpus {
        let mut blob = Vec::new();
        let request = build_request(target, &[0x22, 0xED, 0xA0]);
        let response = build_response(target, &[0x7F, 0x22, nrc]);
        blob.extend_from_slice(&(request.len() as u16).to_le_bytes());
        blob.extend_from_slice(&(response.len() as u16).to_le_bytes());
        blob.extend_from_slice(&request);
        blob.extend_from_slice(&response);
        Corpus::from_bytes(&blob).unwrap()
    }

    fn build_request(target: u16, uds: &[u8]) -> Vec<u8> {
        build_frame(0x0E80, target, uds)
    }

    fn build_response(source: u16, uds: &[u8]) -> Vec<u8> {
        build_frame(source, 0x0E80, uds)
    }

    fn build_frame(source: u16, target: u16, uds: &[u8]) -> Vec<u8> {
        let payload_len = 4 + uds.len() as u32;
        let mut out = Vec::with_capacity(8 + payload_len as usize);
        out.extend_from_slice(&[0x02, 0xFD, 0x80, 0x01]);
        out.extend_from_slice(&payload_len.to_be_bytes());
        out.extend_from_slice(&source.to_be_bytes());
        out.extend_from_slice(&target.to_be_bytes());
        out.extend_from_slice(uds);
        out
    }

    #[test]
    fn present_ecu_returns_eda0_payload() {
        // Build a minimal 0xEDA0 response: a single F1 20 sub-DID record
        // with 6 bytes of part number data. This is a real-shaped record
        // even if the contents are zeros.
        let eda0_payload = b"\xF1\x20\x00\x00\x00\x00\x00\x00\x20\x41\x41";
        let corpus = corpus_with_eda0_response(0x1A01, eda0_payload);
        let mut mock = MockTransport::new(corpus);

        let cem = crate::ecu::lookup(0x1A01).unwrap();
        let result = probe_one(&mut mock, cem, 0xEDA0);
        assert!(result.present);
        assert_eq!(result.raw_response.as_deref(), Some(&eda0_payload[..]));
        assert_eq!(result.ecu.short_name, "CEM");
        // The identification may or may not parse depending on whether
        // the eda0 parser likes the synthetic data; we don't require it.
    }

    #[test]
    fn present_addresses_lists_only_ecus_that_answer() {
        let corpus =
            corpus_with_eda0_response(0x1A01, b"\xF1\x20\x00\x00\x00\x00\x00\x00\x20\x41\x41");
        let mut mock = MockTransport::new(corpus);
        assert_eq!(present_addresses(&mut mock), vec![0x1A01]);
    }

    #[test]
    fn ecu_returning_nrc_11_is_classified_not_supported() {
        let corpus = corpus_with_negative_response(0x1B61, 0x11);
        let mut mock = MockTransport::new(corpus);

        let bms = crate::ecu::lookup(0x1B61).unwrap();
        let result = probe_one(&mut mock, bms, 0xEDA0);
        assert!(!result.present);
        assert_eq!(
            result.failure,
            Some(ProbeFailure::NotSupported { nrc: 0x11 })
        );
    }

    #[test]
    fn ecu_returning_security_access_denied_is_other_negative() {
        let corpus = corpus_with_negative_response(0x1002, 0x33);
        let mut mock = MockTransport::new(corpus);

        let vgm = crate::ecu::lookup(0x1002).unwrap();
        let result = probe_one(&mut mock, vgm, 0xEDA0);
        assert!(!result.present);
        assert_eq!(
            result.failure,
            Some(ProbeFailure::OtherNegative { nrc: 0x33 })
        );
    }

    #[test]
    fn missing_corpus_entry_classified_as_no_response() {
        // Empty corpus — any request will fail to find a match.
        let corpus = Corpus::from_bytes(&[]).unwrap();
        let mut mock = MockTransport::new(corpus);

        let cem = crate::ecu::lookup(0x1A01).unwrap();
        let result = probe_one(&mut mock, cem, 0xEDA0);
        assert!(!result.present);
        assert_eq!(result.failure, Some(ProbeFailure::NoResponse));
    }

    // probe_all over the replay mock: one result per registry entry, in order,
    // classified as present / not supported / no response.
    #[test]
    fn probe_all_classifies_every_registry_entry() {
        let mut blob = Vec::new();
        for (target, resp) in [
            (
                0x1A01u16,
                b"\x62\xED\xA0\xF1\x20\x00\x00\x00\x00\x00\x00\x20\x41\x41".to_vec(),
            ),
            (0x1B61, vec![0x7F, 0x22, 0x11]),
        ] {
            let (req, resp) = (
                build_request(target, &[0x22, 0xED, 0xA0]),
                build_response(target, &resp),
            );
            blob.extend_from_slice(&(req.len() as u16).to_le_bytes());
            blob.extend_from_slice(&(resp.len() as u16).to_le_bytes());
            blob.extend_from_slice(&req);
            blob.extend_from_slice(&resp);
        }
        let mut mock = MockTransport::new(Corpus::from_bytes(&blob).unwrap());
        let results = probe_all(&mut mock);
        assert_eq!(
            results.iter().map(|r| r.ecu.address).collect::<Vec<_>>(),
            crate::ecu::addresses().collect::<Vec<_>>()
        );
        let by = |a: u16| results.iter().find(|r| r.ecu.address == a).unwrap();
        assert!(by(0x1A01).present);
        assert_eq!(
            by(0x1B61).failure,
            Some(ProbeFailure::NotSupported { nrc: 0x11 })
        );
        assert_eq!(results.iter().filter(|r| r.present).count(), 1);
        assert!(results
            .iter()
            .filter(|r| r.ecu.address != 0x1A01 && r.ecu.address != 0x1B61)
            .all(|r| r.failure == Some(ProbeFailure::NoResponse)));
    }

    // probe_all sends only 0x22 0xEDA0, once per registry ECU, one at a time.
    #[test]
    fn probe_all_asks_only_eda0_one_ecu_at_a_time() {
        let mut bus = crate::testbus::TestBus::new().with(
            0x1A01,
            0xEDA0,
            [0xF1, 0x20, 0, 0, 0, 0, 0, 0, 0x20, 0x41, 0x41],
        );
        let results = probe_all(&mut bus);
        assert_eq!(results.iter().filter(|r| r.present).count(), 1);
        let expected: Vec<(u16, Vec<u16>)> =
            crate::ecu::addresses().map(|a| (a, vec![0xEDA0])).collect();
        assert_eq!(bus.requests, expected);
        assert_eq!(bus.max_in_flight, 1);
    }
}
