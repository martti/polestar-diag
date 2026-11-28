//! DoIP payload type definitions.

use crate::Error;

/// 16-bit DoIP payload type identifiers (from ISO 13400-2 Table 18).
///
/// This struct is a namespace for constants; we don't use a closed enum
/// because OEM-specific payload types are valid and we want to preserve
/// unknown values rather than reject them.
pub struct PayloadType;

impl PayloadType {
    /// `0x0001` — Vehicle Identification Request (UDP, no payload).
    pub const VEHICLE_IDENTIFICATION_REQUEST: u16 = 0x0001;
    /// `0x0002` — Vehicle Identification Request with EID (UDP).
    pub const VEHICLE_IDENTIFICATION_REQUEST_WITH_EID: u16 = 0x0002;
    /// `0x0003` — Vehicle Identification Request with VIN (UDP).
    pub const VEHICLE_IDENTIFICATION_REQUEST_WITH_VIN: u16 = 0x0003;
    /// `0x0004` — Vehicle Announcement / Vehicle Identification Response (UDP).
    pub const VEHICLE_ANNOUNCEMENT: u16 = 0x0004;
    /// `0x0005` — Routing Activation Request (TCP).
    pub const ROUTING_ACTIVATION_REQUEST: u16 = 0x0005;
    /// `0x0006` — Routing Activation Response (TCP).
    pub const ROUTING_ACTIVATION_RESPONSE: u16 = 0x0006;
    /// `0x0007` — Alive Check Request (TCP).
    pub const ALIVE_CHECK_REQUEST: u16 = 0x0007;
    /// `0x0008` — Alive Check Response (TCP).
    pub const ALIVE_CHECK_RESPONSE: u16 = 0x0008;
    /// `0x8001` — Diagnostic Message (TCP, wraps UDS).
    pub const DIAGNOSTIC_MESSAGE: u16 = 0x8001;
    /// `0x8002` — Diagnostic Message Positive Acknowledgement (TCP).
    pub const DIAGNOSTIC_MESSAGE_POSITIVE_ACK: u16 = 0x8002;
    /// `0x8003` — Diagnostic Message Negative Acknowledgement (TCP).
    pub const DIAGNOSTIC_MESSAGE_NEGATIVE_ACK: u16 = 0x8003;
}

// ---------- 0x0004 Vehicle Announcement ----------

/// Decoded payload of a Vehicle Announcement (0x0004).
///
/// 32-byte payload as observed on Polestar 2 (some implementations append
/// a 33rd VIN/GID sync-status byte; we tolerate either length).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VehicleAnnouncement {
    /// 17-byte VIN as ASCII.
    pub vin: [u8; 17],
    /// DoIP entity's 16-bit logical address.
    pub logical_address: u16,
    /// 6-byte Entity Identifier (typically the entity's MAC).
    pub eid: [u8; 6],
    /// 6-byte Group Identifier.
    pub gid: [u8; 6],
    /// Further-action-required byte (0x00 = no action, 0x10 = central
    /// security needed, OEM-specific values exist).
    pub further_action: u8,
    /// Optional VIN/GID sync-status byte if 33-byte form was received.
    pub sync_status: Option<u8>,
}

impl VehicleAnnouncement {
    /// Parse from the payload bytes (everything after the 8-byte header).
    pub fn parse(buf: &[u8]) -> crate::Result<Self> {
        if buf.len() != 32 && buf.len() != 33 {
            return Err(Error::Doip("vehicle announcement: wrong length"));
        }
        let mut vin = [0u8; 17];
        vin.copy_from_slice(&buf[0..17]);
        let logical_address = u16::from_be_bytes([buf[17], buf[18]]);
        let mut eid = [0u8; 6];
        eid.copy_from_slice(&buf[19..25]);
        let mut gid = [0u8; 6];
        gid.copy_from_slice(&buf[25..31]);
        let further_action = buf[31];
        let sync_status = buf.get(32).copied();
        Ok(Self {
            vin,
            logical_address,
            eid,
            gid,
            further_action,
            sync_status,
        })
    }

    /// Append the payload bytes to a buffer (does not include the header).
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.vin);
        out.extend_from_slice(&self.logical_address.to_be_bytes());
        out.extend_from_slice(&self.eid);
        out.extend_from_slice(&self.gid);
        out.push(self.further_action);
        if let Some(s) = self.sync_status {
            out.push(s);
        }
    }

    /// VIN as a string slice if it's valid UTF-8 (which it should always be —
    /// VINs are restricted ASCII).
    pub fn vin_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.vin).ok()
    }
}

// ---------- 0x0005 Routing Activation Request ----------

/// Request to activate diagnostic routing through a DoIP gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoutingActivationRequest {
    /// Tester's 16-bit source logical address (typically in 0x0E80-0x0EFF).
    pub source_address: u16,
    /// Activation type: 0x00 default, 0x01 WWH-OBD, 0xE0 central security.
    pub activation_type: u8,
    /// 4 reserved ISO bytes (must be 0).
    pub reserved_iso: [u8; 4],
    /// 4 reserved OEM bytes (optional; omit if not used).
    pub reserved_oem: Option<[u8; 4]>,
}

impl RoutingActivationRequest {
    /// Construct a default-type activation request from a tester address.
    pub const fn default_for(tester_address: u16) -> Self {
        Self {
            source_address: tester_address,
            activation_type: 0x00,
            reserved_iso: [0; 4],
            reserved_oem: Some([0; 4]),
        }
    }

    /// Parse from the payload bytes.
    pub fn parse(buf: &[u8]) -> crate::Result<Self> {
        if buf.len() != 7 && buf.len() != 11 {
            return Err(Error::Doip("routing activation request: wrong length"));
        }
        let source_address = u16::from_be_bytes([buf[0], buf[1]]);
        let activation_type = buf[2];
        let mut reserved_iso = [0u8; 4];
        reserved_iso.copy_from_slice(&buf[3..7]);
        let reserved_oem = if buf.len() == 11 {
            let mut a = [0u8; 4];
            a.copy_from_slice(&buf[7..11]);
            Some(a)
        } else {
            None
        };
        Ok(Self {
            source_address,
            activation_type,
            reserved_iso,
            reserved_oem,
        })
    }

    /// Encode payload bytes.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.source_address.to_be_bytes());
        out.push(self.activation_type);
        out.extend_from_slice(&self.reserved_iso);
        if let Some(o) = self.reserved_oem {
            out.extend_from_slice(&o);
        }
    }
}

// ---------- 0x0006 Routing Activation Response ----------

/// Response to a routing activation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoutingActivationResponse {
    /// Echo of the tester's logical address.
    pub tester_address: u16,
    /// DoIP entity's logical address (the gateway/router on the vehicle side).
    pub entity_address: u16,
    /// Activation response code: 0x10 = success, others are various refusals
    /// (see ISO 13400-2 Table 8). 0x00-0x0F are refusal codes.
    pub response_code: u8,
    /// 4 reserved ISO bytes.
    pub reserved_iso: [u8; 4],
    /// 4 reserved OEM bytes, if present.
    pub reserved_oem: Option<[u8; 4]>,
}

impl RoutingActivationResponse {
    /// Parse from the payload bytes.
    pub fn parse(buf: &[u8]) -> crate::Result<Self> {
        if buf.len() != 9 && buf.len() != 13 {
            return Err(Error::Doip("routing activation response: wrong length"));
        }
        let tester_address = u16::from_be_bytes([buf[0], buf[1]]);
        let entity_address = u16::from_be_bytes([buf[2], buf[3]]);
        let response_code = buf[4];
        let mut reserved_iso = [0u8; 4];
        reserved_iso.copy_from_slice(&buf[5..9]);
        let reserved_oem = if buf.len() == 13 {
            let mut a = [0u8; 4];
            a.copy_from_slice(&buf[9..13]);
            Some(a)
        } else {
            None
        };
        Ok(Self {
            tester_address,
            entity_address,
            response_code,
            reserved_iso,
            reserved_oem,
        })
    }

    /// Encode payload bytes.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.tester_address.to_be_bytes());
        out.extend_from_slice(&self.entity_address.to_be_bytes());
        out.push(self.response_code);
        out.extend_from_slice(&self.reserved_iso);
        if let Some(o) = self.reserved_oem {
            out.extend_from_slice(&o);
        }
    }

    /// True if the response code indicates successful activation (0x10).
    pub const fn is_success(&self) -> bool {
        self.response_code == 0x10
    }
}

// ---------- 0x8001 Diagnostic Message ----------

/// A diagnostic message wrapping UDS user data with source/target addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticMessage {
    /// 16-bit source logical address.
    pub source_address: u16,
    /// 16-bit target logical address.
    pub target_address: u16,
    /// UDS user data (the actual ISO 14229 service request or response).
    pub user_data: Vec<u8>,
}

impl DiagnosticMessage {
    /// Construct a new diagnostic message.
    pub fn new(source_address: u16, target_address: u16, user_data: Vec<u8>) -> Self {
        Self {
            source_address,
            target_address,
            user_data,
        }
    }

    /// Parse from the payload bytes.
    pub fn parse(buf: &[u8]) -> crate::Result<Self> {
        if buf.len() < 4 {
            return Err(Error::Doip("diagnostic message: missing addresses"));
        }
        Ok(Self {
            source_address: u16::from_be_bytes([buf[0], buf[1]]),
            target_address: u16::from_be_bytes([buf[2], buf[3]]),
            user_data: buf[4..].to_vec(),
        })
    }

    /// Encode payload bytes.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.source_address.to_be_bytes());
        out.extend_from_slice(&self.target_address.to_be_bytes());
        out.extend_from_slice(&self.user_data);
    }
}

// ---------- 0x8002 Diagnostic Message Positive ACK ----------

/// Positive acknowledgement of a previously sent 0x8001 diagnostic message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticAck {
    /// Source of the ACK (the receiver of the original message).
    pub source_address: u16,
    /// Target of the ACK (the sender of the original message).
    pub target_address: u16,
    /// ACK code: 0x00 = received without error.
    pub ack_code: u8,
    /// Optionally echoes the original diagnostic message data.
    pub previous_data: Vec<u8>,
}

impl DiagnosticAck {
    /// Parse from the payload bytes.
    pub fn parse(buf: &[u8]) -> crate::Result<Self> {
        if buf.len() < 5 {
            return Err(Error::Doip("diagnostic ack: too short"));
        }
        Ok(Self {
            source_address: u16::from_be_bytes([buf[0], buf[1]]),
            target_address: u16::from_be_bytes([buf[2], buf[3]]),
            ack_code: buf[4],
            previous_data: buf[5..].to_vec(),
        })
    }

    /// Encode payload bytes.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.source_address.to_be_bytes());
        out.extend_from_slice(&self.target_address.to_be_bytes());
        out.push(self.ack_code);
        out.extend_from_slice(&self.previous_data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vehicle_announcement_extracts_vin() {
        let payload =
            b"LPSVSEDEXXXXXXXXX\x10\x21\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x01\x20";
        let va = VehicleAnnouncement::parse(payload).unwrap();
        assert_eq!(va.vin_str(), Some("LPSVSEDEXXXXXXXXX"));
        assert_eq!(va.logical_address, 0x1021);
        assert_eq!(va.further_action, 0x20);
        assert_eq!(va.sync_status, None);
    }

    #[test]
    fn routing_response_success_check() {
        let mut buf = Vec::new();
        let resp = RoutingActivationResponse {
            tester_address: 0x0E80,
            entity_address: 0x1021,
            response_code: 0x10,
            reserved_iso: [0; 4],
            reserved_oem: None,
        };
        resp.encode_into(&mut buf);
        let parsed = RoutingActivationResponse::parse(&buf).unwrap();
        assert!(parsed.is_success());
    }

    #[test]
    fn diagnostic_message_carries_uds_bytes() {
        let msg = DiagnosticMessage::new(0x0E80, 0x1A01, vec![0x22, 0xF1, 0x90]);
        let mut buf = Vec::new();
        msg.encode_into(&mut buf);
        assert_eq!(buf, vec![0x0E, 0x80, 0x1A, 0x01, 0x22, 0xF1, 0x90]);
        let parsed = DiagnosticMessage::parse(&buf).unwrap();
        assert_eq!(parsed.user_data, vec![0x22, 0xF1, 0x90]);
    }

    #[test]
    fn routing_activation_default_for() {
        // default_for fills the tester address, type 0 and zeroed reserved fields.
        let r = RoutingActivationRequest::default_for(0x0E80);
        assert_eq!(r.source_address, 0x0E80);
        assert_eq!(r.activation_type, 0x00);
        assert_eq!(r.reserved_iso, [0; 4]);
        assert_eq!(r.reserved_oem, Some([0; 4]));
        // It encodes to the 11-byte form and parses back unchanged.
        let mut buf = Vec::new();
        r.encode_into(&mut buf);
        assert_eq!(buf, [0x0E, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(RoutingActivationRequest::parse(&buf).unwrap(), r);
    }
}
