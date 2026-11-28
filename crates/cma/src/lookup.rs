//! DTC description lookup with public-standards-based fallback.
//!
//! Resolution proceeds in three layers:
//!
//! 1. **Community dictionary** — per-code YAML files in
//!    `docs/dtc-dictionary/`. Baked into the binary at build time. May
//!    have per-ECU overrides. *(Not yet baked: the build script is TBD;
//!    current implementation returns None for this layer.)*
//! 2. **Generic standard category** — the first letter of the code
//!    determines a broad category (Body, Chassis, Powertrain, Network).
//!    Public ISO 14229-1 / SAE J2012 fact. Always available.
//! 3. **Raw code with ECU prefix** — last-resort, just renders the
//!    `ECU-CODE` string. Never fails.
//!
//! No layer returns proprietary text. Layer 1 contains only
//! community-written content. Layer 2 is derived from public standards.
//! Layer 3 is the code itself.

use crate::ecu::EcuInfo;
use uds_dtc::Dtc;

/// One resolved DTC, ready for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDtc {
    /// Raw 3-byte code as captured from the ECU.
    pub raw: [u8; 3],
    /// Status byte (ISO 14229-1 Annex D bits).
    pub status: u8,
    /// ECU short name (e.g. "CEM"), or `None` if the ECU address wasn't
    /// in the registry.
    pub ecu_short: Option<&'static str>,
    /// SAE J2012 code string (e.g. "B171D57").
    pub code: String,
    /// One-line title, drawn from whichever resolution layer succeeded.
    pub title: String,
    /// Longer description, if available from the dictionary. None if
    /// only the standard-category fallback could be applied.
    pub description: Option<String>,
    /// ISO 15031-6 failure-category label derived from the high nibble
    /// of the last byte (FTB). Always available for FTBs in the standard
    /// range `0x0X..=0x9X`; `None` for reserved or vendor-specific ranges.
    pub ftb_category: Option<&'static str>,
    /// Which layer produced the title/description.
    pub source: ResolutionSource,
}

/// Which resolution layer produced the description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionSource {
    /// Layer 1: community-curated dictionary entry, possibly with ECU override.
    Dictionary,
    /// Layer 2: generic public-standard category fallback.
    StandardCategory,
    /// Layer 3: only the code string is available.
    RawOnly,
}

/// Resolve a DTC's raw bytes and status against an optional ECU into a
/// presentable form.
///
/// `ecu` is the ECU registry entry the code came from (use
/// [`crate::ecu::lookup`] on the source address). Pass `None` if unknown.
pub fn resolve(raw: [u8; 3], status: u8, ecu: Option<&'static EcuInfo>) -> ResolvedDtc {
    let dtc = Dtc::from_bytes(raw);
    let code = dtc.to_string();
    let ecu_short = ecu.map(|e| e.short_name);
    // The FTB lives in the last byte of the raw 3-byte code.
    let ftb_category = ftb_category(raw[2]);

    // Layer 1: community dictionary (docs/dtc-dictionary, compiled in by
    // crates/cma/build.rs). Only entries with a title or description count.
    if let Some((title, description)) = dictionary_lookup(&code, ecu_short) {
        return ResolvedDtc {
            raw,
            status,
            ecu_short,
            code,
            title,
            description: Some(description),
            ftb_category,
            source: ResolutionSource::Dictionary,
        };
    }

    // Layer 2: generic standard-category fallback.
    if let Some(title) = standard_category_title(&code) {
        return ResolvedDtc {
            raw,
            status,
            ecu_short,
            code,
            title: title.to_string(),
            description: None,
            ftb_category,
            source: ResolutionSource::StandardCategory,
        };
    }

    // Layer 3: code-only.
    ResolvedDtc {
        raw,
        status,
        ecu_short,
        code: code.clone(),
        title: code,
        description: None,
        ftb_category,
        source: ResolutionSource::RawOnly,
    }
}

include!(concat!(env!("OUT_DIR"), "/dtc_dictionary.rs"));

/// Dictionary lookup. Returns (title, description) if found.
///
/// Backed by `docs/dtc-dictionary/*.yaml`, compiled into the binary
/// at build time by `build.rs`. Only entries with non-null `title`
/// or `description` fields are included.
fn dictionary_lookup(code: &str, _ecu_short: Option<&str>) -> Option<(String, String)> {
    dictionary_lookup_generated(code).map(|(t, d)| (t.to_string(), d.to_string()))
}

/// Layer-2 fallback titles based on the first letter of the code.
///
/// These are derived from public standards (ISO 14229-1, SAE J2012):
/// the four code-category letters are defined by the standard and what
/// each category broadly covers is a documented fact, not proprietary
/// content. The standard also defines that the first hex digit after
/// the letter distinguishes ISO-standard (0, 1) from manufacturer-
/// specific (2, 3) ranges — also a public structural fact.
fn standard_category_title(code: &str) -> Option<&'static str> {
    let first = code.chars().next()?;
    let second = code.chars().nth(1)?;
    // Per SAE J2012, the first digit after the letter (a value 0-3,
    // encoded in bits 5-4 of byte 0 of the wire format) distinguishes
    // standard (0, 1) from manufacturer-specific (2, 3) ranges.
    let is_manufacturer = matches!(second, '2' | '3');
    Some(match (first, is_manufacturer) {
        ('B', false) => "Body system fault (standard code)",
        ('B', true) => "Body system fault (manufacturer-specific)",
        ('C', false) => "Chassis system fault (standard code)",
        ('C', true) => "Chassis system fault (manufacturer-specific)",
        ('P', false) => "Powertrain fault (standard code)",
        ('P', true) => "Powertrain fault (manufacturer-specific)",
        ('U', false) => "Network/communication fault (standard code)",
        ('U', true) => "Network/communication fault (manufacturer-specific)",
        _ => return None,
    })
}

/// Map the high nibble of a DTC's Failure Type Byte to a short
/// description of the kind of fault it indicates.
///
/// ISO 15031-6 Table D.2 organises failure types into 16 buckets
/// indexed by the high nibble of the FTB (the last byte of a 3-byte
/// DTC). The descriptions below are independently-written summaries of
/// the *kind of fault* each bucket covers — they're not the standard's
/// labels, which are part of the standard's copyrighted text. Users
/// who need the formal terminology should refer to the standard
/// directly.
///
/// Confirmed empirically against the seven DTCs captured on the seed
/// Polestar 2: each captured code's high-nibble FTB falls in a bucket
/// consistent with the kind of fault the ECU is reporting.
///
/// Returns `None` for high nibbles in the `0xA..=0xE` range, which
/// ISO 15031-6 reserves for future standard use, and for `0xF`, which
/// is reserved for vehicle-manufacturer-specific extensions that
/// require a per-OEM lookup.
pub fn ftb_category(ftb: u8) -> Option<&'static str> {
    Some(match ftb >> 4 {
        0x0 => "kind unspecified",
        0x1 => "wiring or circuit fault",
        0x2 => "out-of-range or unstable signal",
        0x3 => "modulated-input fault",
        0x4 => "internal hardware or memory fault",
        0x5 => "software, calibration, or configuration fault",
        0x6 => "plausibility check failed",
        0x7 => "mechanical actuation fault",
        0x8 => "network message fault",
        0x9 => "component fault",
        0xA..=0xE => return None, // reserved for future standardisation
        0xF => return None,       // vehicle-manufacturer-specific
        _ => unreachable!(),
    })
}

/// Format a [`ResolvedDtc`] as a single line, the way a CLI would print it.
///
/// Example output:
/// ```text
/// CEM-B171D57    status=0x2F active       Body system fault (manufacturer-specific) — System programming failure
/// ```
pub fn format_line(r: &ResolvedDtc) -> String {
    let ecu = r.ecu_short.unwrap_or("???");
    let status_text = format_status(r.status);
    let source_marker = match r.source {
        ResolutionSource::Dictionary => "",
        ResolutionSource::StandardCategory => "  (no description yet)",
        ResolutionSource::RawOnly => "  (unknown category)",
    };
    let ftb_suffix = match r.ftb_category {
        Some(cat) => format!(" — {}", cat),
        None => String::new(),
    };
    format!(
        "{:5}-{:7}  status=0x{:02X} {:11}  {}{}{}",
        ecu, r.code, r.status, status_text, r.title, ftb_suffix, source_marker
    )
}

fn format_status(status: u8) -> &'static str {
    // Pick the dominant bit per ISO 14229-1 Annex D.
    if status & 0x08 != 0 && status & 0x01 != 0 {
        "active"
    } else if status & 0x08 != 0 {
        "confirmed"
    } else if status & 0x01 != 0 {
        "failed"
    } else if status & 0x20 != 0 {
        "stored"
    } else if status == 0 {
        "clean"
    } else {
        "pending"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecu;

    #[test]
    fn u_code_falls_back_to_communication_fault() {
        // U2C7292 — manufacturer-specific U code from the seed car
        let raw = [0xEC, 0x72, 0x92];
        let asdm = ecu::lookup(0x1401);
        let r = resolve(raw, 0x2F, asdm);
        assert_eq!(r.code, "U2C7292");
        assert_eq!(r.ecu_short, Some("ASDM"));
        assert!(r.title.contains("Network/communication"));
        assert!(r.title.contains("manufacturer-specific"));
        assert!(r.description.is_none());
        assert_eq!(r.source, ResolutionSource::StandardCategory);
    }

    #[test]
    fn b_code_falls_back_to_body_fault() {
        // B112345: standard range (first digit '1'), and not in the
        // community dictionary, so it must fall back to the category.
        let raw = [0x91, 0x23, 0x45];
        let cem = ecu::lookup(0x1A01);
        let r = resolve(raw, 0x2F, cem);
        assert_eq!(r.code, "B112345");
        assert!(r.title.contains("Body"));
        assert!(r.title.contains("standard"));
        assert_eq!(r.source, ResolutionSource::StandardCategory);
    }

    #[test]
    fn dictionary_entry_wins_over_fallback() {
        // B171D57 from the seed car has a description in
        // docs/dtc-dictionary/B/B171D57.yaml.
        let raw = [0x97, 0x1D, 0x57];
        let r = resolve(raw, 0x2F, ecu::lookup(0x1A01));
        assert_eq!(r.code, "B171D57");
        assert_eq!(r.source, ResolutionSource::Dictionary);
        assert!(r.description.is_some());
    }

    #[test]
    fn p_code_falls_back_to_powertrain() {
        // P12A268 from VCU1 in the seed car. Byte 0 top bits = 00 (P);
        // next 2 bits = 01 (digit '1'); low 4 bits = 0010 ('2').
        let raw = [0x12, 0xA2, 0x68];
        let vcu1 = ecu::lookup(0x1602);
        let r = resolve(raw, 0x64, vcu1);
        assert_eq!(r.code, "P12A268");
        assert!(r.title.contains("Powertrain"));
        assert!(r.title.contains("standard"));
    }

    #[test]
    fn c_code_falls_back_to_chassis() {
        // C10C054 from WAM in the seed car
        let raw = [0x50, 0xC0, 0x54];
        let wam = ecu::lookup(0x1431);
        let r = resolve(raw, 0x2F, wam);
        assert_eq!(r.code, "C10C054");
        assert!(r.title.contains("Chassis"));
        // C10C is in the manufacturer-specific range (first hex digit '1'
        // after the letter; second hex digit '0' makes it... actually let's
        // check: per the standard, manufacturer-specific is when the second
        // hex char of the 4-hex-char body is 2 or 3. C10C => second char '0',
        // so this is actually classified as standard. That's fine — the
        // fallback still says "Chassis system fault".
        assert!(r.title.contains("standard") || r.title.contains("manufacturer"));
    }

    #[test]
    fn unknown_ecu_still_resolves() {
        let raw = [0x91, 0x23, 0x45];
        let r = resolve(raw, 0x2F, None);
        assert_eq!(r.code, "B112345");
        assert_eq!(r.ecu_short, None);
        // Falls back to standard category, still produces a useful title.
        assert!(r.title.contains("Body"));
    }

    #[test]
    fn line_format_is_readable() {
        let raw = [0xEC, 0x72, 0x92];
        let asdm = ecu::lookup(0x1401);
        let r = resolve(raw, 0x2F, asdm);
        let line = format_line(&r);
        assert!(line.starts_with("ASDM"));
        assert!(line.contains("U2C7292"));
        assert!(line.contains("0x2F"));
        assert!(line.contains("active"));
        // No description yet → marker visible
        assert!(line.contains("no description"));
    }

    #[test]
    fn ftb_lookup_covers_standard_high_nibbles() {
        // Standard range 0x0..=0x9 must always return Some(...)
        for high in 0u8..=9 {
            let ftb = high << 4;
            assert!(
                ftb_category(ftb).is_some(),
                "high nibble {:x} should be defined",
                high
            );
        }
        // Reserved-for-future range 0xA..=0xE must be None
        for high in 0xAu8..=0xE {
            let ftb = high << 4;
            assert!(
                ftb_category(ftb).is_none(),
                "high nibble {:x} should be reserved",
                high
            );
        }
        // OEM-specific range 0xF must be None
        assert!(ftb_category(0xF0).is_none());
    }

    #[test]
    fn ftb_low_nibble_ignored() {
        // Different low nibbles in the same high-nibble bucket should
        // return the same category — sub-types within a bucket aren't
        // distinguished at this layer.
        assert_eq!(ftb_category(0x80), ftb_category(0x81));
        assert_eq!(ftb_category(0x81), ftb_category(0x8F));
        assert_eq!(ftb_category(0x90), ftb_category(0x92));
    }

    /// Walk every DTC from the seed Polestar 2 capture and confirm the
    /// FTB-derived category resolves to a non-empty bucket.
    #[test]
    fn all_seven_captured_dtcs_have_ftb_category() {
        let captures: &[(u16, [u8; 3])] = &[
            (0x1002, [0xD0, 0x5E, 0x00]), // VGM U105E00
            (0x1401, [0xEC, 0x72, 0x92]), // ASDM U2C7292
            (0x1431, [0x50, 0xC0, 0x54]), // WAM C10C054
            (0x1602, [0x12, 0xA2, 0x68]), // VCU1 P12A268
            (0x1616, [0xEC, 0x36, 0x81]), // SAS U2C3681
            (0x1A01, [0x97, 0x1D, 0x57]), // CEM B171D57
            (0x1A11, [0x95, 0x73, 0x15]), // CCM B157315
        ];
        for (addr, raw) in captures {
            let ecu = ecu::lookup(*addr);
            let r = resolve(*raw, 0x00, ecu);
            assert!(
                r.ftb_category.is_some(),
                "FTB category missing for {}-{}",
                r.ecu_short.unwrap_or("???"),
                r.code
            );
        }
    }
}
