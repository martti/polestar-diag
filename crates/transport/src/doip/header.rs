//! 8-byte DoIP header.

use crate::doip::HEADER_LEN;

/// Protocol version values seen on the wire.
///
/// Per ISO 13400-2 the header carries the version and its bitwise inverse
/// as a malformed-frame check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ProtocolVersion {
    /// `0xFF` — "default/unknown", used by testers before any version
    /// negotiation. Polestar 2 testers use this for the initial broadcast
    /// `0x0001` Vehicle Identification Request.
    Default = 0xFF,
    /// `0x02` — ISO 13400-2:2012.
    Iso13400_2012 = 0x02,
    /// `0x03` — ISO 13400-2:2019.
    Iso13400_2019 = 0x03,
}

impl ProtocolVersion {
    /// Convert from the byte on the wire.
    pub const fn from_byte(b: u8) -> Option<Self> {
        match b {
            0xFF => Some(Self::Default),
            0x02 => Some(Self::Iso13400_2012),
            0x03 => Some(Self::Iso13400_2019),
            _ => None,
        }
    }

    /// The byte value on the wire.
    pub const fn as_byte(self) -> u8 {
        self as u8
    }
}

/// Fixed 8-byte DoIP header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Protocol version byte.
    pub version: ProtocolVersion,
    /// 16-bit payload type identifier.
    pub payload_type: u16,
    /// Declared payload length in bytes (everything after the header).
    pub payload_length: u32,
}

impl Header {
    /// Parse from exactly the first 8 bytes of a DoIP frame.
    pub fn parse(buf: &[u8]) -> crate::Result<Self> {
        if buf.len() < HEADER_LEN {
            return Err(crate::Error::Doip("header truncated"));
        }
        let version_byte = buf[0];
        let inverse = buf[1];
        if (!version_byte) & 0xFF != inverse {
            return Err(crate::Error::Doip("inverse-version mismatch"));
        }
        let version = ProtocolVersion::from_byte(version_byte)
            .ok_or(crate::Error::Doip("unknown protocol version"))?;
        let payload_type = u16::from_be_bytes([buf[2], buf[3]]);
        let payload_length = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
        Ok(Self {
            version,
            payload_type,
            payload_length,
        })
    }

    /// Append the 8 header bytes to a buffer.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        let v = self.version.as_byte();
        out.push(v);
        out.push((!v) & 0xFF);
        out.extend_from_slice(&self.payload_type.to_be_bytes());
        out.extend_from_slice(&self.payload_length.to_be_bytes());
    }

    /// Construct a header for the given version, payload type, and length.
    pub const fn new(version: ProtocolVersion, payload_type: u16, payload_length: u32) -> Self {
        Self {
            version,
            payload_type,
            payload_length,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_version_bytes_round_trip() {
        for v in [
            ProtocolVersion::Default,
            ProtocolVersion::Iso13400_2012,
            ProtocolVersion::Iso13400_2019,
        ] {
            assert_eq!(ProtocolVersion::from_byte(v.as_byte()), Some(v));
        }
    }

    #[test]
    fn unknown_version_rejected() {
        assert_eq!(ProtocolVersion::from_byte(0x00), None);
        assert_eq!(ProtocolVersion::from_byte(0x01), None);
    }

    #[test]
    fn header_encode_decode_round_trip() {
        let h = Header::new(ProtocolVersion::Iso13400_2012, 0x8001, 7);
        let mut buf = Vec::new();
        h.encode_into(&mut buf);
        assert_eq!(buf, [0x02, 0xFD, 0x80, 0x01, 0x00, 0x00, 0x00, 0x07]);
        assert_eq!(Header::parse(&buf).unwrap(), h);
    }

    #[test]
    fn header_with_bad_inverse_rejected() {
        let bad = [0x02, 0xFC, 0x80, 0x01, 0x00, 0x00, 0x00, 0x07];
        assert!(Header::parse(&bad).is_err());
    }
}
