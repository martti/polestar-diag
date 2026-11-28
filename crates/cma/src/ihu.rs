//! Infotainment head unit (IHU): software identity and update history.
//!
//! Found in a full IHU sweep of a 2022 Polestar 2 (2026-11-21) and matched
//! against the fields another tool shows in public screenshots:
//!
//! | DID | Content |
//! |---|---|
//! | `0xDA00` | software build, e.g. `ARTINFO.TAB.0-…` |
//! | `0xDA01` | finished starting (`01` = yes) |
//! | `0xDA02` | Android build fingerprint (`brand/product/device:RELEASE/ID/…`) |
//! | `0xDA03` | build type (`user`) |
//! | `0xDA04` | Android security patch level (`YYYY-MM-DD`) |
//! | `0xDA05` | a version string (`12.0`); meaning unconfirmed |
//! | `0xDA06` | hardware type (`DAB`) |
//! | `0xD058` | byte 0 probably the storage (eMMC) wear estimate A |
//! | `0xD900` | update-order log, `epoch:order-id:state` entries |

use crate::bus::Bus;
use crate::fastread::BatchReader;

/// Infotainment head unit.
pub const IHU: u16 = 0x1201;
/// Update-order log.
pub const UPDATE_LOG_DID: u16 = 0xD900;
/// Storage wear block (byte 0 probably eMMC life-time estimate A).
pub const STORAGE_WEAR_DID: u16 = 0xD058;

const TEXT_DIDS: [u16; 7] = [0xDA00, 0xDA01, 0xDA02, 0xDA03, 0xDA04, 0xDA05, 0xDA06];

/// What the IHU reports about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IhuInfo {
    /// Software build (`0xDA00`).
    pub build: Option<String>,
    /// Whether the unit has finished starting (`0xDA01`).
    pub finished_starting: Option<bool>,
    /// Android build fingerprint (`0xDA02`).
    pub fingerprint: Option<String>,
    /// Build type, e.g. "user" (`0xDA03`).
    pub build_type: Option<String>,
    /// Android security patch level, `YYYY-MM-DD` (`0xDA04`).
    pub patch_level: Option<String>,
    /// Version string of unconfirmed meaning (`0xDA05`).
    pub version_da05: Option<String>,
    /// Hardware type, e.g. "DAB" (`0xDA06`).
    pub hardware_type: Option<String>,
    /// Raw storage wear estimate A (eMMC encoding; unconfirmed source).
    pub storage_wear_a: Option<u8>,
    /// Update-order log, oldest first.
    pub updates: Vec<UpdateEntry>,
}

impl IhuInfo {
    /// Android release from the fingerprint's `device:RELEASE/` field,
    /// e.g. "13".
    pub fn android_release(&self) -> Option<String> {
        let f = self.fingerprint.as_deref()?;
        let after = f.split(':').nth(1)?;
        let release = after.split('/').next()?;
        (!release.is_empty() && release.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .then(|| release.to_string())
    }

    /// The update log grouped into orders, oldest first.
    pub fn orders(&self) -> Vec<UpdateOrder> {
        group_orders(&self.updates)
    }
}

/// Text of a storage wear estimate in the eMMC life-time encoding
/// (`0x01` = 0–10 % of life used … `0x0A` = 90–100 %, `0x0B` = exceeded).
pub fn wear_text(code: u8) -> Option<String> {
    match code {
        0x01..=0x0A => Some(format!(
            "{}–{} % of estimated life used",
            (code - 1) * 10,
            code * 10
        )),
        0x0B => Some("estimated life exceeded".to_string()),
        _ => None,
    }
}

/// One entry of the update-order log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateEntry {
    /// Unix time, seconds.
    pub unix: u64,
    /// Order ID; `None` for entries outside an order (`NO_ASSIGNMENT`).
    pub order: Option<String>,
    /// State as logged, e.g. `INSTALLATION_SUCCESSFUL`.
    pub state: String,
}

impl UpdateEntry {
    /// Whether the state reports a failure (`…_FAILED`).
    pub fn is_failure(&self) -> bool {
        self.state.contains("FAILED")
    }

    /// Plain-words label for the state; unknown states as logged.
    pub fn label(&self) -> String {
        match self.state.as_str() {
            "COMMISSIONING" => "Order received".into(),
            "DOWNLOAD_PENDING" => "Download pending".into(),
            "DOWNLOADING" => "Downloading".into(),
            "DOWNLOADED" => "Downloaded".into(),
            "INSTALLATION_SCHEDULED_BEFORE_SHUTDOWN" => {
                "Installation scheduled (at shutdown)".into()
            }
            "INSTALLATION_ASSIGNED" => "Installation assigned".into(),
            "INSTALLATION_STARTING" => "Installation starting".into(),
            "INSTALLATION_SUCCESSFUL" => "Installed successfully".into(),
            "INSTALLATION_FAILED" => "Installation failed".into(),
            "ORDER_REMOVED" => "Order removed".into(),
            "NO_ASSIGNMENT" => "No update order".into(),
            other => other.to_string(),
        }
    }
}

/// Parse the `0xD900` log: comma-separated `epoch:order-id:state`, padded
/// with NULs. Malformed entries are skipped.
pub fn parse_update_log(data: &[u8]) -> Vec<UpdateEntry> {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    let text = String::from_utf8_lossy(&data[..end]);
    text.split(',')
        .filter_map(|e| {
            let mut parts = e.trim().splitn(3, ':');
            let unix = parts.next()?.parse().ok()?;
            let order = parts.next()?;
            let state = parts.next()?.trim();
            (!state.is_empty()).then(|| UpdateEntry {
                unix,
                order: (!order.is_empty()).then(|| order.to_string()),
                state: state.to_string(),
            })
        })
        .collect()
}

/// How an order ended, as far as the log shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderOutcome {
    /// An installation succeeded.
    Installed,
    /// The last installation attempt failed.
    InstallFailed,
    /// Removed or withdrawn without an installation.
    EndedWithoutInstall,
    /// Still open at the time of reading.
    InProgress,
}

/// One update order: its entries, numbered in log order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOrder {
    /// 1-based number in the log (the IDs themselves aren't meaningful).
    pub number: usize,
    /// Entries of this order, oldest first.
    pub entries: Vec<UpdateEntry>,
}

impl UpdateOrder {
    /// Time of the first entry.
    pub fn first_unix(&self) -> u64 {
        self.entries.first().map_or(0, |e| e.unix)
    }

    /// Time of the last entry.
    pub fn last_unix(&self) -> u64 {
        self.entries.last().map_or(0, |e| e.unix)
    }

    /// Number of failed steps.
    pub fn failures(&self) -> usize {
        self.entries.iter().filter(|e| e.is_failure()).count()
    }

    /// How the order ended.
    pub fn outcome(&self) -> OrderOutcome {
        let last_install = self
            .entries
            .iter()
            .rev()
            .find(|e| e.state == "INSTALLATION_SUCCESSFUL" || e.state == "INSTALLATION_FAILED");
        let ended = self.entries.iter().any(|e| {
            e.state == "ORDER_REMOVED"
                || e.state.contains("WITHDRAWN")
                || e.state.contains("CANCEL")
        });
        match last_install {
            Some(e) if e.state == "INSTALLATION_SUCCESSFUL" => OrderOutcome::Installed,
            Some(_) => OrderOutcome::InstallFailed,
            None if ended => OrderOutcome::EndedWithoutInstall,
            None => OrderOutcome::InProgress,
        }
    }
}

/// Group entries into orders by consecutive order ID; entries without an
/// order are left out.
pub fn group_orders(entries: &[UpdateEntry]) -> Vec<UpdateOrder> {
    let mut orders: Vec<UpdateOrder> = Vec::new();
    let mut last_id: Option<&str> = None;
    for e in entries {
        let Some(id) = e.order.as_deref() else {
            last_id = None;
            continue;
        };
        if last_id != Some(id) {
            orders.push(UpdateOrder {
                number: orders.len() + 1,
                entries: Vec::new(),
            });
            last_id = Some(id);
        }
        orders
            .last_mut()
            .expect("pushed above")
            .entries
            .push(e.clone());
    }
    orders
}

/// Format a unix time as `YYYY-MM-DD HH:MM UTC`.
pub fn format_utc(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        secs / 3600,
        secs % 3600 / 60
    )
}

/// Format a duration in seconds compactly, e.g. "39 min", "4 h 12 min",
/// "2 d 3 h".
pub fn format_span(secs: u64) -> String {
    let m = secs / 60;
    if m < 60 {
        format!("{m} min")
    } else if m < 24 * 60 {
        format!("{} h {} min", m / 60, m % 60)
    } else {
        format!("{} d {} h", m / 1440, m % 1440 / 60)
    }
}

fn text(data: &[u8]) -> Option<String> {
    let t: String = String::from_utf8_lossy(data)
        .chars()
        .filter(|&c| c != '\0')
        .collect();
    let t = t.trim();
    (!t.is_empty() && t.chars().all(|c| !c.is_control())).then(|| t.to_string())
}

/// Read the IHU's identity and update log. `None` if the IHU answers none
/// of them.
pub fn read_ihu<B: Bus>(bus: &mut B) -> Option<IhuInfo> {
    let pairs = TEXT_DIDS
        .iter()
        .chain([UPDATE_LOG_DID, STORAGE_WEAR_DID].iter())
        .map(|&d| (IHU, d));
    let v = BatchReader::new(pairs).with_composites(false).read(bus);
    if v.is_empty() {
        return None;
    }
    let get = |did: u16| v.get(&(IHU, did));
    let t = |did: u16| get(did).and_then(|d| text(d));
    Some(IhuInfo {
        build: t(0xDA00),
        finished_starting: get(0xDA01).and_then(|d| d.first()).map(|&b| b == 1),
        fingerprint: t(0xDA02),
        build_type: t(0xDA03),
        patch_level: t(0xDA04),
        version_da05: t(0xDA05),
        hardware_type: t(0xDA06),
        storage_wear_a: get(STORAGE_WEAR_DID).and_then(|d| d.first()).copied(),
        updates: get(UPDATE_LOG_DID)
            .map(|d| parse_update_log(d))
            .unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same shape as the car's log; order IDs invented.
    const LOG: &str = "1769525021:aaaa00000001:INSTALLATION_STARTING,1769527441:aaaa00000001:INSTALLATION_SUCCESSFUL,\
1769529141:aaaa00000001:ORDER_REMOVED,1769529141::NO_ASSIGNMENT,\
1774868820:bbbb00000002:COMMISSIONING,1774879260:bbbb00000002:DOWNLOADED,1774881720:bbbb00000002:INSTALLATION_STARTING,\
1774883820:bbbb00000002:INSTALLATION_FAILED,1774883940:bbbb00000002:ORDER_REMOVED,1774883940::NO_ASSIGNMENT,\
1774936140:cccc00000003:COMMISSIONING,1774938720:cccc00000003:INSTALLATION_SUCCESSFUL,\
1774940520:cccc00000003:ORDER_REMOVED,1774940520::NO_ASSIGNMENT";

    fn log_bytes() -> Vec<u8> {
        let mut d = LOG.as_bytes().to_vec();
        d.resize(1024, 0);
        d
    }

    #[test]
    fn parses_and_groups_the_update_log() {
        let entries = parse_update_log(&log_bytes());
        assert_eq!(entries.len(), 14);
        assert_eq!(entries[3].order, None);
        assert_eq!(entries[3].label(), "No update order");
        let orders = group_orders(&entries);
        assert_eq!(orders.len(), 3);
        assert_eq!(
            orders.iter().map(|o| o.number).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(orders[0].outcome(), OrderOutcome::Installed);
        assert_eq!(orders[1].outcome(), OrderOutcome::InstallFailed);
        assert_eq!(orders[1].failures(), 1);
        assert_eq!(orders[2].outcome(), OrderOutcome::Installed);
        assert_eq!(orders[1].last_unix() - orders[1].first_unix(), 15_120);
    }

    #[test]
    fn unknown_states_and_open_orders() {
        let entries = parse_update_log(
            b"10:x:DOWNLOADING,20:x:DOWNLOAD_FAILED,garbage,30:y:ORDER_WITHDRAWN\0\0",
        );
        assert_eq!(entries.len(), 3);
        assert!(entries[1].is_failure());
        assert_eq!(entries[1].label(), "DOWNLOAD_FAILED");
        let orders = group_orders(&entries);
        assert_eq!(orders[0].outcome(), OrderOutcome::InProgress);
        assert_eq!(orders[1].outcome(), OrderOutcome::EndedWithoutInstall);
    }

    #[test]
    fn formats_times_and_spans() {
        assert_eq!(format_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc(1_769_525_021), "2026-01-27 14:43 UTC");
        assert_eq!(format_utc(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(format_span(2340), "39 min");
        assert_eq!(format_span(15_120), "4 h 12 min");
        assert_eq!(format_span(183_600), "2 d 3 h");
    }

    #[test]
    fn android_release_and_wear() {
        let info = IhuInfo {
            fingerprint: Some(
                "Brand/product/device:13/TAG2.241130.001/BUILD:user/release-keys".into(),
            ),
            ..Default::default()
        };
        assert_eq!(info.android_release().as_deref(), Some("13"));
        assert_eq!(IhuInfo::default().android_release(), None);
        assert_eq!(
            wear_text(1).as_deref(),
            Some("0–10 % of estimated life used")
        );
        assert_eq!(wear_text(0x0B).as_deref(), Some("estimated life exceeded"));
        assert_eq!(wear_text(0), None);
        assert_eq!(text(b"DAB\0\0\0").as_deref(), Some("DAB"));
    }

    // Reads only the IHU's own DIDs and decodes text, wear and the update log.
    #[test]
    fn reads_ihu_info_from_the_ihu_only() {
        let mut bus = crate::testbus::TestBus::new()
            .with(IHU, 0xDA00, b"ARTINFO.TAB.0-TEST\0\0".to_vec())
            .with(IHU, 0xDA01, [0x01])
            .with(
                IHU,
                0xDA02,
                b"brand/product/device:13/ID/1:user/release-keys".to_vec(),
            )
            .with(IHU, 0xDA04, b"2026-01-05".to_vec())
            .with(IHU, STORAGE_WEAR_DID, [0x02, 0x00])
            .with(
                IHU,
                UPDATE_LOG_DID,
                b"1700000000:ORDER-1:DOWNLOADED,1700000100:ORDER-1:INSTALLATION_SUCCESSFUL\0\0"
                    .to_vec(),
            );
        let info = read_ihu(&mut bus).unwrap();
        assert_eq!(info.build.as_deref(), Some("ARTINFO.TAB.0-TEST"));
        assert_eq!(info.finished_starting, Some(true));
        assert_eq!(info.android_release().as_deref(), Some("13"));
        assert_eq!(info.patch_level.as_deref(), Some("2026-01-05"));
        assert_eq!(info.build_type, None, "not answered");
        assert_eq!(info.storage_wear_a, Some(0x02));
        assert_eq!(info.updates.len(), 2);
        let expected: std::collections::BTreeSet<(u16, u16)> = TEXT_DIDS
            .iter()
            .chain(&[UPDATE_LOG_DID, STORAGE_WEAR_DID])
            .map(|&d| (IHU, d))
            .collect();
        assert_eq!(bus.asked(), expected);
        assert!(bus.requests.iter().all(|(e, _)| *e == IHU));
        assert!(bus.max_in_flight <= crate::bus::SAFE_MAX_IN_FLIGHT);
        assert_eq!(
            read_ihu(&mut crate::testbus::TestBus::new()),
            None,
            "IHU silent"
        );
    }
}
