//! GNSS status from the TCAM's NMEA 0183 buffer (DID `0xFD44`).
//!
//! On a 2022 Polestar 2 the TCAM (`0x1021`) returns 2048 bytes of raw NMEA
//! sentences from GPS (`GP`), GLONASS (`GL`), Galileo (`GA`) and combined
//! (`GN`) talkers, plus Qualcomm-proprietary `$PQ…` sentences: `GGA`, `RMC`,
//! `GSA`, `GSV`, `VTG` and `GNS`. The buffer starts and ends mid-sentence,
//! so partial sentences and anything failing its checksum are skipped.
//!
//! **This is location data.** Keep it out of shared files and screenshots.

use transport::uds::read_data_by_identifier;
use transport::DiagnosticTransport;

use crate::decode::{decode_gps, GpsFix};

/// TCAM DoIP address.
pub const TCAM: u16 = 0x1021;
/// TCAM DID with the raw NMEA 0183 buffer.
pub const NMEA_DID: u16 = 0xFD44;
/// TCAM DID with the decoded position (see [`decode_gps`]).
pub const POSITION_DID: u16 = 0xFD45;

/// Satellites in view for one constellation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SatellitesInView {
    /// Constellation name, e.g. `"GPS"` or `"Galileo"`.
    pub system: String,
    /// Satellites in view (from the `GSV` sentences).
    pub count: u8,
}

/// GNSS status from one NMEA buffer. Fields are `None` when the buffer
/// held no valid sentence carrying them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GnssStatus {
    /// `GGA` fix quality: 0 = no fix, 1 = GPS, 2 = differential, ….
    pub fix_quality: Option<u8>,
    /// `GSA` fix mode: 1 = no fix, 2 = 2D, 3 = 3D.
    pub fix_mode: Option<u8>,
    /// Satellites used in the fix (`GGA`).
    pub satellites_used: Option<u8>,
    /// Satellites in view per constellation (`GSV`).
    pub satellites_in_view: Vec<SatellitesInView>,
    /// Horizontal dilution of precision (lower is better).
    pub hdop: Option<f32>,
    /// Position dilution of precision.
    pub pdop: Option<f32>,
    /// Vertical dilution of precision.
    pub vdop: Option<f32>,
    /// Latitude, decimal degrees (south negative).
    pub lat: Option<f64>,
    /// Longitude, decimal degrees (west negative).
    pub lon: Option<f64>,
    /// Altitude above mean sea level, m (`GGA`).
    pub altitude_m: Option<f32>,
    /// Ground speed, km/h (`RMC`).
    pub speed_kmh: Option<f32>,
    /// UTC date and time of the fix, `"YYYY-MM-DD HH:MM:SS"` (`RMC`).
    pub utc: Option<String>,
    /// Number of sentences that passed their checksum.
    pub valid_sentences: usize,
    /// Number of complete sentences that failed their checksum.
    pub checksum_errors: usize,
}

impl GnssStatus {
    /// Total satellites in view across constellations.
    pub fn total_in_view(&self) -> u32 {
        self.satellites_in_view.iter().map(|s| s.count as u32).sum()
    }

    /// Short description of the fix, e.g. `"3D fix"` or `"no fix"`.
    pub fn fix_text(&self) -> &'static str {
        match (self.fix_mode, self.fix_quality) {
            (Some(3), _) => "3D fix",
            (Some(2), _) => "2D fix",
            (_, Some(q)) if q > 0 => "fix",
            (Some(1), _) | (_, Some(0)) => "no fix",
            _ => "unknown",
        }
    }
}

fn system_name(talker: &str) -> &'static str {
    match talker {
        "GP" => "GPS",
        "GL" => "GLONASS",
        "GA" => "Galileo",
        "GB" | "BD" => "BeiDou",
        "GQ" | "QZ" | "PQ" => "QZSS",
        "GN" => "combined",
        _ => "other",
    }
}

/// `ddmm.mmmm` + hemisphere → signed decimal degrees.
fn coord(value: &str, hemi: &str, deg_digits: usize) -> Option<f64> {
    if value.len() < deg_digits + 2 {
        return None;
    }
    let deg: f64 = value[..deg_digits].parse().ok()?;
    let min: f64 = value[deg_digits..].parse().ok()?;
    let v = deg + min / 60.0;
    match hemi {
        "N" | "E" => Some(v),
        "S" | "W" => Some(-v),
        _ => None,
    }
}

fn checksum_ok(body: &str, hex: &str) -> bool {
    let sum = body.bytes().fold(0u8, |a, b| a ^ b);
    u8::from_str_radix(hex.get(..2).unwrap_or(""), 16) == Ok(sum)
}

/// Parse an NMEA buffer into a [`GnssStatus`]. Later sentences of the same
/// type override earlier ones; `GSV` counts are kept per talker.
pub fn parse_nmea(buf: &[u8]) -> GnssStatus {
    let text = String::from_utf8_lossy(buf);
    let mut st = GnssStatus::default();
    let mut in_view: Vec<(String, u8)> = Vec::new();

    for raw in text.split('$').skip(1) {
        // A complete sentence is `body*hh` before the line end.
        let line = raw.split(['\r', '\n']).next().unwrap_or("");
        let Some((body, hex)) = line.split_once('*') else {
            continue;
        };
        if hex.len() < 2 {
            continue; // cut off at the end of the buffer
        }
        // NMEA is ASCII; anything else is a corrupt fragment (and would
        // break the byte-offset slicing below).
        if !line.is_ascii() {
            st.checksum_errors += 1;
            continue;
        }
        if !checksum_ok(body, hex) {
            st.checksum_errors += 1;
            continue;
        }
        st.valid_sentences += 1;
        let f: Vec<&str> = body.split(',').collect();
        let Some(tag) = f.first() else { continue };
        if tag.len() < 5 {
            continue;
        }
        let (talker, kind) = tag.split_at(tag.len() - 3);
        let field = |i: usize| f.get(i).copied().unwrap_or("");
        match kind {
            "GGA" => {
                st.fix_quality = field(6).parse().ok().or(st.fix_quality);
                st.satellites_used = field(7).parse().ok().or(st.satellites_used);
                st.hdop = field(8).parse().ok().or(st.hdop);
                st.altitude_m = field(9).parse().ok().or(st.altitude_m);
                if let (Some(lat), Some(lon)) =
                    (coord(field(2), field(3), 2), coord(field(4), field(5), 3))
                {
                    st.lat = Some(lat);
                    st.lon = Some(lon);
                }
            }
            "RMC" => {
                if field(2) == "A" {
                    if let (Some(lat), Some(lon)) =
                        (coord(field(3), field(4), 2), coord(field(5), field(6), 3))
                    {
                        st.lat = Some(lat);
                        st.lon = Some(lon);
                    }
                }
                if let Ok(knots) = field(7).parse::<f32>() {
                    st.speed_kmh = Some(knots * 1.852);
                }
                let (t, d) = (field(1), field(9));
                if t.len() >= 6 && d.len() == 6 {
                    st.utc = Some(format!(
                        "20{}-{}-{} {}:{}:{}",
                        &d[4..6],
                        &d[2..4],
                        &d[0..2],
                        &t[0..2],
                        &t[2..4],
                        &t[4..6]
                    ));
                }
            }
            "GSA" => {
                st.fix_mode = field(2).parse().ok().or(st.fix_mode);
                st.pdop = field(15).parse().ok().or(st.pdop);
                st.hdop = st.hdop.or_else(|| field(16).parse().ok());
                // NMEA 4.1 appends a system id after VDOP; take the number before `*`.
                st.vdop = field(17).parse().ok().or(st.vdop);
            }
            "GSV" => {
                if let Ok(n) = field(3).parse::<u8>() {
                    let name = system_name(talker).to_string();
                    match in_view.iter_mut().find(|(s, _)| *s == name) {
                        Some(e) => e.1 = n,
                        None => in_view.push((name, n)),
                    }
                }
            }
            _ => {}
        }
    }
    st.satellites_in_view = in_view
        .into_iter()
        .filter(|(s, _)| s != "combined" && s != "other")
        .map(|(system, count)| SatellitesInView { system, count })
        .collect();
    st
}

/// Read and parse the NMEA buffer; `None` if the TCAM doesn't answer.
pub fn read_gnss<T: DiagnosticTransport>(t: &mut T) -> Option<GnssStatus> {
    read_data_by_identifier(t, TCAM, NMEA_DID)
        .ok()
        .map(|d| parse_nmea(&d))
}

/// Read the decoded position (`0xFD45`); `None` if unavailable.
pub fn read_position<T: DiagnosticTransport>(t: &mut T) -> Option<GpsFix> {
    read_data_by_identifier(t, TCAM, POSITION_DID)
        .ok()
        .and_then(|d| decode_gps(&d).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wrap a sentence body with `$`, checksum and CRLF.
    fn s(body: &str) -> String {
        let sum = body.bytes().fold(0u8, |a, b| a ^ b);
        format!("${body}*{sum:02X}\r\n")
    }

    /// A buffer like the TCAM's: starts and ends mid-sentence. Made-up
    /// position (0.5° N, 0.5° E), not from any car.
    fn buffer() -> Vec<u8> {
        let mut b = String::from("3,1.8,0.9,1.5,1*3A\r\n"); // tail of a previous sentence
        b += &s("GPGSV,3,1,11,01,40,083,46,02,17,308,44,12,07,344,39,14,22,228,45");
        b += &s("GLGSV,2,1,07,65,30,045,40,66,55,120,42,72,10,300,35,73,05,210,30");
        b += &s("GAGSV,2,1,06,02,45,100,41,07,20,200,38,11,60,300,44,19,15,050,36");
        b += &s("GNGSA,A,3,01,02,12,14,65,66,,,,,,,1.8,0.9,1.5,1");
        b += &s("GPGGA,123519.00,0030.0000,N,00030.0000,E,1,12,0.9,31.2,M,47.0,M,,");
        b += &s("GPRMC,123519.00,A,0030.0000,N,00030.0000,E,0.00,,211126,,,A");
        b += "$GPGGA,123520.00,0030.0000,N,00030.0000,E,1,12,0.9,31.2,M,47.0,M,,*FF\r\n"; // bad checksum
        b += "$GPVTG,,T,,M,0.0"; // cut off at the end
        b.into_bytes()
    }

    #[test]
    fn parses_status_from_buffer() {
        let st = parse_nmea(&buffer());
        assert_eq!(st.fix_quality, Some(1));
        assert_eq!(st.fix_mode, Some(3));
        assert_eq!(st.fix_text(), "3D fix");
        assert_eq!(st.satellites_used, Some(12));
        assert_eq!(st.hdop, Some(0.9));
        assert_eq!(st.pdop, Some(1.8));
        assert_eq!(st.vdop, Some(1.5));
        assert!((st.lat.unwrap() - 0.5).abs() < 1e-9);
        assert!((st.lon.unwrap() - 0.5).abs() < 1e-9);
        assert_eq!(st.altitude_m, Some(31.2));
        assert_eq!(st.speed_kmh, Some(0.0));
        assert_eq!(st.utc.as_deref(), Some("2026-11-21 12:35:19"));
        assert_eq!(st.total_in_view(), 11 + 7 + 6);
        assert_eq!(
            st.satellites_in_view[1],
            SatellitesInView {
                system: "GLONASS".into(),
                count: 7
            }
        );
        assert_eq!(st.valid_sentences, 6);
        assert_eq!(st.checksum_errors, 1);
    }

    #[test]
    fn southern_and_western_hemispheres_are_negative() {
        let b = s("GPGGA,000000,3345.0000,S,07030.0000,W,1,08,1.1,500.0,M,,M,,");
        let st = parse_nmea(b.as_bytes());
        assert!((st.lat.unwrap() + 33.75).abs() < 1e-9);
        assert!((st.lon.unwrap() + 70.5).abs() < 1e-9);
    }

    #[test]
    fn non_ascii_fragments_with_a_valid_checksum_do_not_panic() {
        // The tag ends in a multi-byte character, so slicing it at
        // len - 3 would split the character.
        let body = "GPG\u{FFFD},1,2";
        let sum = body.bytes().fold(0u8, |a, b| a ^ b);
        let buf = format!("${body}*{sum:02X}\r\n");
        let st = parse_nmea(buf.as_bytes());
        assert_eq!(st.valid_sentences, 0);
        assert_eq!(st.checksum_errors, 1);
    }

    #[test]
    fn no_fix_and_garbage() {
        let b = s("GPGGA,,,,,,0,00,,,M,,M,,") + &s("GNGSA,A,1,,,,,,,,,,,,,,,");
        let st = parse_nmea(b.as_bytes());
        assert_eq!(st.fix_text(), "no fix");
        assert_eq!(st.lat, None);
        let junk = parse_nmea(&[0xFF, 0x00, b'$', b'G', 0x01]);
        assert_eq!(junk, GnssStatus::default());
    }

    // read_gnss asks only TCAM 0xFD44 and parses the buffer; None if refused.
    #[test]
    fn reads_gnss_from_the_tcam_only() {
        let mut bus = crate::testbus::TestBus::new().with(TCAM, NMEA_DID, buffer());
        let st = read_gnss(&mut bus).unwrap();
        assert_eq!(st.fix_text(), "3D fix");
        assert_eq!(st.satellites_used, Some(12));
        assert_eq!(bus.requests, vec![(TCAM, vec![NMEA_DID])]);
        assert!(bus.max_in_flight <= 1);
        assert_eq!(read_gnss(&mut crate::testbus::TestBus::new()), None);
    }

    // read_position asks only TCAM 0xFD45; an all-zero (0/0) fix decodes, garbage doesn't.
    #[test]
    fn reads_position_from_the_tcam_only() {
        // Placeholder fix: 0/0, 12.5 m, metadata 00 03, then the timestamp.
        let mut raw = [0f32, 0.0, 12.5, 15.0]
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect::<Vec<u8>>();
        raw.extend_from_slice(&[0x00, 0x03]);
        raw.extend_from_slice(b"2026-11-22 12:00:00");
        let mut bus = crate::testbus::TestBus::new().with(TCAM, POSITION_DID, raw);
        let fix = read_position(&mut bus).unwrap();
        assert_eq!((fix.lat, fix.lon, fix.asl_m), (0.0, 0.0, 12.5));
        assert_eq!(fix.timestamp, "2026-11-22 12:00:00");
        assert_eq!(bus.requests, vec![(TCAM, vec![POSITION_DID])]);
        assert!(bus.max_in_flight <= 1);
        let mut short = crate::testbus::TestBus::new().with(TCAM, POSITION_DID, [0u8; 3]);
        assert!(read_position(&mut short).is_none(), "undecodable");
        assert!(
            read_position(&mut crate::testbus::TestBus::new()).is_none(),
            "refused"
        );
    }
}
