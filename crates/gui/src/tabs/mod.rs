/// Battery tab: HV pack, cells, temperatures and 12V battery.
pub mod battery;
/// Connect screen: discovery or direct IP connection.
pub mod connect;
/// DID-scan tab: sweep a DID range on one ECU.
pub mod did_scan;
/// DTC tab: fault codes from every ECU, with snapshot detail.
pub mod dtcs;
/// ECU map tab: which ECUs answered the probe.
pub mod ecu_map;
/// Live-data tab: poll selected values continuously.
pub mod live;
/// Vehicle tab: identity, service, trip, software and other vehicle info.
pub mod vehicle;
