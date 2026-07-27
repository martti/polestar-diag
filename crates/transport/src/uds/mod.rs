//! UDS (ISO 14229-1) service helpers on top of a [`DiagnosticTransport`].
//!
//! Only the four services we need for v1 read-only diagnostics:
//!
//! - `0x10` DiagnosticSessionControl
//! - `0x22` ReadDataByIdentifier
//! - `0x19` ReadDTCInformation
//! - `0x3E` TesterPresent
//!
//! Each helper sends the request via the transport, waits for the response
//! on the same transport, and returns a typed result or a typed UDS error.

pub mod nrc;

pub use nrc::{nrc_name, Nrc};

use crate::transport::DiagnosticTransport;
use crate::{Error, Result};

/// UDS service identifiers.
pub mod service {
    /// `0x10` — DiagnosticSessionControl
    pub const DIAGNOSTIC_SESSION_CONTROL: u8 = 0x10;
    /// `0x22` — ReadDataByIdentifier
    pub const READ_DATA_BY_IDENTIFIER: u8 = 0x22;
    /// `0x19` — ReadDTCInformation
    pub const READ_DTC_INFORMATION: u8 = 0x19;
    /// `0x3E` — TesterPresent
    pub const TESTER_PRESENT: u8 = 0x3E;
}

/// Standard UDS diagnostic session types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionType {
    /// `0x01` — default session (what the ECU is in at power-on).
    Default = 0x01,
    /// `0x02` — programming session.
    Programming = 0x02,
    /// `0x03` — extended diagnostic session. Most reads/writes happen here.
    Extended = 0x03,
}

/// Subfunctions of ReadDTCInformation (0x19) used by this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadDtcSubfunction {
    /// `0x02` — reportDTCByStatusMask. Returns all DTCs whose status byte
    /// has any bit in common with the supplied mask.
    ByStatusMask = 0x02,
    /// `0x04` — reportDTCSnapshotRecordByDTCNumber. Freeze-frame data for a
    /// specific DTC.
    SnapshotByDtcNumber = 0x04,
    /// `0x06` — reportDTCExtendedDataRecordByDTCNumber. Extended (per-DTC
    /// counters, environmental data, etc.) for a specific DTC.
    ExtendedDataByDtcNumber = 0x06,
}

/// Response from `diagnostic_session_control` — includes the timing
/// parameters the ECU reports for this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionParameters {
    /// Echoed session type byte.
    pub session: u8,
    /// P2-server-max: how long the ECU may take to respond before
    /// sending responsePending. Milliseconds.
    pub p2_server_max_ms: u16,
    /// P2*-server-max: extended timeout after responsePending. In tens
    /// of milliseconds per the ISO spec.
    pub p2_star_server_max_10ms: u16,
}

/// Change the active diagnostic session on the target ECU.
pub fn diagnostic_session_control<T: DiagnosticTransport>(
    transport: &mut T,
    target: u16,
    session: SessionType,
) -> Result<SessionParameters> {
    let request = [service::DIAGNOSTIC_SESSION_CONTROL, session as u8];
    transport.send(target, &request)?;
    let (_source, response) = transport.recv()?;
    let body = parse_response(service::DIAGNOSTIC_SESSION_CONTROL, &response)?;
    // Body: [session_echo, P2_hi, P2_lo, P2*_hi, P2*_lo]
    if body.len() < 5 {
        return Err(Error::Protocol("DiagnosticSessionControl response too short"));
    }
    Ok(SessionParameters {
        session: body[0],
        p2_server_max_ms: u16::from_be_bytes([body[1], body[2]]),
        p2_star_server_max_10ms: u16::from_be_bytes([body[3], body[4]]),
    })
}

/// Read a 16-bit DID and return its raw response bytes (everything after
/// the echoed DID in the positive response).
pub fn read_data_by_identifier<T: DiagnosticTransport>(
    transport: &mut T,
    target: u16,
    did: u16,
) -> Result<Vec<u8>> {
    let request = [
        service::READ_DATA_BY_IDENTIFIER,
        (did >> 8) as u8,
        (did & 0xFF) as u8,
    ];
    transport.send(target, &request)?;
    let (_source, response) = transport.recv()?;
    let body = parse_response(service::READ_DATA_BY_IDENTIFIER, &response)?;
    // Body: [did_hi, did_lo, ...data...]
    if body.len() < 2 {
        return Err(Error::Protocol("ReadDataByIdentifier response too short"));
    }
    let echoed_did = u16::from_be_bytes([body[0], body[1]]);
    if echoed_did != did {
        return Err(Error::Protocol("ReadDataByIdentifier echoed wrong DID"));
    }
    Ok(body[2..].to_vec())
}

/// A single DTC reported by ReadDTCInformation with its status byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtcReport {
    /// The 3-byte DTC code (see the `uds-dtc` crate for decoding).
    pub raw: [u8; 3],
    /// ISO 14229-1 Annex D status byte.
    pub status: u8,
}

/// Read all DTCs from `target` whose status matches `status_mask`.
///
/// `status_mask` of `0x20` (testFailedSinceLastClear) is the broad sweep;
/// `0x09` (testFailed | confirmed) narrows to "active now".
pub fn read_dtc_by_status_mask<T: DiagnosticTransport>(
    transport: &mut T,
    target: u16,
    status_mask: u8,
) -> Result<Vec<DtcReport>> {
    let request = [
        service::READ_DTC_INFORMATION,
        ReadDtcSubfunction::ByStatusMask as u8,
        status_mask,
    ];
    transport.send(target, &request)?;
    let (_source, response) = transport.recv()?;
    let body = parse_response(service::READ_DTC_INFORMATION, &response)?;
    // Body: [subfunction_echo, availability_mask, (dtc[3] + status[1]) * N]
    if body.len() < 2 {
        return Err(Error::Protocol("ReadDTCInformation response too short"));
    }
    let _availability_mask = body[1];
    let dtcs_bytes = &body[2..];
    if dtcs_bytes.len() % 4 != 0 {
        return Err(Error::Protocol(
            "ReadDTCInformation DTC list length not multiple of 4",
        ));
    }
    let dtcs = dtcs_bytes
        .chunks_exact(4)
        .map(|c| DtcReport {
            raw: [c[0], c[1], c[2]],
            status: c[3],
        })
        .collect();
    Ok(dtcs)
}

/// Read the snapshot (freeze-frame) record for a specific DTC.
///
/// Subfunction `0x04` — reportDTCSnapshotRecordByDTCNumber. The request
/// contains the 3-byte DTC and a snapshot record number (`0xFF` = all).
/// Returns the raw response body after the positive-response header.
///
/// The response format is manufacturer-specific: it typically contains
/// DID-tagged data captured at the time the DTC was set (odometer,
/// voltage, temperature, etc.). We return raw bytes here; decoding
/// is left to the caller.
pub fn read_dtc_snapshot<T: DiagnosticTransport>(
    transport: &mut T,
    target: u16,
    dtc: [u8; 3],
    record_number: u8,
) -> Result<Vec<u8>> {
    let request = [
        service::READ_DTC_INFORMATION,
        ReadDtcSubfunction::SnapshotByDtcNumber as u8,
        dtc[0],
        dtc[1],
        dtc[2],
        record_number,
    ];
    transport.send(target, &request)?;
    let (_source, response) = transport.recv()?;
    let body = parse_response(service::READ_DTC_INFORMATION, &response)?;
    Ok(body.to_vec())
}

/// Read the extended data record for a specific DTC.
///
/// Subfunction `0x06` — reportDTCExtendedDataRecordByDTCNumber. The request
/// contains the 3-byte DTC and an extended data record number (`0xFF` = all).
/// Returns the raw response body after the positive-response header.
///
/// Extended data typically includes occurrence counter, aging counter,
/// time since last clear, etc. Format is manufacturer-specific.
pub fn read_dtc_extended_data<T: DiagnosticTransport>(
    transport: &mut T,
    target: u16,
    dtc: [u8; 3],
    record_number: u8,
) -> Result<Vec<u8>> {
    let request = [
        service::READ_DTC_INFORMATION,
        ReadDtcSubfunction::ExtendedDataByDtcNumber as u8,
        dtc[0],
        dtc[1],
        dtc[2],
        record_number,
    ];
    transport.send(target, &request)?;
    let (_source, response) = transport.recv()?;
    let body = parse_response(service::READ_DTC_INFORMATION, &response)?;
    Ok(body.to_vec())
}

/// Send a raw UDS request and return the response payload.
///
/// Useful for probing service support — send a minimal request and check
/// whether the ECU returns a positive response or a typed NRC error.
pub fn raw_request<T: DiagnosticTransport>(
    transport: &mut T,
    target: u16,
    request: &[u8],
) -> Result<Vec<u8>> {
    transport.send(target, request)?;
    let (_source, response) = transport.recv()?;
    if response.is_empty() {
        return Err(Error::Protocol("empty response"));
    }
    if response[0] == 0x7F && response.len() >= 3 {
        return Err(Error::UdsNegative {
            service: response[1],
            nrc: response[2],
        });
    }
    Ok(response)
}

/// Send TesterPresent (0x3E) with suppress-positive-response (subfunction
/// 0x80) and expect no response.
pub fn tester_present_broadcast<T: DiagnosticTransport>(transport: &mut T) -> Result<()> {
    // Functional broadcast: target 0x1FFF, no response expected.
    // The transport's `send` consumes the ack only — there's no recv
    // to follow up with since 0x80 suppresses the response.
    transport.send(0x1FFF, &[service::TESTER_PRESENT, 0x80])
}

/// Parse a UDS response, returning Ok with the response data (after the
/// service ID byte) or a typed UdsNegative error.
///
/// The first byte distinguishes positive responses (request SID + 0x40)
/// from negative responses (0x7F followed by request SID and NRC).
pub fn parse_response(request_sid: u8, response: &[u8]) -> Result<&[u8]> {
    match response {
        [] => Err(Error::Protocol("empty UDS response")),
        [0x7F, sid, nrc, ..] if *sid == request_sid => Err(Error::UdsNegative {
            service: *sid,
            nrc: *nrc,
        }),
        [first, rest @ ..] if *first == request_sid | 0x40 => Ok(rest),
        _ => Err(Error::Protocol("UDS response doesn't match request SID")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_positive_rdbi_response() {
        let resp = [0x62, 0xF1, 0x90, 0x41, 0x42, 0x43];
        let data = parse_response(0x22, &resp).unwrap();
        assert_eq!(data, &[0xF1, 0x90, 0x41, 0x42, 0x43]);
    }

    #[test]
    fn parses_negative_response_to_typed_error() {
        let resp = [0x7F, 0x22, 0x31];
        let err = parse_response(0x22, &resp).unwrap_err();
        match err {
            Error::UdsNegative { service, nrc } => {
                assert_eq!(service, 0x22);
                assert_eq!(nrc, 0x31);
            }
            other => panic!("expected UdsNegative, got {:?}", other),
        }
    }

    #[test]
    fn parses_positive_read_dtc_response_header() {
        let resp = [0x59, 0x02, 0xFF, 0x97, 0x1D, 0x57, 0x2F];
        let data = parse_response(0x19, &resp).unwrap();
        assert_eq!(data, &[0x02, 0xFF, 0x97, 0x1D, 0x57, 0x2F]);
    }

    #[test]
    fn parses_real_bms_negative_response_fixture() {
        use crate::doip::{fixtures::BMS_DTC_NEGATIVE_RESPONSE, Message, Payload};

        let msg = Message::parse(BMS_DTC_NEGATIVE_RESPONSE).unwrap();
        let diag = match msg.payload {
            Payload::DiagnosticMessage(d) => d,
            _ => panic!("expected DiagnosticMessage"),
        };
        assert_eq!(diag.source_address, 0x1B61);
        assert_eq!(diag.target_address, 0x0E80);

        let err = parse_response(0x19, &diag.user_data).unwrap_err();
        match err {
            crate::Error::UdsNegative { service, nrc } => {
                assert_eq!(service, 0x19);
                assert_eq!(nrc, Nrc::SERVICE_NOT_SUPPORTED);
            }
            other => panic!("expected UdsNegative, got {:?}", other),
        }
    }

    #[test]
    fn parses_real_cem_eda0_response_fixture() {
        use crate::doip::{fixtures::CEM_EDA0_RESPONSE, Message, Payload};

        let msg = Message::parse(CEM_EDA0_RESPONSE).unwrap();
        let diag = match msg.payload {
            Payload::DiagnosticMessage(d) => d,
            _ => panic!("expected DiagnosticMessage"),
        };
        assert_eq!(diag.source_address, 0x1A01);
        assert_eq!(diag.target_address, 0x0E80);

        let data = parse_response(0x22, &diag.user_data).unwrap();
        assert_eq!(data[0], 0xED);
        assert_eq!(data[1], 0xA0);
        assert_eq!(data.len(), 2 + 71);
        assert_eq!(&data[2..4], &[0xF1, 0x20]);
    }
}
