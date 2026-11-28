//! ISO 13400-2 (DoIP) message encoding and decoding.
//!
//! This module is the wire-format layer. It defines the 8-byte header and
//! the six payload types we observe on a Polestar 2, plus encode/decode for
//! each. The entire module is pure logic with no I/O, fully testable
//! against captured byte sequences from a pcap.

mod header;
mod payload;

pub mod fixtures;

pub use header::{Header, ProtocolVersion};
pub use payload::{
    DiagnosticAck, DiagnosticMessage, PayloadType, RoutingActivationRequest,
    RoutingActivationResponse, VehicleAnnouncement,
};

/// Length of the DoIP header in bytes.
pub const HEADER_LEN: usize = 8;

/// A complete DoIP message: header plus typed payload.
///
/// Construct via [`Message::parse`] from a byte slice, or via one of the
/// payload-specific constructors and then call [`Message::encode`] to
/// serialise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The fixed 8-byte header.
    pub header: Header,
    /// The decoded payload, if recognised.
    pub payload: Payload,
}

/// Decoded payload variants, one per [`PayloadType`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    /// 0x0001: Tester asks "any vehicles, identify yourselves". Empty body.
    VehicleIdentificationRequest,
    /// 0x0004: Vehicle announces itself with VIN, logical address, EID, GID.
    VehicleAnnouncement(VehicleAnnouncement),
    /// 0x0005: Tester requests routing activation.
    RoutingActivationRequest(RoutingActivationRequest),
    /// 0x0006: Entity responds to routing activation.
    RoutingActivationResponse(RoutingActivationResponse),
    /// 0x8001: Diagnostic message (UDS bytes wrapped with source/target).
    DiagnosticMessage(DiagnosticMessage),
    /// 0x8002: Positive acknowledgement of a previously sent 0x8001.
    DiagnosticMessageAck(DiagnosticAck),
    /// Any payload type we haven't modelled. Bytes preserved for inspection.
    Other {
        /// The 16-bit payload type number.
        payload_type: u16,
        /// Raw payload bytes (everything after the header).
        bytes: Vec<u8>,
    },
}

impl Message {
    /// Parse a complete DoIP message from a byte buffer.
    ///
    /// Returns an error if the buffer is shorter than the declared payload
    /// length, if the protocol version is malformed, or if the typed payload
    /// fails to parse.
    pub fn parse(buf: &[u8]) -> crate::Result<Self> {
        if buf.len() < HEADER_LEN {
            return Err(crate::Error::Doip("buffer shorter than header"));
        }
        let header = Header::parse(&buf[..HEADER_LEN])?;
        let expected_len = HEADER_LEN + header.payload_length as usize;
        if buf.len() < expected_len {
            return Err(crate::Error::Doip("buffer shorter than declared length"));
        }
        let payload_bytes = &buf[HEADER_LEN..expected_len];
        let payload = match header.payload_type {
            PayloadType::VEHICLE_IDENTIFICATION_REQUEST => Payload::VehicleIdentificationRequest,
            PayloadType::VEHICLE_ANNOUNCEMENT => {
                Payload::VehicleAnnouncement(VehicleAnnouncement::parse(payload_bytes)?)
            }
            PayloadType::ROUTING_ACTIVATION_REQUEST => {
                Payload::RoutingActivationRequest(RoutingActivationRequest::parse(payload_bytes)?)
            }
            PayloadType::ROUTING_ACTIVATION_RESPONSE => {
                Payload::RoutingActivationResponse(RoutingActivationResponse::parse(payload_bytes)?)
            }
            PayloadType::DIAGNOSTIC_MESSAGE => {
                Payload::DiagnosticMessage(DiagnosticMessage::parse(payload_bytes)?)
            }
            PayloadType::DIAGNOSTIC_MESSAGE_POSITIVE_ACK => {
                Payload::DiagnosticMessageAck(DiagnosticAck::parse(payload_bytes)?)
            }
            other => Payload::Other {
                payload_type: other,
                bytes: payload_bytes.to_vec(),
            },
        };
        Ok(Self { header, payload })
    }

    /// Serialise the message to bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut payload_bytes = Vec::new();
        match &self.payload {
            Payload::VehicleIdentificationRequest => {}
            Payload::VehicleAnnouncement(v) => v.encode_into(&mut payload_bytes),
            Payload::RoutingActivationRequest(v) => v.encode_into(&mut payload_bytes),
            Payload::RoutingActivationResponse(v) => v.encode_into(&mut payload_bytes),
            Payload::DiagnosticMessage(v) => v.encode_into(&mut payload_bytes),
            Payload::DiagnosticMessageAck(v) => v.encode_into(&mut payload_bytes),
            Payload::Other { bytes, .. } => payload_bytes.extend_from_slice(bytes),
        }
        let mut out = Vec::with_capacity(HEADER_LEN + payload_bytes.len());
        let mut header = self.header;
        header.payload_length = payload_bytes.len() as u32;
        header.encode_into(&mut out);
        out.extend_from_slice(&payload_bytes);
        out
    }
}

#[cfg(test)]
mod roundtrip_tests {
    use super::*;
    use crate::doip::fixtures::*;

    /// Every fixture should parse without error and re-encode to the same
    /// bytes. This is the central regression test for the framing layer.
    #[test]
    fn all_fixtures_roundtrip() {
        let cases: &[(&str, &[u8])] = &[
            (
                "vehicle_identification_request",
                VEHICLE_IDENTIFICATION_REQUEST,
            ),
            ("vehicle_announcement", VEHICLE_ANNOUNCEMENT),
            ("routing_activation_request", ROUTING_ACTIVATION_REQUEST),
            ("routing_activation_response", ROUTING_ACTIVATION_RESPONSE),
            ("diagnostic_message_read_vin", DIAGNOSTIC_MESSAGE_READ_VIN),
            ("diagnostic_message_ack", DIAGNOSTIC_MESSAGE_ACK),
            ("bms_dtc_negative_response", BMS_DTC_NEGATIVE_RESPONSE),
            ("cem_eda0_response", CEM_EDA0_RESPONSE),
            ("bms_eda0_response", BMS_EDA0_RESPONSE),
            ("becm_hvsoh_response", BECM_HVSOH_RESPONSE),
            ("cem_time_response", CEM_TIME_RESPONSE),
            ("cem_keypos_response", CEM_KEYPOS_RESPONSE),
            ("cem_accucharge_response", CEM_ACCUCHARGE_RESPONSE),
            ("cem_quiescent_avg_response", CEM_QUIESCENT_AVG_RESPONSE),
            ("cem_quiescent_stats_response", CEM_QUIESCENT_STATS_RESPONSE),
            ("cem_temp_histogram_response", CEM_TEMP_HISTOGRAM_RESPONSE),
            ("tcam_gps_response", TCAM_GPS_RESPONSE),
        ];
        for (name, bytes) in cases {
            let msg =
                Message::parse(bytes).unwrap_or_else(|e| panic!("{}: parse failed: {}", name, e));
            let reencoded = msg.encode();
            assert_eq!(
                &reencoded[..],
                *bytes,
                "{}: roundtrip mismatch\n parsed: {:#?}",
                name,
                msg,
            );
        }
    }
}
