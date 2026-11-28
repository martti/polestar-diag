//! Vehicle discovery over UDP (port 13400).
//!
//! Two patterns work on Polestar 2:
//!
//! 1. **Passive**: just listen on UDP/13400 for broadcasts. When the
//!    activation line on the OBD-II connector is asserted, the car
//!    transmits a `0x0004` Vehicle Announcement to 255.255.255.255 every
//!    ~500ms for several seconds. No request needed.
//! 2. **Active**: broadcast a `0x0001` Vehicle Identification Request to
//!    169.254.255.255 (or 255.255.255.255). Any car on the link replies
//!    with a `0x0004` unicast back to the sender.
//!
//! Some diagnostic tools do the active variant in addition to listening. For
//! our purposes either suffices; the passive variant has the nice property of
//! not requiring us to send anything.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use crate::doip::{Message, Payload, VehicleAnnouncement};
use crate::DOIP_PORT;

/// Link-local prefix (169.254.0.0/16) used by DoIP over Ethernet.
const LINK_LOCAL_PREFIX: [u8; 2] = [169, 254];

/// One discovered DoIP entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredVehicle {
    /// IP address the announcement came from.
    pub ip: IpAddr,
    /// 17-byte VIN.
    pub vin: [u8; 17],
    /// DoIP logical address of this entity (the routable one; on Polestar 2
    /// this is the TCAM at `0x1021`).
    pub logical_address: u16,
    /// Entity Identifier (typically MAC).
    pub eid: [u8; 6],
}

impl DiscoveredVehicle {
    /// Construct from a vehicle announcement payload and the source IP.
    pub fn from_announcement(ip: IpAddr, ann: &VehicleAnnouncement) -> Self {
        Self {
            ip,
            vin: ann.vin,
            logical_address: ann.logical_address,
            eid: ann.eid,
        }
    }

    /// VIN as a string slice if valid UTF-8.
    pub fn vin_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.vin).ok()
    }
}

/// Find a network interface with a 169.254.x.x (link-local) IPv4 address.
///
/// DoIP over Ethernet uses link-local addressing. When the OBD-II cable is
/// plugged in, the host typically gets a 169.254.x.x address on that
/// interface via APIPA/auto-configuration. This function finds it so we
/// can bind to the right interface for discovery broadcasts: the first of
/// [`find_doip_interfaces`].
///
/// Returns `None` if no link-local interface exists (e.g. cable not
/// plugged in, or the interface hasn't auto-configured yet).
pub fn find_doip_interface() -> Option<Ipv4Addr> {
    find_doip_interfaces().into_iter().next()
}

/// Every 169.254.x.x address on this machine, those on interfaces that are
/// up first. A down interface can keep a link-local address (a stopped VPN
/// adapter on Windows does), and broadcasting from it reaches nothing, so
/// those come last.
pub fn find_doip_interfaces() -> Vec<Ipv4Addr> {
    let Ok(addrs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    link_local_up_first(addrs.iter().filter_map(|iface| match iface.addr {
        if_addrs::IfAddr::V4(ref v4) => Some((iface.is_oper_up(), v4.ip)),
        _ => None,
    }))
}

/// The link-local addresses among `(interface up, address)` pairs, those
/// on interfaces that are up first, otherwise in the order given.
fn link_local_up_first(addrs: impl IntoIterator<Item = (bool, Ipv4Addr)>) -> Vec<Ipv4Addr> {
    let mut found: Vec<(bool, Ipv4Addr)> = addrs
        .into_iter()
        .filter(|(_, ip)| ip.octets()[..2] == LINK_LOCAL_PREFIX)
        .collect();
    found.sort_by_key(|(up, _)| !up);
    found.into_iter().map(|(_, ip)| ip).collect()
}

/// Listen passively for the first Vehicle Announcement on UDP/13400.
///
/// `bind` selects the network interface: pass a specific `Ipv4Addr` to
/// restrict to one interface, or `Ipv4Addr::UNSPECIFIED` to listen on all.
/// Use [`find_doip_interface`] to auto-detect the DoIP cable interface.
///
/// Returns the discovered vehicle, or a timeout error if none arrives
/// within `within`.
pub fn listen_for_announcement(
    bind: Ipv4Addr,
    within: Duration,
) -> crate::Result<DiscoveredVehicle> {
    let socket = UdpSocket::bind((bind, DOIP_PORT))?;
    socket.set_read_timeout(Some(within))?;

    let mut buf = [0u8; 512];
    let deadline = Instant::now() + within;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(crate::Error::Timeout("no vehicle announcement received"));
        }
        socket.set_read_timeout(Some(remaining))?;
        match socket.recv_from(&mut buf) {
            Ok((n, src)) => {
                if let Ok(Some(vehicle)) = parse_announcement_datagram(src, &buf[..n]) {
                    return Ok(vehicle);
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Err(crate::Error::Timeout("no vehicle announcement received"));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Actively probe by broadcasting a Vehicle Identification Request and
/// collecting responses for `within`.
///
/// `bind` selects the network interface: pass a specific `Ipv4Addr` to
/// broadcast on one interface, or `Ipv4Addr::UNSPECIFIED` to let the OS
/// choose (unreliable when multiple interfaces are up).
/// Use [`find_doip_interface`] to auto-detect the DoIP cable interface.
pub fn probe(bind: Ipv4Addr, within: Duration) -> crate::Result<Vec<DiscoveredVehicle>> {
    use crate::doip::fixtures::VEHICLE_IDENTIFICATION_REQUEST;

    let socket = UdpSocket::bind((bind, 0))?;
    socket.set_broadcast(true)?;

    let broadcast_dest = broadcast_addr_for(bind);
    socket.send_to(VEHICLE_IDENTIFICATION_REQUEST, (broadcast_dest, DOIP_PORT))?;

    let mut vehicles: Vec<DiscoveredVehicle> = Vec::new();
    let mut buf = [0u8; 512];
    let deadline = Instant::now() + within;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        socket.set_read_timeout(Some(remaining))?;
        match socket.recv_from(&mut buf) {
            Ok((n, src)) => {
                if let Ok(Some(vehicle)) = parse_announcement_datagram(src, &buf[..n]) {
                    if !vehicles
                        .iter()
                        .any(|v| v.logical_address == vehicle.logical_address)
                    {
                        vehicles.push(vehicle);
                    }
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(vehicles)
}

/// Pick the right broadcast address for the bind IP.
///
/// When bound to a link-local address (169.254.x.x), use the link-local
/// subnet broadcast 169.254.255.255. Otherwise use the limited broadcast
/// 255.255.255.255 and let the OS route it.
fn broadcast_addr_for(bind: Ipv4Addr) -> Ipv4Addr {
    let o = bind.octets();
    if o[0] == LINK_LOCAL_PREFIX[0] && o[1] == LINK_LOCAL_PREFIX[1] {
        Ipv4Addr::new(169, 254, 255, 255)
    } else {
        Ipv4Addr::BROADCAST
    }
}

/// Helper for consumers that have already received a UDP datagram and want
/// to interpret it as a Vehicle Announcement.
pub fn parse_announcement_datagram(
    src: SocketAddr,
    datagram: &[u8],
) -> crate::Result<Option<DiscoveredVehicle>> {
    let msg = Message::parse(datagram)?;
    match msg.payload {
        Payload::VehicleAnnouncement(ann) => {
            Ok(Some(DiscoveredVehicle::from_announcement(src.ip(), &ann)))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doip::fixtures::VEHICLE_ANNOUNCEMENT;
    use std::net::Ipv4Addr;

    #[test]
    fn parses_vehicle_announcement_datagram() {
        let src = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(169, 254, 4, 10)), 56430);
        let v = parse_announcement_datagram(src, VEHICLE_ANNOUNCEMENT)
            .unwrap()
            .expect("VehicleAnnouncement should be Some");
        assert_eq!(v.logical_address, 0x1021);
        assert_eq!(v.vin_str(), Some("LPSVSEDEXXXXXXXXX"));
        assert_eq!(v.ip, IpAddr::V4(Ipv4Addr::new(169, 254, 4, 10)));
    }

    #[test]
    fn from_announcement_copies_fields() {
        // Synthetic announcement: placeholder VIN, address 0x1021, EID, GID, further action.
        let payload =
            b"LPSVSEDEXXXXXXXXX\x10\x21\x00\x11\x22\x33\x44\x55\x00\x00\x00\x00\x00\x00\x00";
        let ann = VehicleAnnouncement::parse(payload).unwrap();
        let ip = IpAddr::V4(Ipv4Addr::new(169, 254, 0, 1));
        let v = DiscoveredVehicle::from_announcement(ip, &ann);
        assert_eq!(v.ip, ip);
        assert_eq!(v.vin_str(), Some("LPSVSEDEXXXXXXXXX"));
        assert_eq!(v.logical_address, 0x1021);
        assert_eq!(v.eid, [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    }

    #[test]
    fn vin_str_none_for_invalid_utf8() {
        // A VIN with non-UTF-8 bytes yields None rather than garbage.
        let v = DiscoveredVehicle {
            ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            vin: [0xFF; 17],
            logical_address: 0,
            eid: [0; 6],
        };
        assert_eq!(v.vin_str(), None);
    }

    #[test]
    fn link_local_addresses_on_interfaces_that_are_up_come_first() {
        let down_vpn = (false, Ipv4Addr::new(169, 254, 83, 107));
        let lan = (true, Ipv4Addr::new(192, 168, 1, 20));
        let cable = (true, Ipv4Addr::new(169, 254, 12, 34));
        assert_eq!(
            link_local_up_first([down_vpn, lan, cable]),
            vec![cable.1, down_vpn.1]
        );
        assert!(link_local_up_first([lan]).is_empty());
    }

    #[test]
    fn broadcast_addr_for_link_local_and_other() {
        // Link-local binds use the subnet broadcast; everything else the limited one.
        assert_eq!(
            broadcast_addr_for(Ipv4Addr::new(169, 254, 3, 4)),
            Ipv4Addr::new(169, 254, 255, 255)
        );
        assert_eq!(
            broadcast_addr_for(Ipv4Addr::UNSPECIFIED),
            Ipv4Addr::BROADCAST
        );
    }
}
