//! TCAM (telematics) connectivity: backend, message broker, ping results,
//! logged failsafe concerns and modem firmware.
//!
//! Found in a TCAM sweep of a 2022 Polestar 2 (2026-11-21); all readable
//! text:
//!
//! | DID | Content |
//! |---|---|
//! | `0x4648` | backend URL, then NUL-separated `EntryPoint:STATUS‖Time:…`, `Features:STATUS‖Time:…` and the enabled feature list (`A‖B‖…`) |
//! | `0x464F` | `<BROKER:url:STATE><TOPIC:name:STATE>…` |
//! | `0x469B` | JSON: ping results per APN (response times in ms, −1000 = no answer; RSRP; hex unix time) |
//! | `0x4733` | JSON: logged failsafe concerns with hex unix times. Also holds SIM/network country codes, so only the concern and time are taken. |
//! | `0xCF48` | modem firmware text |
//!
//! The identifiers (ICCID, IMSI, IMEI, EID, phone number) and the network
//! detail blocks (registration incl. cell ID, connectivity, network status)
//! are read too, as [`TcamStatus::identifiers`](crate::tcam::TcamStatus::identifiers) and
//! [`TcamStatus::details`](crate::tcam::TcamStatus::details),
//! for the viewer's own screen; sweeps redact them
//! ([`crate::sweep::PRIVATE_DIDS`]). Position data is not read here.

use crate::bus::Bus;
use crate::fastread::BatchReader;

/// Telematics module.
pub const TCAM: u16 = 0x1021;
/// Backend connection status and feature list.
pub const BACKEND_DID: u16 = 0x4648;
/// Message broker connection and topic subscriptions.
pub const BROKER_DID: u16 = 0x464F;
/// Ping results per APN.
pub const PING_DID: u16 = 0x469B;
/// Failsafe concern log (also holds SIM country codes; only concerns are taken).
pub const FAILSAFE_DID: u16 = 0x4733;
/// Modem firmware.
pub const MODEM_FW_DID: u16 = 0xCF48;

/// Identifiers, all ASCII text: `(DID, label)`.
pub const IDENTIFIER_DIDS: [(u16, &str); 5] = [
    (0x45FD, "SIM card number (ICCID)"),
    (0x4600, "SIM subscriber ID (IMSI)"),
    (0xCF05, "Modem IMEI"),
    (0xD085, "eSIM ID (EID)"),
    (0xA009, "Phone number"),
];

/// JSON detail blocks: `(DID, title)`.
pub const DETAIL_DIDS: [(u16, &str); 4] = [
    (0x4682, "Connectivity"),
    (0x4659, "Network registration rejects"),
    (0x4733, "Network failsafe status"),
    (PING_DID, "Ping results"),
];

/// Other short text readings, meaning not confirmed: `(DID, label)`.
pub const OTHER_TEXT_DIDS: [(u16, &str); 5] = [
    (0x462E, "Time (0x462E)"),
    (0x462F, "Time (0x462F)"),
    (0x4630, "Time (0x4630)"),
    (0x4653, "Country code (0x4653)"),
    (0x9024, "Modem software (0x9024)"),
];

/// One JSON detail block flattened into rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailBlock {
    /// Source DID.
    pub did: u16,
    /// Title for display.
    pub title: String,
    /// `(key path, value)` rows in the block's order; hex `time-stamp`
    /// values get their UTC time appended.
    pub rows: Vec<(String, String)>,
}

/// A status with the time it was logged, e.g. `SUCCESS` at `2026-11-20 16:42:01`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedStatus {
    /// Status as logged.
    pub status: String,
    /// Time as logged (the unit's own text, presumably UTC).
    pub time: Option<String>,
}

/// Backend registration (`0x4648`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Backend {
    /// Backend URL.
    pub url: Option<String>,
    /// Entry-point lookup.
    pub entry_point: Option<TimedStatus>,
    /// Feature download.
    pub features_status: Option<TimedStatus>,
    /// Enabled connected-car features.
    pub features: Vec<String>,
}

/// Message broker connection (`0x464F`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Broker {
    /// Broker URL (`ssl://host:port`).
    pub url: Option<String>,
    /// Connection state, e.g. `CONNECTED`.
    pub state: Option<String>,
    /// Topics in `SUBSCRIBED` state.
    pub topics_subscribed: usize,
    /// All topics listed.
    pub topics_total: usize,
}

/// Latest ping result for one APN (`0x469B`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ping {
    /// APN name as logged, e.g. `B2B-DNS-IP`.
    pub apn: String,
    /// Response time of the first ping, ms; `None` = no answer.
    pub response_ms: Option<u32>,
    /// Signal power (RSRP), dBm.
    pub rsrp_dbm: Option<i32>,
    /// Unix time of the result.
    pub unix: Option<u64>,
}

impl Ping {
    /// Whether a ping result is recorded at all.
    pub fn recorded(&self) -> bool {
        self.unix.is_some() || self.response_ms.is_some() || self.rsrp_dbm.is_some()
    }

    /// Short result text: "144 ms", "no answer" or "no pings recorded".
    pub fn result_text(&self) -> String {
        match self.response_ms {
            Some(ms) => format!("{ms} ms"),
            None if self.recorded() => "no answer".to_string(),
            None => "no pings recorded".to_string(),
        }
    }
}

/// One logged failsafe concern (`0x4733`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailsafeConcern {
    /// Concern as logged, e.g. `FAILSAFE_CONCERN_MODEM_FAILURE`.
    pub concern: String,
    /// Unix time it was logged.
    pub unix: Option<u64>,
}

/// Everything the TCAM connectivity view shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TcamStatus {
    /// Backend registration.
    pub backend: Backend,
    /// Message broker.
    pub broker: Broker,
    /// Latest ping per APN.
    pub pings: Vec<Ping>,
    /// Logged failsafe concerns, newest first.
    pub failsafe: Vec<FailsafeConcern>,
    /// Modem firmware.
    pub modem_firmware: Option<String>,
    /// Identifiers `(label, value)`: ICCID, IMSI, IMEI, EID, phone number.
    pub identifiers: Vec<(String, String)>,
    /// Network detail blocks, flattened.
    pub details: Vec<DetailBlock>,
    /// Other short text readings `(label, value)`.
    pub other: Vec<(String, String)>,
}

/// Flatten a JSON-ish text block (a JSON value, or `"Title" : [...]`
/// without the outer braces) into `(key path, value)` rows. Empty if it
/// doesn't parse.
pub fn flatten_json_block(data: &[u8]) -> Vec<(String, String)> {
    let text = segments(data).into_iter().next().unwrap_or_default();
    let value = serde_json::from_str::<serde_json::Value>(&text)
        .or_else(|_| serde_json::from_str::<serde_json::Value>(&format!("{{{text}}}")));
    let mut rows = Vec::new();
    if let Ok(v) = value {
        flatten(&v, String::new(), &mut rows);
    }
    rows
}

fn flatten(v: &serde_json::Value, path: String, out: &mut Vec<(String, String)>) {
    let join = |p: &str, k: &str| {
        if p.is_empty() {
            k.to_string()
        } else {
            format!("{p} › {k}")
        }
    };
    match v {
        serde_json::Value::Object(m) => {
            for (k, v) in m {
                flatten(v, join(&path, k), out);
            }
        }
        serde_json::Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                let p = if a.len() > 1 {
                    join(&path, &format!("#{}", i + 1))
                } else {
                    path.clone()
                };
                flatten(v, p, out);
            }
        }
        serde_json::Value::String(s) => {
            let shown = if path.ends_with("time-stamp") {
                match u64::from_str_radix(s, 16) {
                    Ok(t) if t > 0 => format!("{s} ({})", crate::ihu::format_utc(t)),
                    _ => s.clone(),
                }
            } else {
                s.clone()
            };
            out.push((path, shown));
        }
        other => out.push((path, other.to_string())),
    }
}

fn segments(data: &[u8]) -> Vec<String> {
    data.split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn timed(s: &str, prefix: &str) -> Option<TimedStatus> {
    let rest = s.strip_prefix(prefix)?.strip_prefix(':')?;
    let mut parts = rest.split("||");
    let status = parts.next()?.trim().to_string();
    let time = parts
        .find_map(|p| p.strip_prefix("Time:"))
        .map(|t| t.trim().to_string());
    Some(TimedStatus { status, time })
}

/// Parse `0x4648`.
pub fn parse_backend(data: &[u8]) -> Backend {
    let mut b = Backend::default();
    for s in segments(data) {
        if s.starts_with("http") {
            b.url = Some(s);
        } else if let Some(t) = timed(&s, "EntryPoint") {
            b.entry_point = Some(t);
        } else if let Some(t) = timed(&s, "Features") {
            b.features_status = Some(t);
        } else if s.contains("||") {
            b.features = s
                .split("||")
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .map(str::to_string)
                .collect();
        }
    }
    b
}

/// Parse `0x464F`: `<BROKER:url:STATE><TOPIC:name:STATE>…`.
pub fn parse_broker(data: &[u8]) -> Broker {
    let mut b = Broker::default();
    let text = segments(data).join("");
    for item in text
        .split('<')
        .filter_map(|s| s.strip_suffix('>').or_else(|| s.split('>').next()))
    {
        let Some((kind, rest)) = item.split_once(':') else {
            continue;
        };
        let Some((name, state)) = rest.rsplit_once(':') else {
            continue;
        };
        match kind {
            "BROKER" => {
                b.url = Some(name.to_string());
                b.state = Some(state.to_string());
            }
            "TOPIC" => {
                b.topics_total += 1;
                if state == "SUBSCRIBED" {
                    b.topics_subscribed += 1;
                }
            }
            _ => {}
        }
    }
    b
}

fn hex_time(v: Option<&serde_json::Value>) -> Option<u64> {
    u64::from_str_radix(v?.as_str()?, 16)
        .ok()
        .filter(|&t| t > 0)
}

fn num(v: Option<&serde_json::Value>) -> Option<i64> {
    let v = v?;
    v.as_i64().or_else(|| v.as_str()?.trim().parse().ok())
}

/// Parse `0x469B`: the latest result per APN.
pub fn parse_pings(data: &[u8]) -> Vec<Ping> {
    let text = segments(data).into_iter().next().unwrap_or_default();
    let Ok(serde_json::Value::Array(apns)) = serde_json::from_str::<serde_json::Value>(&text)
    else {
        return Vec::new();
    };
    apns.iter()
        .filter_map(|a| {
            let apn = a.get("APN")?.as_str()?.to_string();
            // An empty list (e.g. after the car has slept) is kept as an APN
            // with no result.
            let Some(latest) = a
                .get("Ping Info")?
                .as_array()?
                .iter()
                .max_by_key(|p| hex_time(p.get("time-stamp")))
            else {
                return Some(Ping {
                    apn,
                    response_ms: None,
                    rsrp_dbm: None,
                    unix: None,
                });
            };
            Some(Ping {
                apn,
                response_ms: num(latest.get("response-time-1"))
                    .filter(|&ms| ms >= 0)
                    .map(|ms| ms as u32),
                rsrp_dbm: num(latest.get("rsrp")).map(|r| r as i32),
                unix: hex_time(latest.get("time-stamp")),
            })
        })
        .collect()
}

/// Parse `0x4733`, taking only each concern and its time (the block also
/// holds SIM/network country codes, which are ignored). Newest first.
pub fn parse_failsafe(data: &[u8]) -> Vec<FailsafeConcern> {
    let text = segments(data).join("\n");
    // Not always a single JSON value, so scan for the keys in order.
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("\"concern\"") {
        rest = &rest[i + 9..];
        let Some(concern) = quoted_value(rest) else {
            continue;
        };
        let next = rest.find("\"concern\"").unwrap_or(rest.len());
        let unix = rest[..next]
            .find("\"time-stamp\"")
            .and_then(|j| quoted_value(&rest[j + 12..]))
            .and_then(|h| u64::from_str_radix(&h, 16).ok());
        out.push(FailsafeConcern { concern, unix });
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.unix));
    out
}

/// The string after `: "` up to the closing quote, skipping whitespace.
fn quoted_value(s: &str) -> Option<String> {
    let s = s
        .trim_start()
        .strip_prefix(':')?
        .trim_start()
        .strip_prefix('"')?;
    Some(s[..s.find('"')?].to_string())
}

/// Read the TCAM connectivity status. `None` if the TCAM answers none of it.
pub fn read_tcam<B: Bus>(bus: &mut B) -> Option<TcamStatus> {
    let dids = [
        BACKEND_DID,
        BROKER_DID,
        PING_DID,
        FAILSAFE_DID,
        MODEM_FW_DID,
    ]
    .into_iter()
    .chain(IDENTIFIER_DIDS.iter().map(|&(d, _)| d))
    .chain(DETAIL_DIDS.iter().map(|&(d, _)| d))
    .chain(OTHER_TEXT_DIDS.iter().map(|&(d, _)| d));
    let mut seen = std::collections::BTreeSet::new();
    let v = BatchReader::new(dids.filter(|d| seen.insert(*d)).map(|d| (TCAM, d)))
        .with_composites(false)
        .read(bus);
    if v.is_empty() {
        return None;
    }
    let get = |did: u16| v.get(&(TCAM, did));
    Some(TcamStatus {
        backend: get(BACKEND_DID)
            .map(|d| parse_backend(d))
            .unwrap_or_default(),
        broker: get(BROKER_DID).map(|d| parse_broker(d)).unwrap_or_default(),
        pings: get(PING_DID).map(|d| parse_pings(d)).unwrap_or_default(),
        failsafe: get(FAILSAFE_DID)
            .map(|d| parse_failsafe(d))
            .unwrap_or_default(),
        modem_firmware: get(MODEM_FW_DID)
            .map(|d| segments(d).join(" · "))
            .filter(|s| !s.is_empty()),
        identifiers: text_rows(&IDENTIFIER_DIDS, &get),
        details: DETAIL_DIDS
            .iter()
            .filter_map(|&(did, title)| {
                let rows = flatten_json_block(get(did)?);
                (!rows.is_empty()).then(|| DetailBlock {
                    did,
                    title: title.to_string(),
                    rows,
                })
            })
            .collect(),
        other: text_rows(&OTHER_TEXT_DIDS, &get),
    })
}

fn text_rows<'a>(
    dids: &[(u16, &str)],
    get: &impl Fn(u16) -> Option<&'a Vec<u8>>,
) -> Vec<(String, String)> {
    dids.iter()
        .filter_map(|&(did, label)| {
            let t = segments(get(did)?).join(" ");
            (!t.is_empty() && t.chars().all(|c| !c.is_control())).then(|| (label.to_string(), t))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Same shapes as the car's blocks; hosts, IPs and values invented.

    #[test]
    fn parses_backend_status_and_features() {
        let mut d = b"https://backend.example\0EntryPoint:SUCCESS||Time:2026-11-20 16:42:01\0\
Features:SUCCESS||Time:2026-11-20 16:42:02\0CarAccess||DigitalTwin||PhoneAsKeyFeature||\0"
            .to_vec();
        d.resize(900, 0);
        let b = parse_backend(&d);
        assert_eq!(b.url.as_deref(), Some("https://backend.example"));
        let ep = b.entry_point.unwrap();
        assert_eq!(ep.status, "SUCCESS");
        assert_eq!(ep.time.as_deref(), Some("2026-11-20 16:42:01"));
        assert_eq!(
            b.features_status.unwrap().time.as_deref(),
            Some("2026-11-20 16:42:02")
        );
        assert_eq!(
            b.features,
            ["CarAccess", "DigitalTwin", "PhoneAsKeyFeature"]
        );
    }

    #[test]
    fn parses_broker_and_topics() {
        let d = b"<BROKER:ssl://broker.example:8883:CONNECTED><TOPIC:A/B:SUBSCRIBED><TOPIC:A/C:SUBSCRIBED><TOPIC:D:PENDING>\0\0";
        let b = parse_broker(d);
        assert_eq!(b.url.as_deref(), Some("ssl://broker.example:8883"));
        assert_eq!(b.state.as_deref(), Some("CONNECTED"));
        assert_eq!((b.topics_subscribed, b.topics_total), (2, 3));
    }

    #[test]
    fn takes_the_latest_ping_per_apn() {
        let d = br#"[
	{ "APN" : "APN-ONE", "Ping Info" : [
		{ "ip-addr" : "192.0.2.1", "response-time-1" : "144", "rsrp" : "-100", "time-stamp" : "6b017c8c" },
		{ "response-time-1" : "-1000", "rsrp" : "-99", "time-stamp" : "6b0162c7" } ] },
	{ "APN" : "APN-TWO", "Ping Info" : [
		{ "response-time-1" : "-1000", "rsrp" : "-101", "time-stamp" : "6b017c8d" } ] }
]"#;
        let p = parse_pings(d);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].response_ms, Some(144));
        assert_eq!(p[0].rsrp_dbm, Some(-100));
        assert_eq!(p[0].unix, Some(0x6b01_7c8c));
        assert_eq!(p[1].response_ms, None, "-1000 = no answer");
        assert!(parse_pings(b"not json").is_empty());
        assert_eq!(p[0].result_text(), "144 ms");
        assert_eq!(p[1].result_text(), "no answer");
        let empty = parse_pings(br#"[ { "APN" : "APN-ONE", "Ping Info" : [] } ]"#);
        assert_eq!(empty.len(), 1, "an APN with no pings is kept");
        assert_eq!(empty[0].result_text(), "no pings recorded");
    }

    #[test]
    fn flattens_detail_blocks() {
        let d = br#""Connectivity Info" : [ { "apn0" : "apn.example", "apn0-connection-state" : "CONNECTED", "time-stamp" : "69b2dca3" } ]"#;
        let rows = flatten_json_block(d);
        assert_eq!(
            rows[0],
            (
                "Connectivity Info › apn0".to_string(),
                "apn.example".to_string()
            )
        );
        assert_eq!(rows[1].1, "CONNECTED");
        assert_eq!(rows[2].1, "69b2dca3 (2026-03-12 15:32 UTC)");
        let two = flatten_json_block(br#"[ { "a" : 1 }, { "a" : 2 } ]"#);
        assert_eq!(
            two,
            [
                ("#1 › a".to_string(), "1".to_string()),
                ("#2 › a".to_string(), "2".to_string())
            ]
        );
        assert!(flatten_json_block(b" ").is_empty());
    }

    #[test]
    fn takes_only_concerns_and_times_from_the_failsafe_log() {
        let d = br#""NFRM Status" : [
	{ "concern" : "FAILSAFE_CONCERN_MODEM_FAILURE", "concern-rcc" : 255, "sim-mcc" : "000", "time-stamp" : "69140417" },
	{ "concern" : "FAILSAFE_CONCERN_OTHER", "sim-mcc" : "000", "time-stamp" : "69b2dca3" } ]"#;
        let f = parse_failsafe(d);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].concern, "FAILSAFE_CONCERN_OTHER", "newest first");
        assert_eq!(f[0].unix, Some(0x69b2_dca3));
        assert_eq!(f[1].concern, "FAILSAFE_CONCERN_MODEM_FAILURE");
        assert!(parse_failsafe(b"").is_empty());
    }

    // Reads only the TCAM's listed DIDs (each once) and decodes them; invented values.
    #[test]
    fn reads_tcam_status_from_the_tcam_only() {
        let mut bus = crate::testbus::TestBus::new()
            .with(
                TCAM,
                BROKER_DID,
                b"<BROKER:ssl://broker.example:8883:CONNECTED><TOPIC:A:SUBSCRIBED>\0".to_vec(),
            )
            .with(TCAM, MODEM_FW_DID, b"FW-1.0\0BUILD-2\0".to_vec())
            .with(TCAM, 0xCF05, b"000000000000000".to_vec())
            .with(
                TCAM,
                0x4682,
                br#"[ { "apn0-connection-state" : "CONNECTED" } ]"#.to_vec(),
            );
        let st = read_tcam(&mut bus).unwrap();
        assert_eq!(st.broker.state.as_deref(), Some("CONNECTED"));
        assert_eq!(st.broker.topics_subscribed, 1);
        assert_eq!(st.modem_firmware.as_deref(), Some("FW-1.0 · BUILD-2"));
        assert_eq!(
            st.identifiers,
            [("Modem IMEI".to_string(), "000000000000000".to_string())]
        );
        assert_eq!(st.details.len(), 1);
        assert_eq!(st.details[0].did, 0x4682);
        assert!(st.pings.is_empty() && st.failsafe.is_empty());
        // Every listed DID asked once, nothing else, nothing to other ECUs.
        let mut expected: Vec<u16> = [
            BACKEND_DID,
            BROKER_DID,
            PING_DID,
            FAILSAFE_DID,
            MODEM_FW_DID,
        ]
        .into_iter()
        .chain(
            IDENTIFIER_DIDS
                .iter()
                .chain(&DETAIL_DIDS)
                .chain(&OTHER_TEXT_DIDS)
                .map(|&(d, _)| d),
        )
        .collect();
        expected.sort_unstable();
        expected.dedup();
        let mut asked: Vec<u16> = bus
            .requests
            .iter()
            .flat_map(|(e, ds)| {
                assert_eq!(*e, TCAM);
                ds.clone()
            })
            .collect();
        asked.sort_unstable();
        assert_eq!(asked, expected, "each DID exactly once");
        assert!(bus.max_in_flight <= crate::bus::SAFE_MAX_IN_FLIGHT);
        assert_eq!(
            read_tcam(&mut crate::testbus::TestBus::new()),
            None,
            "TCAM silent"
        );
    }
}
