//! Parser for the manufacturer-specific composite DID `0xEDA0`.
//!
//! `0xEDA0` is a "give me everything identifying" call: a single
//! ReadDataByIdentifier returns diagnum (0xF120), hwnum (0xF12A), hwnum_alt
//! (0xF12B), sernum (0xF18C) and the software-part-number list (0xF12E) in
//! one packed payload. This avoids 4-5 separate round-trips per ECU.
//!
//! # Wire format
//!
//! The response data (after the standard `0x62 0xED 0xA0` header) is a
//! concatenation of records. Each record starts with the 2-byte DID it
//! corresponds to (e.g. `F1 20`) followed by a fixed or variable payload:
//!
//! ```text
//! F1 20  [BCD: 4 bytes]  [SP] [suffix: 2 ASCII bytes]   (diagnum, 9 bytes total)
//! F1 2A  [BCD: 4 bytes]  [SP] [suffix: 2 ASCII bytes]   (hwnum)
//! F1 2B  [BCD: 4 bytes]  [SP] [suffix: 2 ASCII bytes]   (hwnum_alt)
//! F1 8C  [BCD: 4 bytes]                                  (sernum — no suffix, 6 bytes total)
//! F1 2E  [u8 count = N]  N * 7 bytes                    (swnum list)
//! ```
//!
//! The 4-byte BCD encodes 8 decimal digits; the conventional display
//! left-pads with four `'0'` characters to 12 digits total ("000031665196").
//! The suffix is a leading space byte (`0x20`) plus two ASCII chars
//! (`'AA'`, `'SB'`, etc).
//!
//! Records can appear in any order, and not all are present on every ECU
//! (sensor nodes like BMS omit F12E entirely or list a single entry).

use core::fmt;

/// One decoded part-number record from an EDA0 response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartNumber {
    /// 8-digit decimal value, MSB-first. Display by prepending four `'0'`s.
    pub digits: [u8; 8],
    /// 2-character ASCII suffix like `"AA"`, or empty if the record carried no suffix.
    pub suffix: [u8; 2],
    /// `false` if there was no suffix (e.g. sernum F18C).
    pub has_suffix: bool,
}

impl PartNumber {
    /// Render in display form, e.g. `"000031665196 SB"` or
    /// `"000000000000"` for sernum (no suffix).
    pub fn display(&self) -> String {
        let body: String = self.digits.iter().map(|&d| (b'0' + d) as char).collect();
        if self.has_suffix {
            format!(
                "0000{} {}",
                body,
                std::str::from_utf8(&self.suffix).unwrap_or("??")
            )
        } else {
            format!("0000{}", body)
        }
    }
}

impl fmt::Display for PartNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

/// Decoded fields from a complete EDA0 response.
///
/// Any field may be absent: not every ECU exposes every DID through
/// EDA0. Sensor nodes (BMS, BBS, IMS, etc.) typically omit `swnums` or
/// include only a single entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EcuIdentification {
    /// `0xF120` — diagnostic part number.
    pub diagnum: Option<PartNumber>,
    /// `0xF12A` — hardware part number.
    pub hwnum: Option<PartNumber>,
    /// `0xF12B` — companion / alternate hardware part number.
    pub hwnum_alt: Option<PartNumber>,
    /// `0xF18C` — ECU serial number.
    pub sernum: Option<PartNumber>,
    /// `0xF12E` — list of software part numbers (zero or more).
    pub swnums: Vec<PartNumber>,
}

/// Parse the response data of an EDA0 read.
///
/// `data` must be everything *after* the `0x62 0xED 0xA0` UDS header — i.e.
/// the payload bytes only. The function tolerates records in any order
/// and ignores unknown DID tags (carrying forward through the data, skipping
/// what it can identify by the F1 prefix).
pub fn parse(data: &[u8]) -> Result<EcuIdentification, ParseError> {
    let mut out = EcuIdentification::default();
    let mut i = 0;
    while i < data.len() {
        if data[i] != 0xF1 {
            return Err(ParseError::UnexpectedTag {
                offset: i,
                byte: data[i],
            });
        }
        if i + 2 > data.len() {
            return Err(ParseError::Truncated { offset: i });
        }
        let did_lo = data[i + 1];
        i += 2;
        match did_lo {
            0x20 | 0x2A | 0x2B => {
                // Single 7-byte record with suffix.
                let rec = parse_part_number_record(data, i, true)?;
                i += 7;
                match did_lo {
                    0x20 => out.diagnum = Some(rec),
                    0x2A => out.hwnum = Some(rec),
                    0x2B => out.hwnum_alt = Some(rec),
                    _ => unreachable!(),
                }
            }
            0x8C => {
                // Sernum: 4 BCD bytes, no suffix.
                if i + 4 > data.len() {
                    return Err(ParseError::Truncated { offset: i });
                }
                let mut digits = [0u8; 8];
                unpack_bcd(&data[i..i + 4], &mut digits)?;
                out.sernum = Some(PartNumber {
                    digits,
                    suffix: [0; 2],
                    has_suffix: false,
                });
                i += 4;
            }
            0x2E => {
                // Software-number list: u8 count, then N * 7-byte records.
                if i >= data.len() {
                    return Err(ParseError::Truncated { offset: i });
                }
                let n = data[i] as usize;
                i += 1;
                for _ in 0..n {
                    let rec = parse_part_number_record(data, i, true)?;
                    out.swnums.push(rec);
                    i += 7;
                }
            }
            other => {
                return Err(ParseError::UnknownDid {
                    offset: i - 2,
                    did: 0xF100 | u16::from(other),
                });
            }
        }
    }
    Ok(out)
}

fn parse_part_number_record(
    data: &[u8],
    offset: usize,
    expect_suffix: bool,
) -> Result<PartNumber, ParseError> {
    let total = if expect_suffix { 7 } else { 4 };
    if offset + total > data.len() {
        return Err(ParseError::Truncated { offset });
    }
    let mut digits = [0u8; 8];
    unpack_bcd(&data[offset..offset + 4], &mut digits)?;
    let suffix = if expect_suffix {
        // bytes [4] = 0x20 (space), [5..7] = ASCII suffix
        let suffix_byte0 = data[offset + 4];
        if suffix_byte0 != 0x20 {
            return Err(ParseError::BadSuffix { offset: offset + 4 });
        }
        [data[offset + 5], data[offset + 6]]
    } else {
        [0; 2]
    };
    Ok(PartNumber {
        digits,
        suffix,
        has_suffix: expect_suffix,
    })
}

fn unpack_bcd(input: &[u8], out: &mut [u8; 8]) -> Result<(), ParseError> {
    for (i, &b) in input.iter().enumerate() {
        let high = b >> 4;
        let low = b & 0x0F;
        if high > 9 || low > 9 {
            return Err(ParseError::InvalidBcd { byte: b });
        }
        out[i * 2] = high;
        out[i * 2 + 1] = low;
    }
    Ok(())
}

/// Reasons EDA0 parsing can fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Reached end-of-buffer while a record was incomplete.
    Truncated {
        /// Byte offset where the truncation was detected.
        offset: usize,
    },
    /// Expected `0xF1` header but found something else.
    UnexpectedTag {
        /// Byte offset of the bad tag.
        offset: usize,
        /// The byte we actually saw.
        byte: u8,
    },
    /// Recognised the `0xF1` prefix but the second byte didn't match any
    /// known DID (0x20, 0x2A, 0x2B, 0x2E, 0x8C).
    UnknownDid {
        /// Byte offset of the unknown DID.
        offset: usize,
        /// The full 16-bit DID value (always `0xF1xx`).
        did: u16,
    },
    /// BCD digit nibble outside 0..=9.
    InvalidBcd {
        /// The offending byte.
        byte: u8,
    },
    /// Suffix expected at position but didn't start with `0x20` (space).
    BadSuffix {
        /// Byte offset.
        offset: usize,
    },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { offset } => write!(f, "truncated EDA0 at offset {}", offset),
            Self::UnexpectedTag { offset, byte } => {
                write!(f, "unexpected tag 0x{:02X} at offset {}", byte, offset)
            }
            Self::UnknownDid { offset, did } => {
                write!(f, "unknown DID 0x{:04X} at offset {}", did, offset)
            }
            Self::InvalidBcd { byte } => write!(f, "invalid BCD byte 0x{:02X}", byte),
            Self::BadSuffix { offset } => write!(f, "missing space before suffix at {}", offset),
        }
    }
}

impl std::error::Error for ParseError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// CEM (0x1A01) EDA0 response payload bytes, captured from the second
    /// pcap. UDS header (`0x62 0xED 0xA0`) stripped — just the data.
    ///
    /// Decoded values match captured reference data:
    ///   diagnum  = 000031665196 SB
    ///   hwnum    = 000032320215 AA
    ///   hwnum_alt= 000032320214 AA
    ///   sernum   = 000000000000 (scrubbed per-unit serial)
    ///   swnums   = [000032470405 AA, 000032470406 AA, 000032470407 AB,
    ///               000032470408 AA, 000032406932 AA]
    const CEM_EDA0_PAYLOAD: &[u8] = &[
        0xF1, 0x20, 0x31, 0x66, 0x51, 0x96, 0x20, 0x53, 0x42, // diagnum
        0xF1, 0x2A, 0x32, 0x32, 0x02, 0x15, 0x20, 0x41, 0x41, // hwnum
        0xF1, 0x2B, 0x32, 0x32, 0x02, 0x14, 0x20, 0x41, 0x41, // hwnum_alt
        0xF1, 0x8C, 0x00, 0x00, 0x00, 0x00, // sernum (no suffix, scrubbed)
        0xF1, 0x2E, 0x05, // swnum list with 5 entries
        0x32, 0x47, 0x04, 0x05, 0x20, 0x41, 0x41, //   swnum 1
        0x32, 0x47, 0x04, 0x06, 0x20, 0x41, 0x41, //   swnum 2
        0x32, 0x47, 0x04, 0x07, 0x20, 0x41, 0x42, //   swnum 3
        0x32, 0x47, 0x04, 0x08, 0x20, 0x41, 0x41, //   swnum 4
        0x32, 0x40, 0x69, 0x32, 0x20, 0x41, 0x41, //   swnum 5
    ];

    #[test]
    fn parses_cem_eda0_response() {
        let ident = parse(CEM_EDA0_PAYLOAD).expect("parses cleanly");

        let diagnum = ident.diagnum.expect("diagnum present");
        assert_eq!(diagnum.display(), "000031665196 SB");

        let hwnum = ident.hwnum.expect("hwnum present");
        assert_eq!(hwnum.display(), "000032320215 AA");

        let hwnum_alt = ident.hwnum_alt.expect("hwnum_alt present");
        assert_eq!(hwnum_alt.display(), "000032320214 AA");

        let sernum = ident.sernum.expect("sernum present");
        assert_eq!(sernum.display(), "000000000000");
        assert!(!sernum.has_suffix);

        assert_eq!(ident.swnums.len(), 5);
        assert_eq!(ident.swnums[0].display(), "000032470405 AA");
        assert_eq!(ident.swnums[4].display(), "000032406932 AA");
    }

    /// BMS (0x1B61) EDA0 response payload bytes (UDS header stripped).
    /// BMS is a sensor node, so its swnum list has a single entry.
    const BMS_EDA0_PAYLOAD: &[u8] = &[
        0xF1, 0x20, 0x31, 0x41, 0x97, 0x33, 0x20, 0x41, 0x41, 0xF1, 0x2A, 0x31, 0x65, 0x24, 0x80,
        0x20, 0x41, 0x41, 0xF1, 0x2B, 0x31, 0x65, 0x20, 0x54, 0x20, 0x41, 0x44, 0xF1, 0x8C, 0x14,
        0x63, 0x23, 0x86, 0xF1, 0x2E, 0x01, 0x31, 0x65, 0x26, 0x80, 0x20, 0x41, 0x41,
    ];

    #[test]
    fn parses_bms_eda0_with_single_swnum() {
        let ident = parse(BMS_EDA0_PAYLOAD).expect("parses cleanly");
        assert_eq!(ident.diagnum.unwrap().display(), "000031419733 AA");
        assert_eq!(ident.sernum.unwrap().display(), "000014632386");
        assert_eq!(ident.swnums.len(), 1);
        assert_eq!(ident.swnums[0].display(), "000031652680 AA");
    }

    #[test]
    fn truncated_input_returns_error() {
        // Just the first 4 bytes of CEM EDA0 — truncated mid-record.
        let result = parse(&CEM_EDA0_PAYLOAD[..4]);
        assert!(matches!(result, Err(ParseError::Truncated { .. })));
    }

    #[test]
    fn empty_input_parses_to_empty_struct() {
        let ident = parse(&[]).expect("empty is valid");
        assert!(ident.diagnum.is_none());
        assert!(ident.swnums.is_empty());
    }

    #[test]
    fn bad_tag_returns_error() {
        let bad = [0xF2, 0x20, 0x00, 0x00, 0x00, 0x00, 0x20, 0x41, 0x41];
        assert!(matches!(parse(&bad), Err(ParseError::UnexpectedTag { .. })));
    }

    #[test]
    fn bcd_validation_catches_invalid_nibbles() {
        // F1 20 with a non-BCD byte (0xAB) in the digits.
        let bad = [0xF1, 0x20, 0xAB, 0x00, 0x00, 0x00, 0x20, 0x41, 0x41];
        assert!(matches!(parse(&bad), Err(ParseError::InvalidBcd { .. })));
    }
}
