//! Whether the diagnostic cable can reach the car, and on Linux, getting it
//! a `169.254.x.x` address.
//!
//! The car only talks link-local (`169.254.0.0/16`).
//! [`cable_state`](crate::linklocal::cable_state) looks at the computer's
//! wired ports and tells the connect screen what's in the way: no link (the
//! cable isn't in the car, or the car is asleep), a port still waiting for
//! its self-assigned address, a fixed address, or (macOS) an adapter that
//! isn't set up in the network settings. It only reads the system's
//! settings:
//!
//! - Linux: sysfs (`/sys/class/net`) for the wired ports and their carrier.
//! - macOS: SystemConfiguration: the network services, their IPv4
//!   `ConfigMethod`, and `State:/Network/Interface/<if>/Link` for the link.
//!   The interface flags say `RUNNING` with no cable in, so they aren't used.
//! - Windows: `GetAdaptersAddresses`, with `GetIfEntry2` to leave out
//!   virtual adapters.
//!
//! macOS and Windows give a port that is set to automatic a link-local
//! address themselves when DHCP gets no answer. Many Linux desktops don't
//! (NetworkManager's default wired profile only tries DHCP), so on Linux
//! this module can also ask NetworkManager over D-Bus to bring the port up
//! with `ipv4.method = link-local`. That connection is volatile (gone when
//! it's deactivated, the cable is unplugged or the computer restarts) and
//! private to the user, so nothing is saved system-wide and polkit normally
//! allows it without a password. Where NetworkManager isn't running,
//! [`manual_commands`](crate::linklocal::manual_commands) gives the commands
//! for systemd-networkd or a temporary `ip` address instead. The app itself
//! never needs root or admin rights.

use std::net::Ipv4Addr;

/// How the system gives a wired port its address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Addressing {
    /// DHCP, falling back to a self-assigned `169.254.x.x` address when no
    /// server answers (the macOS and Windows default).
    Automatic,
    /// A fixed address set by hand: no link-local address will come.
    Fixed,
    /// macOS: the adapter isn't a network service, or the service or its
    /// IPv4 is turned off, so it gets no address at all.
    NotSetUp,
    /// Linux: up to the network service, which usually only tries DHCP, so
    /// the port needs a link-local setup.
    NeedsSetup,
}

/// A physical wired port and what the system says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    /// System name: `enp3s0`, `en5`, or the Windows adapter name.
    pub name: String,
    /// Name in the system's network settings, e.g. "USB 10/100/1G/2.5G LAN"
    /// or "Ethernet 2"; the system name on Linux.
    pub label: String,
    /// A cable is connected and the link is up.
    pub link: bool,
    /// How the port gets its address.
    pub addressing: Addressing,
    /// The port's `169.254.x.x` address, if it has one.
    pub link_local: Option<Ipv4Addr>,
    /// The port has some other IPv4 address.
    pub other_address: bool,
}

/// A [`Port`] with its IPv4 addresses sorted into link-local and other.
fn port(
    name: String,
    label: String,
    link: bool,
    addressing: Addressing,
    addrs: impl IntoIterator<Item = Ipv4Addr>,
) -> Port {
    let (mut link_local, mut other_address) = (None, false);
    for ip in addrs {
        if is_link_local(ip) {
            link_local.get_or_insert(ip);
        } else {
            other_address = true;
        }
    }
    Port {
        name,
        label,
        link,
        addressing,
        link_local,
        other_address,
    }
}

/// Why the car can't be reached over the cable, if that's the case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CableState {
    /// Nothing known: the system's ports can't be read.
    Fine,
    /// A connected port has a link-local address: discovery can work.
    Ready {
        /// The port label.
        label: String,
        /// Its `169.254.x.x` address.
        address: Ipv4Addr,
    },
    /// No wired Ethernet port at all: the adapter isn't plugged in.
    NoAdapter,
    /// Every wired port is connected to some other network (it has an
    /// ordinary address from it), so none is connected to the car. Port
    /// labels.
    OtherNetwork(Vec<String>),
    /// No wired port has a link: the cable isn't connected to the car, or
    /// the car's gateway isn't awake. Port labels.
    NoLink(Vec<String>),
    /// Linux: a port with a link but no `169.254.x.x` address, which the
    /// system won't add by itself. The interface name.
    NeedsAddress(String),
    /// macOS/Windows: a port with a link, set to automatic, that hasn't got
    /// its self-assigned address yet. The port label.
    Waiting(String),
    /// A port with a fixed address, so no link-local address will come.
    /// The port label.
    FixedAddress(String),
    /// macOS: a connected adapter that isn't set up (or is turned off) in
    /// the network settings. The port label.
    NotSetUp(String),
}

/// The cable's state on this system ([`CableState::Fine`] where the ports
/// can't be read).
pub fn cable_state() -> CableState {
    cable_check().0
}

/// The cable's state and the wired ports it was worked out from (for the
/// connect screen's log).
pub fn cable_check() -> (CableState, Vec<Port>) {
    if !cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        return (CableState::Fine, Vec::new());
    }
    let ports = wired_ports();
    (cable_state_from(&ports), ports)
}

/// One log line about `port`. Only a link-local address is shown; any other
/// address (the user's own network) is only mentioned.
pub fn describe_port(port: &Port) -> String {
    let name = if port.label == port.name {
        port.name.clone()
    } else {
        format!("{} ({})", port.label, port.name)
    };
    let link = if port.link { "link up" } else { "no link" };
    let address = match (port.link_local, port.other_address) {
        (Some(ip), false) => ip.to_string(),
        (Some(ip), true) => format!("{ip} + other address"),
        (None, true) => "other address".to_string(),
        (None, false) => "no address".to_string(),
    };
    format!("{name}: {link}, {:?}, {address}", port.addressing)
}

/// [`cable_state`] from the wired ports. A connected port with a
/// link-local address means discovery can work.
/// Ports with a link and another address are on some other network (the
/// office LAN) and are left out; among the rest, a connected port is
/// reported before the ports without a link, the most actionable problem
/// first. When every port is on another network, that is reported, or a
/// fixed address, as it may be the car's port set up by hand.
fn cable_state_from(ports: &[Port]) -> CableState {
    if ports.is_empty() {
        return CableState::NoAdapter;
    }
    if let Some((p, address)) = ports
        .iter()
        .find_map(|p| p.link_local.filter(|_| p.link).map(|a| (p, a)))
    {
        return CableState::Ready {
            label: p.label.clone(),
            address,
        };
    }
    let free: Vec<&Port> = ports
        .iter()
        .filter(|p| !(p.link && p.other_address))
        .collect();
    for addressing in [
        Addressing::NotSetUp,
        Addressing::Fixed,
        Addressing::NeedsSetup,
        Addressing::Automatic,
    ] {
        if let Some(p) = free.iter().find(|p| p.link && p.addressing == addressing) {
            return match addressing {
                Addressing::NotSetUp => CableState::NotSetUp(p.label.clone()),
                Addressing::Fixed => CableState::FixedAddress(p.label.clone()),
                Addressing::NeedsSetup => CableState::NeedsAddress(p.name.clone()),
                Addressing::Automatic => CableState::Waiting(p.label.clone()),
            };
        }
    }
    if !free.is_empty() {
        return CableState::NoLink(free.iter().map(|p| p.label.clone()).collect());
    }
    match ports
        .iter()
        .find(|p| p.link && p.addressing == Addressing::Fixed)
    {
        Some(p) => CableState::FixedAddress(p.label.clone()),
        None => CableState::OtherNetwork(ports.iter().map(|p| p.label.clone()).collect()),
    }
}

fn is_link_local(ip: Ipv4Addr) -> bool {
    ip.octets()[..2] == [169, 254]
}

/// Where to set `label` back to automatic addressing on this system, and a
/// command that does it (needs admin rights).
pub fn fixed_address_help(label: &str) -> String {
    if cfg!(target_os = "macos") {
        format!(
            "System Settings → Network → {label} → Details → TCP/IP → Configure IPv4: \
             Using DHCP. Or in Terminal:\n\nsudo networksetup -setdhcp \"{label}\""
        )
    } else if cfg!(windows) {
        format!(
            "Settings → Network & internet → Advanced network settings → {label} → \
             View additional properties → IP assignment: Edit → Automatic (DHCP). Or in \
             a terminal run as administrator:\n\n\
             netsh interface ipv4 set address name=\"{label}\" source=dhcp"
        )
    } else {
        format!("Set {label} to get its IPv4 address automatically (DHCP).")
    }
}

/// How to set up an adapter macOS isn't using (no network service, or the
/// service or its IPv4 is turned off).
pub fn not_set_up_help(label: &str) -> String {
    format!(
        "System Settings → Network: if {label} is listed, select it, turn it on and set \
         Details → TCP/IP → Configure IPv4 to Using DHCP. If it isn't listed, add it \
         with ⋯ → Add Service and pick it as the interface."
    )
}

/// The wired ports, from sysfs, with their addresses.
#[cfg(target_os = "linux")]
fn wired_ports() -> Vec<Port> {
    let addrs = ipv4_addresses();
    wired_interfaces_in(std::path::Path::new("/sys/class/net"))
        .into_iter()
        .map(|i| {
            let ips = addresses_of(&addrs, &i.name);
            port(
                i.name.clone(),
                i.name,
                i.plugged_in,
                Addressing::NeedsSetup,
                ips,
            )
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn wired_ports() -> Vec<Port> {
    mac::wired_ports()
}

#[cfg(windows)]
fn wired_ports() -> Vec<Port> {
    win::wired_ports()
}

/// Other systems: nothing known about the ports.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn wired_ports() -> Vec<Port> {
    Vec::new()
}

/// Every IPv4 address with its interface name.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn ipv4_addresses() -> Vec<(String, Ipv4Addr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => Some((i.name, v4.ip)),
            _ => None,
        })
        .collect()
}

/// The addresses in `all` that belong to `name`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn addresses_of(all: &[(String, Ipv4Addr)], name: &str) -> Vec<Ipv4Addr> {
    all.iter()
        .filter(|(n, _)| n == name)
        .map(|(_, ip)| *ip)
        .collect()
}

/// A physical wired network interface, as sysfs shows it.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct WiredInterface {
    /// Interface name, e.g. `enp3s0`.
    name: String,
    /// A cable is plugged in and the link is up (`carrier` is 1).
    plugged_in: bool,
}

/// Physical wired interfaces under a sysfs `class/net` directory: Ethernet
/// type (1), backed by a device (so not `docker0`, bridges or veths) and
/// not wireless. Sorted by name.
#[cfg(any(target_os = "linux", test))]
fn wired_interfaces_in(class_net: &std::path::Path) -> Vec<WiredInterface> {
    use std::fs;
    use std::path::Path;
    let Ok(entries) = fs::read_dir(class_net) else {
        return Vec::new();
    };
    let read =
        |dir: &Path, file: &str| fs::read_to_string(dir.join(file)).map(|s| s.trim().to_string());
    let mut out: Vec<WiredInterface> = entries
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let ethernet = read(&dir, "type").is_ok_and(|t| t == "1");
            let physical = dir.join("device").exists();
            let wireless = dir.join("wireless").exists() || dir.join("phy80211").exists();
            (ethernet && physical && !wireless).then(|| WiredInterface {
                plugged_in: read(&dir, "carrier").is_ok_and(|c| c == "1"),
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// How a macOS IPv4 `ConfigMethod` addresses the port. `None` when the
/// service has no IPv4 (or it's turned off).
#[cfg(any(target_os = "macos", test))]
fn config_method_addressing(method: Option<&str>) -> Addressing {
    match method {
        // "LinkLocal" is the "Link-local only" setting.
        Some("DHCP" | "BOOTP" | "LinkLocal" | "Automatic") => Addressing::Automatic,
        // "INFORM" is "DHCP with manual address".
        Some("Manual" | "INFORM") => Addressing::Fixed,
        _ => Addressing::NotSetUp,
    }
}

/// macOS: the wired ports from SystemConfiguration.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac {
    use super::{addresses_of, config_method_addressing, ipv4_addresses, port, Addressing, Port};
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
    use objc2_system_configuration::{
        kSCNetworkInterfaceTypeEthernet, kSCNetworkProtocolTypeIPv4, SCDynamicStore,
        SCNetworkInterface, SCNetworkService, SCNetworkSet, SCPreferences,
    };

    /// Ethernet ports that are visible network services of the current
    /// location and present now, plus connected Ethernet adapters that
    /// aren't services (macOS has idle internal Ethernet interfaces without
    /// a service, which aren't worth mentioning).
    pub(super) fn wired_ports() -> Vec<Port> {
        let name = CFString::from_static_str("polestar-diag");
        let Some(prefs) = SCPreferences::new(None, &name, None) else {
            return Vec::new();
        };
        // SAFETY: no callout, so no context is needed.
        let store = unsafe { SCDynamicStore::new(None, &name, None, std::ptr::null_mut()) };
        let link = |bsd: &str| link_active(store.as_deref(), bsd);
        let addrs = ipv4_addresses();

        let mut ports = Vec::new();
        let mut with_service = Vec::new();
        // The current location's services (`SCNetworkService::all` also
        // returns those of other locations).
        let services = SCNetworkSet::current(&prefs)
            .and_then(|set| set.services())
            .map(|a| {
                // SAFETY: SCNetworkSetCopyServices returns SCNetworkServices.
                unsafe { a.cast_unchecked::<SCNetworkService>() }.to_vec()
            });
        for service in services.unwrap_or_default() {
            let Some(bsd) = service.interface().as_deref().and_then(ethernet_bsd_name) else {
                continue;
            };
            if hidden(store.as_deref(), &service) {
                continue;
            }
            let Some(link) = link(&bsd) else {
                continue; // adapter not plugged in
            };
            let label = service
                .name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| bsd.clone());
            let addressing = if service.enabled() {
                ipv4_addressing(&service)
            } else {
                Addressing::NotSetUp
            };
            let ips = addresses_of(&addrs, &bsd);
            ports.push(port(bsd.clone(), label, link, addressing, ips));
            with_service.push(bsd);
        }

        // SAFETY: SCNetworkInterfaceCopyAll returns SCNetworkInterfaces.
        let interfaces =
            unsafe { SCNetworkInterface::all().cast_unchecked::<SCNetworkInterface>() }.to_vec();
        for iface in interfaces {
            let Some(bsd) = ethernet_bsd_name(&iface) else {
                continue;
            };
            if with_service.contains(&bsd) || link(&bsd) != Some(true) {
                continue;
            }
            let label = iface
                .localized_display_name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| bsd.clone());
            let ips = addresses_of(&addrs, &bsd);
            ports.push(port(bsd.clone(), label, true, Addressing::NotSetUp, ips));
        }
        ports.sort_by(|a, b| a.name.cmp(&b.name));
        ports
    }

    /// The BSD name (`en5`) of an Ethernet interface; `None` for Wi-Fi,
    /// bridges, VPNs and the like.
    fn ethernet_bsd_name(iface: &SCNetworkInterface) -> Option<String> {
        // SAFETY: a constant CFString exported by SystemConfiguration.
        let ethernet = unsafe { kSCNetworkInterfaceTypeEthernet };
        let kind = iface.interface_type()?;
        (*kind == *ethernet)
            .then(|| iface.bsd_name().map(|n| n.to_string()))
            .flatten()
    }

    /// The service is hidden from System Settings: macOS keeps such services
    /// for internal Ethernet links (`HiddenConfiguration` in its interface
    /// settings).
    fn hidden(store: Option<&SCDynamicStore>, service: &SCNetworkService) -> bool {
        let Some(id) = service.service_id() else {
            return false;
        };
        let key = CFString::from_str(&format!("Setup:/Network/Service/{id}/Interface"));
        SCDynamicStore::value(store, &key)
            .and_then(|v| v.downcast::<CFDictionary>().ok())
            .and_then(|d| value(&d, "HiddenConfiguration"))
            .and_then(|v| v.downcast::<CFBoolean>().ok())
            .is_some_and(|b| b.as_bool())
    }

    /// How the service's IPv4 is configured.
    fn ipv4_addressing(service: &SCNetworkService) -> Addressing {
        // SAFETY: a constant CFString exported by SystemConfiguration.
        let ipv4 = unsafe { kSCNetworkProtocolTypeIPv4 };
        let method = service
            .protocol(ipv4)
            .filter(|p| p.enabled())
            .and_then(|p| p.configuration())
            .and_then(|c| string_value(&c, "ConfigMethod"));
        config_method_addressing(method.as_deref())
    }

    /// `State:/Network/Interface/<bsd>/Link` → `Active`: a cable is in and
    /// the link is up. `None` when the interface isn't there (a USB adapter
    /// that is unplugged keeps its service).
    fn link_active(store: Option<&SCDynamicStore>, bsd: &str) -> Option<bool> {
        let key = CFString::from_str(&format!("State:/Network/Interface/{bsd}/Link"));
        let state = SCDynamicStore::value(store, &key)?
            .downcast::<CFDictionary>()
            .ok()?;
        Some(
            value(&state, "Active")
                .and_then(|v| v.downcast::<CFBoolean>().ok())
                .is_some_and(|b| b.as_bool()),
        )
    }

    /// The value under `key` in a SystemConfiguration dictionary.
    fn value(dict: &CFDictionary, key: &str) -> Option<CFRetained<CFType>> {
        // SAFETY: SystemConfiguration dictionaries have CFString keys and
        // property-list values.
        let dict = unsafe { dict.cast_unchecked::<CFString, CFType>() };
        dict.get(&CFString::from_str(key))
    }

    /// A string value under `key`.
    fn string_value(dict: &CFDictionary, key: &str) -> Option<String> {
        value(dict, key)
            .and_then(|v| v.downcast::<CFString>().ok())
            .map(|s| s.to_string())
    }
}

/// Windows: the wired ports from the IP Helper API.
#[cfg(windows)]
#[allow(unsafe_code)]
mod win {
    use super::{port, Addressing, Port};
    use std::net::Ipv4Addr;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GetIfEntry2, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IF_TYPE_ETHERNET_CSMACD, IP_ADAPTER_ADDRESSES_LH,
        IP_ADAPTER_DHCP_ENABLED, MIB_IF_ROW2,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    const NO_ERROR: u32 = 0;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;

    /// Physical Ethernet adapters (USB ones included) with IPv4.
    pub(super) fn wired_ports() -> Vec<Port> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        // u64 elements keep the buffer aligned for the structs in it.
        let mut buf: Vec<u64> = Vec::new();
        for _ in 0..3 {
            buf.resize((size as usize).div_ceil(8), 0);
            // SAFETY: `buf` holds at least `size` bytes.
            let ret = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_INET),
                    flags,
                    std::ptr::null(),
                    buf.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            match ret {
                // SAFETY: the list was just filled in and `buf` outlives it.
                NO_ERROR => return unsafe { ports_from(buf.as_ptr().cast()) },
                ERROR_BUFFER_OVERFLOW => continue,
                _ => return Vec::new(),
            }
        }
        Vec::new()
    }

    /// # Safety
    /// `first` is a list filled in by `GetAdaptersAddresses`, still alive.
    unsafe fn ports_from(mut next: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<Port> {
        let mut ports = Vec::new();
        // SAFETY (whole loop): pointers come from the adapter list.
        while let Some(adapter) = unsafe { next.as_ref() } {
            next = adapter.Next;
            if adapter.IfType != IF_TYPE_ETHERNET_CSMACD || !is_physical(adapter) {
                continue;
            }
            let name = unsafe { wide_string(adapter.FriendlyName) };
            let dhcp = unsafe { adapter.Anonymous2.Flags } & IP_ADAPTER_DHCP_ENABLED != 0;
            let mut ips = Vec::new();
            let mut unicast = adapter.FirstUnicastAddress;
            while let Some(u) = unsafe { unicast.as_ref() } {
                unicast = u.Next;
                let sa = u.Address.lpSockaddr;
                if !sa.is_null() && unsafe { (*sa).sa_family } == AF_INET {
                    let sin = unsafe { &*sa.cast::<SOCKADDR_IN>() };
                    // S_addr is in network byte order: its memory bytes are the octets.
                    ips.push(Ipv4Addr::from(
                        unsafe { sin.sin_addr.S_un.S_addr }.to_ne_bytes(),
                    ));
                }
            }
            let addressing = if dhcp {
                Addressing::Automatic
            } else {
                Addressing::Fixed
            };
            let link = adapter.OperStatus == IfOperStatusUp;
            ports.push(port(name.clone(), name, link, addressing, ips));
        }
        ports.sort_by(|a, b| a.name.cmp(&b.name));
        ports
    }

    /// A real network card with a connector: not a Hyper-V, VPN or other
    /// virtual adapter.
    fn is_physical(adapter: &IP_ADAPTER_ADDRESSES_LH) -> bool {
        // SAFETY: an all-zero MIB_IF_ROW2 is valid; GetIfEntry2 fills it in
        // for the LUID set below.
        let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
        row.InterfaceLuid = adapter.Luid;
        if unsafe { GetIfEntry2(&mut row) } != NO_ERROR {
            return false;
        }
        // Bit 0 is HardwareInterface, bit 2 ConnectorPresent.
        let flags = row.InterfaceAndOperStatusFlags._bitfield;
        flags & 0b001 != 0 && flags & 0b100 != 0
    }

    /// # Safety
    /// `p` is null or a NUL-terminated UTF-16 string.
    unsafe fn wide_string(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut len = 0;
        // SAFETY: reads up to the terminating NUL.
        while unsafe { *p.add(len) } != 0 {
            len += 1;
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
    }
}

/// Name of the connection added to NetworkManager.
pub const CONNECTION_ID: &str = "polestar-diag link-local";

/// Which network configuration service runs the system, which decides how
/// the cable can get a link-local address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkService {
    /// NetworkManager (most desktops): the app can set it up over D-Bus.
    NetworkManager,
    /// systemd-networkd (servers, minimal installs): a `.network` file.
    Networkd,
    /// Neither found (or not Linux): only a temporary `ip` address.
    Other,
}

/// The network service on the system bus: NetworkManager if it's running,
/// else systemd-networkd, else [`NetworkService::Other`].
#[cfg(target_os = "linux")]
pub fn network_service() -> NetworkService {
    zbus::block_on(async {
        let Ok(conn) = zbus::Connection::system().await else {
            return NetworkService::Other;
        };
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
            return NetworkService::Other;
        };
        let running = async |name: &'static str| match zbus::names::BusName::try_from(name) {
            Ok(n) => dbus.name_has_owner(n).await.unwrap_or(false),
            Err(_) => false,
        };
        if running("org.freedesktop.NetworkManager").await {
            NetworkService::NetworkManager
        } else if running("org.freedesktop.network1").await {
            NetworkService::Networkd
        } else {
            NetworkService::Other
        }
    })
}

/// Not Linux: no network service to configure.
#[cfg(not(target_os = "linux"))]
pub fn network_service() -> NetworkService {
    NetworkService::Other
}

/// Shell commands that give `iface` a link-local address by hand, for the
/// system's network service, plus a temporary `ip` address that works on
/// any Linux.
pub fn manual_commands(iface: &str, service: NetworkService) -> String {
    let temporary = format!(
        "# Until the cable is unplugged (any free 169.254.x.x works):\n\
         sudo ip addr add 169.254.10.10/16 dev {iface}"
    );
    match service {
        NetworkService::NetworkManager => format!(
            "# NetworkManager: save a profile once (not auto-connected, so the port\n\
             # keeps its normal DHCP profile on other networks):\n\
             nmcli connection add type ethernet ifname {iface} con-name doip \\\n    \
             ipv4.method link-local ipv6.method ignore connection.autoconnect no\n\
             # then, each time you connect to the car:\n\
             nmcli connection up doip\n\
             \n\
             {temporary}"
        ),
        // DHCP stays on, so the port still works on ordinary networks; the
        // link-local address is added alongside. The 10- prefix makes this
        // file match before a distribution's catch-all wired config.
        NetworkService::Networkd => format!(
            "# systemd-networkd, once (link-local next to DHCP on this port):\n\
             sudo tee /etc/systemd/network/10-polestar-diag.network <<'EOF'\n\
             [Match]\n\
             Name={iface}\n\
             \n\
             [Network]\n\
             DHCP=yes\n\
             LinkLocalAddressing=ipv4\n\
             EOF\n\
             sudo networkctl reload\n\
             \n\
             {temporary}"
        ),
        NetworkService::Other => temporary,
    }
}

/// One setting value in a NetworkManager connection.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq)]
enum Setting {
    Str(&'static str),
    Owned(String),
    Bool(bool),
    List(Vec<String>),
}

/// The connection NetworkManager is asked to add: wired, bound to `iface`,
/// IPv4 link-local, IPv6 off, not auto-connected, private to `user` when
/// known (so it needs only `settings.modify.own`, which polkit normally
/// allows for the desktop user).
#[cfg(any(target_os = "linux", test))]
fn connection_settings(
    iface: &str,
    user: Option<&str>,
) -> Vec<(&'static str, Vec<(&'static str, Setting)>)> {
    let mut connection = vec![
        ("id", Setting::Str(CONNECTION_ID)),
        ("type", Setting::Str("802-3-ethernet")),
        ("interface-name", Setting::Owned(iface.to_string())),
        ("autoconnect", Setting::Bool(false)),
    ];
    if let Some(user) = user {
        // Format `user:<name>:<reserved>`.
        connection.push(("permissions", Setting::List(vec![format!("user:{user}:")])));
    }
    vec![
        ("connection", connection),
        ("ipv4", vec![("method", Setting::Str("link-local"))]),
        ("ipv6", vec![("method", Setting::Str("ignore"))]),
    ]
}

/// The logged-in user's name, from the environment.
#[cfg(target_os = "linux")]
fn current_user() -> Option<String> {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok()
        .filter(|u| !u.is_empty() && !u.contains(':'))
}

/// Ask NetworkManager to bring `iface` up with a link-local address, as a
/// volatile, user-private connection. Returns once NetworkManager has
/// accepted it; the address itself appears a few seconds later.
#[cfg(target_os = "linux")]
pub fn setup_with_network_manager(iface: &str) -> Result<(), String> {
    zbus::block_on(add_link_local_connection(iface))
}

/// The D-Bus calls behind [`setup_with_network_manager`].
#[cfg(target_os = "linux")]
async fn add_link_local_connection(iface: &str) -> Result<(), String> {
    use std::collections::HashMap;
    use zbus::{ObjectPath, OwnedObjectPath, OwnedVariant, Variant};

    let describe = |e: zbus::Error| {
        let text = e.to_string();
        if text.contains("ServiceUnknown") || text.contains("was not provided") {
            "NetworkManager isn't running".to_string()
        } else if text.contains("PermissionDenied")
            || text.contains("NotAuthorized")
            || text.contains("not authorized")
        {
            "NetworkManager refused (not authorised)".to_string()
        } else {
            format!("NetworkManager: {text}")
        }
    };

    let conn = zbus::Connection::system()
        .await
        .map_err(|e| format!("no system D-Bus: {e}"))?;
    let nm = zbus::Proxy::new(
        &conn,
        "org.freedesktop.NetworkManager",
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.NetworkManager",
    )
    .await
    .map_err(describe)?;
    let device: OwnedObjectPath = nm
        .call("GetDeviceByIpIface", &(iface,))
        .await
        .map_err(describe)?;

    let user = current_user();
    let settings: HashMap<&str, HashMap<&str, Variant>> =
        connection_settings(iface, user.as_deref())
            .into_iter()
            .map(|(group, values)| {
                let values = values
                    .into_iter()
                    .map(|(key, v)| {
                        let v = match v {
                            Setting::Str(s) => Variant::from(s),
                            Setting::Owned(s) => Variant::from(s),
                            Setting::Bool(b) => Variant::from(b),
                            Setting::List(l) => Variant::from(l),
                        };
                        (key, v)
                    })
                    .collect();
                (group, values)
            })
            .collect();
    let specific = ObjectPath::try_from("/").expect("valid object path");
    let options: HashMap<&str, Variant> = HashMap::from([("persist", Variant::from("volatile"))]);

    let _: (
        OwnedObjectPath,
        OwnedObjectPath,
        HashMap<String, OwnedVariant>,
    ) = nm
        .call(
            "AddAndActivateConnection2",
            &(settings, &device, specific, options),
        )
        .await
        .map_err(describe)?;
    Ok(())
}

/// Not available on this system.
#[cfg(not(target_os = "linux"))]
pub fn setup_with_network_manager(_iface: &str) -> Result<(), String> {
    Err("NetworkManager is only used on Linux".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    /// A fake `/sys/class/net` in a fresh temp directory.
    fn fake_sysfs(name: &str) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("polestar-diag-sysfs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let iface = |n: &str, ty: &str, device: bool, wireless: bool, carrier: Option<&str>| {
            let d = root.join(n);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("type"), format!("{ty}\n")).unwrap();
            if device {
                fs::create_dir_all(d.join("device")).unwrap();
            }
            if wireless {
                fs::create_dir_all(d.join("wireless")).unwrap();
            }
            if let Some(c) = carrier {
                fs::write(d.join("carrier"), format!("{c}\n")).unwrap();
            }
        };
        iface("lo", "772", false, false, Some("1"));
        iface("enp3s0", "1", true, false, Some("1"));
        iface("enx00e04c", "1", true, false, Some("0"));
        iface("eno1", "1", true, false, None); // admin down: no carrier file
        iface("wlp2s0", "1", true, true, Some("1"));
        iface("docker0", "1", false, false, Some("1"));
        root
    }

    #[test]
    fn finds_only_physical_wired_interfaces() {
        let root = fake_sysfs("wired");
        let found = wired_interfaces_in(&root);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(
            found,
            vec![
                WiredInterface {
                    name: "eno1".into(),
                    plugged_in: false
                },
                WiredInterface {
                    name: "enp3s0".into(),
                    plugged_in: true
                },
                WiredInterface {
                    name: "enx00e04c".into(),
                    plugged_in: false
                },
            ]
        );
    }

    #[test]
    fn missing_sysfs_gives_nothing() {
        assert!(wired_interfaces_in(Path::new("/nonexistent/class/net")).is_empty());
    }

    /// A port named `name` (label "<name> label") with the given addresses.
    fn p(name: &str, link: bool, addressing: Addressing, ips: &[[u8; 4]]) -> Port {
        port(
            name.into(),
            format!("{name} label"),
            link,
            addressing,
            ips.iter().map(|o| Ipv4Addr::from(*o)),
        )
    }

    #[test]
    fn port_sorts_its_addresses() {
        let x = p("en5", true, Addressing::Automatic, &[[169, 254, 7, 1]]);
        assert_eq!(x.link_local, Some(Ipv4Addr::new(169, 254, 7, 1)));
        assert!(!x.other_address);
        let x = p("en5", true, Addressing::Fixed, &[[192, 168, 1, 5]]);
        assert!(x.link_local.is_none() && x.other_address);
        let x = p("en5", false, Addressing::Automatic, &[]);
        assert!(x.link_local.is_none() && !x.other_address);
    }

    #[test]
    fn cable_state_on_linux() {
        use Addressing::NeedsSetup as N;
        // Built-in port without a link (car asleep / cable not in the car).
        assert_eq!(
            cable_state_from(&[p("enp0s31f6", false, N, &[])]),
            CableState::NoLink(vec!["enp0s31f6 label".into()])
        );
        // Link up, but no 169.254 address: needs setting up, by system name.
        assert_eq!(
            cable_state_from(&[p("enp0s31f6", false, N, &[]), p("enx00e04c", true, N, &[])]),
            CableState::NeedsAddress("enx00e04c".into())
        );
        // An adapter that has its address: nothing to say about the idle port.
        assert_eq!(
            cable_state_from(&[
                p("enp0s31f6", false, N, &[]),
                p("enx00e04c", true, N, &[[169, 254, 3, 3]])
            ]),
            CableState::Ready {
                label: "enx00e04c label".into(),
                address: Ipv4Addr::new(169, 254, 3, 3)
            }
        );
        // No wired port at all.
        assert_eq!(cable_state_from(&[]), CableState::NoAdapter);
    }

    #[test]
    fn cable_state_on_macos_and_windows() {
        use Addressing::{Automatic as A, Fixed as F, NotSetUp as U};
        // Plugged into the car, DHCP getting no answer yet.
        assert_eq!(
            cable_state_from(&[p("en5", true, A, &[])]),
            CableState::Waiting("en5 label".into())
        );
        // Self-assigned address arrived.
        assert_eq!(
            cable_state_from(&[p("en5", true, A, &[[169, 254, 9, 9]])]),
            CableState::Ready {
                label: "en5 label".into(),
                address: Ipv4Addr::new(169, 254, 9, 9)
            }
        );
        // A stale link-local address on a port without a link doesn't count.
        assert_eq!(
            cable_state_from(&[p("en5", false, A, &[[169, 254, 9, 9]])]),
            CableState::NoLink(vec!["en5 label".into()])
        );
        // A fixed address on the only port: the user has to change it.
        assert_eq!(
            cable_state_from(&[p("en5", true, F, &[[192, 168, 0, 10]])]),
            CableState::FixedAddress("en5 label".into())
        );
        // A connected adapter macOS doesn't use comes first.
        assert_eq!(
            cable_state_from(&[p("en5", true, A, &[]), p("en6", true, U, &[])]),
            CableState::NotSetUp("en6 label".into())
        );
        // Desktop on the office LAN by DHCP, adapter not connected yet:
        // only the adapter is mentioned.
        assert_eq!(
            cable_state_from(&[p("en0", true, A, &[[10, 0, 0, 7]]), p("en5", false, A, &[])]),
            CableState::NoLink(vec!["en5 label".into()])
        );
        // Only on the office LAN by DHCP (or a virtual machine's NIC on the
        // host's network): no port is free for the car.
        assert_eq!(
            cable_state_from(&[p("en0", true, A, &[[10, 0, 0, 7]])]),
            CableState::OtherNetwork(vec!["en0 label".into()])
        );
    }

    #[test]
    fn port_descriptions_hide_other_addresses() {
        let x = port(
            "en5".into(),
            "USB LAN".into(),
            true,
            Addressing::Automatic,
            [Ipv4Addr::new(169, 254, 7, 1), Ipv4Addr::new(192, 168, 1, 5)],
        );
        let d = describe_port(&x);
        assert_eq!(
            d,
            "USB LAN (en5): link up, Automatic, 169.254.7.1 + other address"
        );
        assert!(!d.contains("192.168"));
        let x = p("enp3s0", false, Addressing::NeedsSetup, &[]);
        assert_eq!(
            describe_port(&Port {
                label: "enp3s0".into(),
                ..x
            }),
            "enp3s0: no link, NeedsSetup, no address"
        );
    }

    #[test]
    fn macos_config_methods() {
        for m in ["DHCP", "BOOTP", "LinkLocal"] {
            assert_eq!(config_method_addressing(Some(m)), Addressing::Automatic);
        }
        for m in ["Manual", "INFORM"] {
            assert_eq!(config_method_addressing(Some(m)), Addressing::Fixed);
        }
        assert_eq!(config_method_addressing(Some("Off")), Addressing::NotSetUp);
        assert_eq!(config_method_addressing(None), Addressing::NotSetUp);
    }

    #[test]
    fn help_names_the_port() {
        assert!(fixed_address_help("USB LAN").contains("USB LAN"));
        assert!(not_set_up_help("USB LAN").contains("USB LAN"));
        if cfg!(target_os = "macos") {
            assert!(fixed_address_help("USB LAN").contains("networksetup -setdhcp \"USB LAN\""));
        }
    }

    #[test]
    fn link_local_range() {
        assert!(is_link_local(Ipv4Addr::new(169, 254, 4, 10)));
        assert!(!is_link_local(Ipv4Addr::new(192, 168, 1, 2)));
        assert!(!is_link_local(Ipv4Addr::new(169, 253, 0, 1)));
    }

    #[test]
    fn connection_is_link_local_private_and_not_autoconnected() {
        let s = connection_settings("enp3s0", Some("alice"));
        let group = |g: &str| {
            s.iter()
                .find(|(n, _)| *n == g)
                .map(|(_, v)| v.clone())
                .unwrap()
        };
        let get = |g: &str, k: &str| group(g).into_iter().find(|(n, _)| *n == k).map(|(_, v)| v);
        assert_eq!(get("ipv4", "method"), Some(Setting::Str("link-local")));
        assert_eq!(get("ipv6", "method"), Some(Setting::Str("ignore")));
        assert_eq!(
            get("connection", "interface-name"),
            Some(Setting::Owned("enp3s0".into()))
        );
        assert_eq!(get("connection", "autoconnect"), Some(Setting::Bool(false)));
        assert_eq!(
            get("connection", "permissions"),
            Some(Setting::List(vec!["user:alice:".into()]))
        );
        // Unknown user: a system connection (polkit may ask for a password).
        let s = connection_settings("enp3s0", None);
        assert!(s
            .iter()
            .all(|(_, v)| v.iter().all(|(k, _)| *k != "permissions")));
    }

    #[test]
    fn manual_commands_fit_the_network_service() {
        let nm = manual_commands("enp3s0", NetworkService::NetworkManager);
        assert!(nm.contains("ifname enp3s0") && nm.contains("ipv4.method link-local"));
        assert!(nm.contains("connection.autoconnect no"));
        assert!(nm.contains("dev enp3s0"));

        let networkd = manual_commands("enp3s0", NetworkService::Networkd);
        assert!(networkd.contains("Name=enp3s0") && networkd.contains("LinkLocalAddressing=ipv4"));
        assert!(networkd.contains("DHCP=yes") && !networkd.contains("nmcli"));

        let other = manual_commands("enp3s0", NetworkService::Other);
        assert!(other.contains("sudo ip addr add") && other.contains("dev enp3s0"));
        assert!(!other.contains("nmcli") && !other.contains("networkctl"));
    }

    #[test]
    fn not_linux_has_no_network_service() {
        if !cfg!(target_os = "linux") {
            assert_eq!(network_service(), NetworkService::Other);
        }
    }

    /// Reads this machine's ports without failing; what it finds depends on
    /// the hardware.
    #[test]
    fn reading_this_machine_works() {
        let _ = cable_state();
    }
}
