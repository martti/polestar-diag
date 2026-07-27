//! Live data PID catalogue for Polestar 2 / CMA.
//!
//! These are DIDs that return rapidly-changing values worth polling in a loop
//! (motor speed/torque, HV current, temperatures, climate pressures, …), each
//! paired with a decoder that turns the raw bytes into a physical `f64`.
//!
//! The byte-level scalings were verified against community PID references and
//! cross-checked with physics (e.g. P = V·I, shaft power = torque·ω). See the
//! PID scaling notes under `docs/`.

/// One pollable live data point: where to read it and how to decode it.
pub struct LivePid {
    /// Stable machine key / CSV column name, e.g. `"iem_torque_Nm"`. Unlike
    /// `label`/`group` (which are display text), this never changes, so log
    /// columns and external scripts stay valid.
    pub key: &'static str,
    /// Short display label, e.g. `"Torque"`.
    pub label: &'static str,
    /// Unit string, e.g. `"Nm"` (empty for unitless).
    pub unit: &'static str,
    /// Grouping header, e.g. `"BECM · Battery"`.
    pub group: &'static str,
    /// ECU DoIP logical address to query.
    pub ecu: u16,
    /// Data Identifier to read.
    pub did: u16,
    /// Suggested number of decimal places for display.
    pub decimals: u8,
    /// Decoder: raw `0x22` response data bytes → physical value.
    pub decode: fn(&[u8]) -> Option<f64>,
}

fn ld_u16(d: &[u8]) -> Option<f64> { Some(u16::from_be_bytes([*d.first()?, *d.get(1)?]) as f64) }
fn ld_i16(d: &[u8]) -> Option<f64> { Some(i16::from_be_bytes([*d.first()?, *d.get(1)?]) as f64) }
fn ld_i16_x01(d: &[u8]) -> Option<f64> { ld_i16(d).map(|v| v * 0.1) }
fn ld_u16_x01(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 0.1) }
fn ld_u16_x001(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 0.01) }
fn ld_soc(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v / 14.75) }
fn ld_soc_cs(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 656.02 / 1000.0) }
fn ld_soh(d: &[u8]) -> Option<f64> {
    if d.len() < 4 { return None }
    Some(u16::from_be_bytes([d[2], d[3]]) as f64 * 0.01)
}
fn ld_u24_pwr(d: &[u8]) -> Option<f64> {
    if d.len() < 3 { return None }
    let v = ((d[0] as u32) << 16) | ((d[1] as u32) << 8) | (d[2] as u32);
    Some(v as f64 * 2.56 / 10000.0)
}
fn ld_12v(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v / 1000.0) }
fn ld_i32_x01(d: &[u8]) -> Option<f64> {
    if d.len() < 4 { return None }
    Some(i32::from_be_bytes([d[0], d[1], d[2], d[3]]) as f64 * 0.1)
}
fn ld_u16_x025(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 0.25) }
fn ld_inv_current(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 0.1 - 40.0) }
fn ld_coolant_in(d: &[u8]) -> Option<f64> {
    if d.len() < 4 { return None }
    Some(u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as f64 - 40.0)
}
fn ld_coolant_out(d: &[u8]) -> Option<f64> {
    if d.len() < 8 { return None }
    Some(u32::from_be_bytes([d[4], d[5], d[6], d[7]]) as f64 - 40.0)
}
fn ld_u8(d: &[u8]) -> Option<f64> { d.first().map(|&v| v as f64) }
fn ld_torque(d: &[u8]) -> Option<f64> {
    if d.len() < 4 { return None }
    Some((i32::from_be_bytes([d[0], d[1], d[2], d[3]]) - 1024) as f64 * 0.1)
}
fn ld_kelvin(d: &[u8]) -> Option<f64> {
    let v = u16::from_be_bytes([*d.first()?, *d.get(1)?]);
    if v == 0xFFFF { return None }
    Some(v as f64 * 0.1 - 273.14)
}
fn ld_comp_rpm(d: &[u8]) -> Option<f64> { d.get(2).map(|&v| v as f64 * 50.0) }
fn ld_press(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 0.001) }
fn ld_pt_temp(d: &[u8]) -> Option<f64> {
    if d.len() < 4 { return None }
    Some(u16::from_be_bytes([d[2], d[3]]) as f64 * 0.01 - 40.0)
}
fn ld_heater_in(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 0.01 - 40.0) }
fn ld_heater_out(d: &[u8]) -> Option<f64> {
    if d.len() < 4 { return None }
    Some(u16::from_be_bytes([d[2], d[3]]) as f64 * 0.01 - 40.0)
}
fn ld_cem_v(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 0.025 + 5.0) }
fn ld_cem_a(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 6.25 / 100.0 - 512.0) }
fn ld_obc_lock(d: &[u8]) -> Option<f64> { d.first().map(|&v| if v == 2 { 1.0 } else { 0.0 }) }
fn ld_obc_cable(d: &[u8]) -> Option<f64> { ld_u16(d).map(|v| v * 0.1 - 410.0) }

/// All catalogued live PIDs. Indices are stable and used as selection keys.
pub static LIVE_PIDS: &[LivePid] = &[
    // BECM (0x1635) — HV Battery
    LivePid { key: "becm_voltage_V",       label: "Voltage",         unit: "V",    group: "BECM · Battery",      ecu: 0x1635, did: 0x4803, decimals: 0, decode: ld_u16 },
    LivePid { key: "becm_current_A",       label: "Current",         unit: "A",    group: "BECM · Battery",      ecu: 0x1635, did: 0x4802, decimals: 1, decode: ld_i16_x01 },
    LivePid { key: "becm_soc_pct",         label: "SoC",             unit: "%",    group: "BECM · Battery",      ecu: 0x1635, did: 0x4A89, decimals: 1, decode: ld_soc },
    LivePid { key: "becm_soc_cs_pct",      label: "SoC (alt)",       unit: "%",    group: "BECM · Battery",      ecu: 0x1635, did: 0x4028, decimals: 1, decode: ld_soc_cs },
    LivePid { key: "becm_soh_pct",         label: "SoH",             unit: "%",    group: "BECM · Battery",      ecu: 0x1635, did: 0x496D, decimals: 2, decode: ld_soh },
    LivePid { key: "becm_power_kW",        label: "Power",           unit: "kW",   group: "BECM · Battery",      ecu: 0x1635, did: 0x4A88, decimals: 0, decode: ld_i16 },
    LivePid { key: "becm_cellsum_V",       label: "Cell sum",        unit: "V",    group: "BECM · Battery",      ecu: 0x1635, did: 0x497C, decimals: 2, decode: ld_u16_x001 },
    LivePid { key: "becm_coolant_in_C",    label: "Coolant in",      unit: "°C",   group: "BECM · Battery",      ecu: 0x1635, did: 0x4804, decimals: 1, decode: ld_u16_x01 },
    LivePid { key: "becm_coolant_out_C",   label: "Coolant out",     unit: "°C",   group: "BECM · Battery",      ecu: 0x1635, did: 0x4990, decimals: 1, decode: ld_u16_x01 },
    LivePid { key: "becm_contactor_V",     label: "Contactor V",     unit: "V",    group: "BECM · Battery",      ecu: 0x1635, did: 0x4857, decimals: 1, decode: ld_u16_x01 },
    LivePid { key: "becm_ihfa_fuse_V",     label: "IHFA fuse V",     unit: "V",    group: "BECM · Battery",      ecu: 0x1635, did: 0x4858, decimals: 1, decode: ld_u16_x01 },
    LivePid { key: "becm_iem_fuse_V",      label: "IEM fuse V",      unit: "V",    group: "BECM · Battery",      ecu: 0x1635, did: 0x4859, decimals: 1, decode: ld_u16_x01 },
    LivePid { key: "becm_neg_contactor_V", label: "Neg contactor V", unit: "V",    group: "BECM · Battery",      ecu: 0x1635, did: 0x4A58, decimals: 1, decode: ld_u16_x01 },
    LivePid { key: "becm_charge_lim_kW",   label: "Charge limit",    unit: "kW",   group: "BECM · Battery",      ecu: 0x1635, did: 0x489C, decimals: 1, decode: ld_u24_pwr },
    LivePid { key: "becm_discharge_lim_kW",label: "Discharge limit", unit: "kW",   group: "BECM · Battery",      ecu: 0x1635, did: 0x489E, decimals: 1, decode: ld_u24_pwr },
    LivePid { key: "becm_12v_V",           label: "12V supply",      unit: "V",    group: "BECM · Battery",      ecu: 0x1635, did: 0xF442, decimals: 3, decode: ld_12v },
    // IEM (0x1637) — Rear motor
    LivePid { key: "iem_winding1_C",       label: "Winding 1",       unit: "°C",   group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0x4A00, decimals: 1, decode: ld_i32_x01 },
    LivePid { key: "iem_winding2_C",       label: "Winding 2",       unit: "°C",   group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0x4A01, decimals: 1, decode: ld_i32_x01 },
    LivePid { key: "iem_speed_rpm",        label: "Speed",           unit: "rpm",  group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0x4A0E, decimals: 0, decode: ld_i32_x01 },
    LivePid { key: "iem_hv_voltage_V",     label: "HV voltage",      unit: "V",    group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0x985C, decimals: 1, decode: ld_u16_x025 },
    LivePid { key: "iem_hv_current_A",     label: "HV current",      unit: "A",    group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0x9861, decimals: 1, decode: ld_inv_current },
    LivePid { key: "iem_coolant_in_C",     label: "Coolant in",      unit: "°C",   group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0x985E, decimals: 0, decode: ld_coolant_in },
    LivePid { key: "iem_coolant_out_C",    label: "Coolant out",     unit: "°C",   group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0x985E, decimals: 0, decode: ld_coolant_out },
    LivePid { key: "iem_speed_kmh",        label: "Vehicle speed",   unit: "km/h", group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0xF40D, decimals: 0, decode: ld_u8 },
    LivePid { key: "iem_torque_Nm",        label: "Torque",          unit: "Nm",   group: "IEM · ERAD inverter",    ecu: 0x1637, did: 0x49D4, decimals: 1, decode: ld_torque },
    // IHFA (0x1692) — Front motor
    LivePid { key: "ihfa_torque_Nm",       label: "Torque",          unit: "Nm",   group: "IHFA · HV front axle",  ecu: 0x1692, did: 0x49D4, decimals: 1, decode: ld_torque },
    LivePid { key: "ihfa_hv_voltage_V",    label: "HV voltage",      unit: "V",    group: "IHFA · HV front axle",  ecu: 0x1692, did: 0x985C, decimals: 1, decode: ld_u16_x025 },
    LivePid { key: "ihfa_hv_current_A",    label: "HV current",      unit: "A",    group: "IHFA · HV front axle",  ecu: 0x1692, did: 0x9861, decimals: 1, decode: ld_inv_current },
    LivePid { key: "ihfa_coolant_in_C",    label: "Coolant in",      unit: "°C",   group: "IHFA · HV front axle",  ecu: 0x1692, did: 0x985E, decimals: 0, decode: ld_coolant_in },
    LivePid { key: "ihfa_coolant_out_C",   label: "Coolant out",     unit: "°C",   group: "IHFA · HV front axle",  ecu: 0x1692, did: 0x985E, decimals: 0, decode: ld_coolant_out },
    // ECM (0x1630) — Thermal
    LivePid { key: "ecm_comp_in_C",        label: "Compressor in",   unit: "°C",   group: "ECM · Thermal",       ecu: 0x1630, did: 0xEE36, decimals: 1, decode: ld_kelvin },
    LivePid { key: "ecm_condenser_C",      label: "Condenser",       unit: "°C",   group: "ECM · Thermal",       ecu: 0x1630, did: 0xEE40, decimals: 1, decode: ld_kelvin },
    LivePid { key: "ecm_batt_cool_C",      label: "Battery cooling", unit: "°C",   group: "ECM · Thermal",       ecu: 0x1630, did: 0xEE46, decimals: 1, decode: ld_kelvin },
    LivePid { key: "ecm_heatex_C",         label: "Heat exchanger",  unit: "°C",   group: "ECM · Thermal",       ecu: 0x1630, did: 0xEE47, decimals: 1, decode: ld_kelvin },
    LivePid { key: "ecm_fan_pct",          label: "Radiator fan",    unit: "%",    group: "ECM · Thermal",       ecu: 0x1630, did: 0xEE62, decimals: 1, decode: ld_u16_x001 },
    // VCU1 (0x1602) — Climate
    LivePid { key: "vcu_comp_rpm",         label: "Compressor speed",unit: "rpm",  group: "VCU · Climate",       ecu: 0x1602, did: 0x032F, decimals: 0, decode: ld_comp_rpm },
    LivePid { key: "vcu_inlet_bar",        label: "Inlet pressure",  unit: "bar",  group: "VCU · Climate",       ecu: 0x1602, did: 0x0303, decimals: 2, decode: ld_press },
    LivePid { key: "vcu_inlet_C",          label: "Inlet temp",      unit: "°C",   group: "VCU · Climate",       ecu: 0x1602, did: 0x0303, decimals: 1, decode: ld_pt_temp },
    LivePid { key: "vcu_outlet_bar",       label: "Outlet pressure", unit: "bar",  group: "VCU · Climate",       ecu: 0x1602, did: 0x0329, decimals: 2, decode: ld_press },
    LivePid { key: "vcu_outlet_C",         label: "Outlet temp",     unit: "°C",   group: "VCU · Climate",       ecu: 0x1602, did: 0x0329, decimals: 1, decode: ld_pt_temp },
    LivePid { key: "vcu_heater_in_C",      label: "Heater in",       unit: "°C",   group: "VCU · Climate",       ecu: 0x1602, did: 0x032B, decimals: 1, decode: ld_heater_in },
    LivePid { key: "vcu_heater_out_C",     label: "Heater out",      unit: "°C",   group: "VCU · Climate",       ecu: 0x1602, did: 0x032B, decimals: 1, decode: ld_heater_out },
    // CEM (0x1A01) — 12V
    LivePid { key: "cem_12v_soc_pct",      label: "12V SoC",         unit: "%",    group: "CEM · 12V system",    ecu: 0x1A01, did: 0x4028, decimals: 1, decode: ld_u16_x01 },
    LivePid { key: "cem_12v_voltage_V",    label: "12V voltage",     unit: "V",    group: "CEM · 12V system",    ecu: 0x1A01, did: 0x40CD, decimals: 2, decode: ld_cem_v },
    LivePid { key: "cem_12v_current_A",    label: "12V current",     unit: "A",    group: "CEM · 12V system",    ecu: 0x1A01, did: 0x4090, decimals: 1, decode: ld_cem_a },
    // CCM (0x1A11) — Cabin
    LivePid { key: "ccm_evaporator_C",     label: "Evaporator",      unit: "°C",   group: "CCM · Cabin",         ecu: 0x1A11, did: 0x984F, decimals: 1, decode: ld_u16_x01 },
    // OBC (0x1634) — Charger
    LivePid { key: "obc_socket_locked",    label: "Socket locked",   unit: "",     group: "OBC · Charger",       ecu: 0x1634, did: 0xEE8C, decimals: 0, decode: ld_obc_lock },
    LivePid { key: "obc_cable_current_A",  label: "Cable current",   unit: "A",    group: "OBC · Charger",       ecu: 0x1634, did: 0xEE8D, decimals: 1, decode: ld_obc_cable },
];

/// Preset selection: the 16 BECM battery PIDs.
pub fn preset_battery() -> Vec<usize> { (0..16).collect() }
/// Preset selection: drivetrain (motor speed/torque/current).
pub fn preset_drivetrain() -> Vec<usize> {
    vec![0, 1, 5, 18, 19, 20, 23, 24, 25, 26, 27]
}
/// Preset selection: thermal / climate sensors.
pub fn preset_thermal() -> Vec<usize> {
    vec![7, 8, 16, 17, 21, 22, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 45]
}
/// Preset selection: every catalogued PID.
pub fn preset_all() -> Vec<usize> { (0..LIVE_PIDS.len()).collect() }
