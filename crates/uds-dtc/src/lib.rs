//! Decoding of ISO 14229-1 / SAE J2012 Diagnostic Trouble Codes (DTCs).
//!
//! UDS (ISO 14229) service `0x19` (ReadDTCInformation) returns DTCs as a
//! 3-byte code followed by a 1-byte status. This crate decodes that
//! representation into a typed [`Dtc`] and a typed [`DtcStatus`].
//!
//! The string form follows SAE J2012:
//!
//! - 1 letter: `P` powertrain, `C` chassis, `B` body, `U` network
//! - 1 digit (0-3): high-order digit, encodes the standard/manufacturer split
//! - 1 hex digit: low nibble of byte 0
//! - 2 hex digits: byte 1
//! - 2 hex digits: byte 2 (the "fault type" suffix)
//!
//! So 7 characters total, e.g. `U2C7292`, `B171D57`, `P12A268`.
//!
//! # Example
//!
//! ```
//! use uds_dtc::{Dtc, DtcStatus};
//!
//! let dtc = Dtc::from_bytes([0xEC, 0x72, 0x92]);
//! assert_eq!(dtc.to_string(), "U2C7292");
//!
//! let status = DtcStatus(0x2F);
//! assert!(status.is_currently_active());
//! ```

use core::fmt;

/// A 3-byte UDS Diagnostic Trouble Code, as returned by service 0x19.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Dtc {
    /// Raw 3 bytes as received from the ECU, MSB-first.
    pub raw: [u8; 3],
}

/// DTC top-level category, encoded in bits 7-6 of the first byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// `P` — powertrain
    Powertrain,
    /// `C` — chassis
    Chassis,
    /// `B` — body
    Body,
    /// `U` — network / communication
    Network,
}

impl Category {
    /// The SAE J2012 letter for this category.
    pub fn letter(self) -> char {
        match self {
            Self::Powertrain => 'P',
            Self::Chassis => 'C',
            Self::Body => 'B',
            Self::Network => 'U',
        }
    }
}

impl Dtc {
    /// Construct from the 3 raw bytes as received from the ECU.
    pub const fn from_bytes(raw: [u8; 3]) -> Self {
        Self { raw }
    }

    /// Construct from a packed 24-bit integer. Useful for hex literals like
    /// `Dtc::from_u24(0xEC7292)`.
    pub const fn from_u24(value: u32) -> Self {
        let b0 = ((value >> 16) & 0xFF) as u8;
        let b1 = ((value >> 8) & 0xFF) as u8;
        let b2 = (value & 0xFF) as u8;
        Self::from_bytes([b0, b1, b2])
    }

    /// The category letter (P / C / B / U).
    pub const fn category(self) -> Category {
        match (self.raw[0] >> 6) & 0b11 {
            0 => Category::Powertrain,
            1 => Category::Chassis,
            2 => Category::Body,
            3 => Category::Network,
            _ => unreachable!(),
        }
    }

    /// The second digit of the SAE code (0-3), from bits 5-4 of byte 0.
    pub const fn digit2(self) -> u8 {
        (self.raw[0] >> 4) & 0b11
    }

    /// The third digit of the SAE code (0-F hex), from bits 3-0 of byte 0.
    pub const fn digit3(self) -> u8 {
        self.raw[0] & 0x0F
    }

    /// The two-digit "fault type" suffix (byte 2 of the raw code).
    pub const fn fault_type(self) -> u8 {
        self.raw[2]
    }

    /// True if the code is in the manufacturer-specific subset.
    ///
    /// Per SAE J2012, digit 2 = 1 or 2 indicates manufacturer-specific codes;
    /// 0 or 3 indicates ISO/SAE-controlled (generic) codes. This is the OBD-II
    /// "is it a P0xxx or P1xxx" distinction.
    pub const fn is_manufacturer_specific(self) -> bool {
        let d2 = self.digit2();
        d2 == 1 || d2 == 2
    }
}

impl fmt::Display for Dtc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}{:X}{:02X}{:02X}",
            self.category().letter(),
            self.digit2(),
            self.digit3(),
            self.raw[1],
            self.raw[2],
        )
    }
}

/// The 1-byte DTC status, per ISO 14229-1 Annex D.
///
/// Each bit is a separate boolean condition. The bits are independent and
/// can appear in any combination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DtcStatus(pub u8);

impl DtcStatus {
    /// Bit 0: the most recent test of the monitor failed.
    pub const TEST_FAILED: u8 = 1 << 0;
    /// Bit 1: at least one failure occurred in the current operation cycle.
    pub const TEST_FAILED_THIS_OP_CYCLE: u8 = 1 << 1;
    /// Bit 2: failure observed but not yet confirmed; on its way to "confirmed".
    pub const PENDING_DTC: u8 = 1 << 2;
    /// Bit 3: failure confirmed (typically after N operation cycles).
    pub const CONFIRMED_DTC: u8 = 1 << 3;
    /// Bit 4: no test of this monitor has completed since last DTC clear.
    pub const TEST_NOT_COMPLETED_SINCE_CLEAR: u8 = 1 << 4;
    /// Bit 5: at least one failure has occurred since last DTC clear.
    pub const TEST_FAILED_SINCE_CLEAR: u8 = 1 << 5;
    /// Bit 6: test of this monitor has not completed in the current op cycle.
    pub const TEST_NOT_COMPLETED_THIS_OP_CYCLE: u8 = 1 << 6;
    /// Bit 7: the ECU requests the driver-warning indicator be active (MIL).
    pub const WARNING_INDICATOR_REQUESTED: u8 = 1 << 7;

    /// Bit 0 — test failed on the most recent test cycle.
    pub const fn test_failed(self) -> bool {
        self.0 & Self::TEST_FAILED != 0
    }

    /// Bit 3 — failure is confirmed (not just pending).
    pub const fn is_confirmed(self) -> bool {
        self.0 & Self::CONFIRMED_DTC != 0
    }

    /// Bit 2 — failure observed but not yet confirmed.
    pub const fn is_pending(self) -> bool {
        self.0 & Self::PENDING_DTC != 0
    }

    /// Bit 7 — the warning indicator (e.g. MIL) should be on.
    pub const fn warning_indicator(self) -> bool {
        self.0 & Self::WARNING_INDICATOR_REQUESTED != 0
    }

    /// Bit 5 — at least one failure has occurred since the last clear.
    pub const fn failed_since_clear(self) -> bool {
        self.0 & Self::TEST_FAILED_SINCE_CLEAR != 0
    }

    /// True if the DTC is currently active: it failed on the most recent test
    /// AND it has been confirmed. This is the "real problem right now"
    /// combination.
    pub const fn is_currently_active(self) -> bool {
        self.test_failed() && self.is_confirmed()
    }

    /// True if the code is stored from a past failure but is currently
    /// passing — confirmed at some point, not failing on the latest test.
    pub const fn is_stored_passing(self) -> bool {
        self.is_confirmed() && !self.test_failed()
    }
}

impl fmt::Display for DtcStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:02X}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The seven ground-truth DTCs from the captured diagnostic session.
    /// These are the regression suite for the decoder.
    const GROUND_TRUTH: &[(u32, &str)] = &[
        // ECU: VGM (0x1002) — IHU Not Connected On Ethernet
        (0xD05E00, "U105E00"),
        // ECU: ASDM (0x1401) — Invalid signal from another control module
        (0xEC7292, "U2C7292"),
        // ECU: WAM (0x1431) — Park Assist Camera missing calibration
        (0x50C054, "C10C054"),
        // ECU: VCU1 (0x1602) — A/C refrigerant shut off valve range/perf
        (0x12A268, "P12A268"),
        // ECU: SAS (0x1616) — Invalid signal from another control module
        (0xEC3681, "U2C3681"),
        // ECU: CEM (0x1A01) — Bluetooth Low Energy Transceiver mirror right
        (0x971D57, "B171D57"),
        // ECU: CCM (0x1A11) — Material Temperature Sensor circuit
        (0x957315, "B157315"),
    ];

    #[test]
    fn ground_truth_dtcs_match_reference() {
        for &(raw, expected) in GROUND_TRUTH {
            let dtc = Dtc::from_u24(raw);
            assert_eq!(
                dtc.to_string(),
                expected,
                "raw 0x{:06X} should decode to {}, got {}",
                raw,
                expected,
                dtc,
            );
        }
    }

    #[test]
    fn category_letters_match() {
        assert_eq!(Dtc::from_u24(0x000000).category().letter(), 'P');
        assert_eq!(Dtc::from_u24(0x400000).category().letter(), 'C');
        assert_eq!(Dtc::from_u24(0x800000).category().letter(), 'B');
        assert_eq!(Dtc::from_u24(0xC00000).category().letter(), 'U');
    }

    #[test]
    fn manufacturer_specific_classification() {
        // P0xxx: SAE-controlled
        assert!(!Dtc::from_u24(0x010000).is_manufacturer_specific());
        // P1xxx: manufacturer-specific
        assert!(Dtc::from_u24(0x100000).is_manufacturer_specific());
        // P2xxx: manufacturer-specific (in the modern split)
        assert!(Dtc::from_u24(0x200000).is_manufacturer_specific());
        // P3xxx: jointly defined / reserved
        assert!(!Dtc::from_u24(0x300000).is_manufacturer_specific());
    }

    #[test]
    fn from_bytes_and_from_u24_agree() {
        assert_eq!(Dtc::from_bytes([0xEC, 0x72, 0x92]), Dtc::from_u24(0xEC7292),);
    }

    /// Status byte 0x2F appears on the 4 currently-active DTCs in the pcap.
    /// It must decode as "currently active".
    #[test]
    fn status_2f_is_currently_active() {
        let s = DtcStatus(0x2F);
        assert!(s.test_failed());
        assert!(s.is_confirmed());
        assert!(s.failed_since_clear());
        assert!(s.is_currently_active());
        assert!(!s.is_stored_passing());
        assert!(!s.warning_indicator());
    }

    /// Status byte 0x28 is "confirmed but currently passing" (VGM-U105E00
    /// in the pcap — IHU was disconnected at some point, now it's fine).
    #[test]
    fn status_28_is_stored_passing() {
        let s = DtcStatus(0x28);
        assert!(!s.test_failed());
        assert!(s.is_confirmed());
        assert!(s.is_stored_passing());
        assert!(!s.is_currently_active());
    }

    /// Status byte 0x20 = only the "failed since clear" bit. Past failure,
    /// not even confirmed any more.
    #[test]
    fn status_20_is_historical_only() {
        let s = DtcStatus(0x20);
        assert!(!s.test_failed());
        assert!(!s.is_confirmed());
        assert!(s.failed_since_clear());
        assert!(!s.is_currently_active());
    }

    #[test]
    fn status_zero_is_clean() {
        let s = DtcStatus(0x00);
        assert!(!s.test_failed());
        assert!(!s.is_confirmed());
        assert!(!s.is_pending());
        assert!(!s.is_currently_active());
    }

    #[test]
    fn digit2_digit3_fault_type_for_cem_b171d57() {
        // CEM B171D57 = raw 97 1D 57: digit2 1, digit3 7, fault type 0x57.
        let dtc = Dtc::from_bytes([0x97, 0x1D, 0x57]);
        assert_eq!(dtc.digit2(), 1);
        assert_eq!(dtc.digit3(), 7);
        assert_eq!(dtc.fault_type(), 0x57);
    }

    #[test]
    fn digits_and_fault_type_match_ground_truth_strings() {
        // For every seed code, the accessors agree with characters of the SAE string.
        for &(raw, expected) in GROUND_TRUTH {
            let dtc = Dtc::from_u24(raw);
            let digit = |i: usize| u8::from_str_radix(&expected[i..i + 1], 16).unwrap();
            assert_eq!(dtc.digit2(), digit(1), "{expected}");
            assert_eq!(dtc.digit3(), digit(2), "{expected}");
            assert_eq!(
                dtc.fault_type(),
                u8::from_str_radix(&expected[5..7], 16).unwrap(),
                "{expected}"
            );
        }
    }

    #[test]
    fn digit_extremes() {
        // digit2 spans 0..=3 and digit3 0..=F regardless of the category bits.
        assert_eq!(Dtc::from_u24(0x000000).digit2(), 0);
        assert_eq!(Dtc::from_u24(0xFF0000).digit2(), 3);
        assert_eq!(Dtc::from_u24(0xFF0000).digit3(), 0xF);
        assert_eq!(Dtc::from_u24(0xC0FFFF).digit3(), 0);
        assert_eq!(Dtc::from_u24(0x0000FF).fault_type(), 0xFF);
    }
}
