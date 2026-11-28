//! Live data PID catalogue for Polestar 2 / CMA.
//!
//! These are DIDs that return rapidly-changing values worth polling in a loop
//! (motor speed/torque, HV current, temperatures, climate pressures, …), each
//! paired with a decoder that turns the raw bytes into a physical `f64`.
//!
//! The byte-level scalings were verified against community PID references and
//! cross-checked with physics (e.g. P = V·I, shaft power = torque·ω).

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

fn ld_u16(d: &[u8]) -> Option<f64> {
    Some(u16::from_be_bytes([*d.first()?, *d.get(1)?]) as f64)
}
fn ld_i16(d: &[u8]) -> Option<f64> {
    Some(i16::from_be_bytes([*d.first()?, *d.get(1)?]) as f64)
}
fn ld_i16_x01(d: &[u8]) -> Option<f64> {
    ld_i16(d).map(|v| v * 0.1)
}
/// A u16 with 0xFFFE and 0xFFFF treated as no value, for unsigned
/// quantities (temperatures, positive voltages) where they can't be real.
fn ld_u16_valid(d: &[u8]) -> Option<f64> {
    let v = u16::from_be_bytes([*d.first()?, *d.get(1)?]);
    (v < 0xFFFE).then_some(v as f64)
}
fn ld_u16_x01(d: &[u8]) -> Option<f64> {
    ld_u16_valid(d).map(|v| v * 0.1)
}
/// Signed temperature in 0.1 °C. The BECM coolant and CCM evaporator
/// temperatures go below 0 °C (heat pump drawing from the pack, 2026-11-24:
/// 0xFFFD = -0.3 °C, which an unsigned read showed as 6553.3).
fn ld_temp_x01(d: &[u8]) -> Option<f64> {
    ld_i16_x01(d)
}
fn ld_u16_x001(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v * 0.01)
}
fn ld_i16_x001(d: &[u8]) -> Option<f64> {
    ld_i16(d).map(|v| v * 0.01)
}
fn ld_soc(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v / 14.75)
}
fn ld_soc_cs(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v * 656.02 / 1000.0)
}
fn ld_soh(d: &[u8]) -> Option<f64> {
    if d.len() < 4 {
        return None;
    }
    Some(u16::from_be_bytes([d[2], d[3]]) as f64 * 0.01)
}
fn ld_u24_pwr(d: &[u8]) -> Option<f64> {
    if d.len() < 3 {
        return None;
    }
    let v = ((d[0] as u32) << 16) | ((d[1] as u32) << 8) | (d[2] as u32);
    Some(v as f64 * 2.56 / 10000.0)
}
fn ld_12v(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v / 1000.0)
}
fn ld_i32_x01(d: &[u8]) -> Option<f64> {
    if d.len() < 4 {
        return None;
    }
    Some(i32::from_be_bytes([d[0], d[1], d[2], d[3]]) as f64 * 0.1)
}
fn ld_u16_x025(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v * 0.25)
}
/// Inverter HV current: signed, 0.1 A, no offset. Verified 2026-11-21: the
/// two inverters add up to the pack current minus auxiliaries (403.9 +
/// 405.1 A at 822 A pack current; 70.6 + 70.9 A at 150 A). The earlier
/// `raw * 0.1 - 40` came up 80 A short and turned 0xFFFF (-0.1 A at
/// standstill) into 6513.5 A.
fn ld_inv_current(d: &[u8]) -> Option<f64> {
    ld_i16_x01(d)
}
fn ld_coolant_in(d: &[u8]) -> Option<f64> {
    if d.len() < 4 {
        return None;
    }
    Some(u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as f64 - 40.0)
}
fn ld_coolant_out(d: &[u8]) -> Option<f64> {
    if d.len() < 8 {
        return None;
    }
    Some(u32::from_be_bytes([d[4], d[5], d[6], d[7]]) as f64 - 40.0)
}
fn ld_u8(d: &[u8]) -> Option<f64> {
    d.first().map(|&v| v as f64)
}
fn ld_torque(d: &[u8]) -> Option<f64> {
    if d.len() < 4 {
        return None;
    }
    Some((i32::from_be_bytes([d[0], d[1], d[2], d[3]]) - 1024) as f64 * 0.1)
}
fn ld_kelvin(d: &[u8]) -> Option<f64> {
    let v = u16::from_be_bytes([*d.first()?, *d.get(1)?]);
    if v == 0xFFFF {
        return None;
    }
    Some(v as f64 * 0.1 - 273.14)
}
fn ld_comp_rpm(d: &[u8]) -> Option<f64> {
    d.get(2).map(|&v| v as f64 * 50.0)
}
fn ld_press(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v * 0.001)
}
fn ld_pt_temp(d: &[u8]) -> Option<f64> {
    if d.len() < 4 {
        return None;
    }
    Some(u16::from_be_bytes([d[2], d[3]]) as f64 * 0.01 - 40.0)
}
fn ld_heater_in(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v * 0.01 - 40.0)
}
fn ld_heater_out(d: &[u8]) -> Option<f64> {
    if d.len() < 4 {
        return None;
    }
    Some(u16::from_be_bytes([d[2], d[3]]) as f64 * 0.01 - 40.0)
}
fn ld_cem_v(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v * 0.025 + 5.0)
}
fn ld_cem_a(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v * 6.25 / 100.0 - 512.0)
}
fn ld_obc_lock(d: &[u8]) -> Option<f64> {
    d.first().map(|&v| if v == 2 { 1.0 } else { 0.0 })
}
fn ld_obc_cable(d: &[u8]) -> Option<f64> {
    ld_u16(d).map(|v| v * 0.1 - 410.0)
}
/// SAE J1979 temperature byte: A - 40 °C.
fn ld_obd_temp(d: &[u8]) -> Option<f64> {
    d.first().map(|&v| v as f64 - 40.0)
}
/// SAE J1979 percentage byte: A × 100 / 255.
fn ld_obd_pct(d: &[u8]) -> Option<f64> {
    d.first().map(|&v| v as f64 * 100.0 / 255.0)
}
/// Big-endian IEEE-754 float32 (VCU1 0xEExx/0xEFxx, ECM 0xEE41 …).
fn ld_f32(d: &[u8]) -> Option<f64> {
    let v = f32::from_be_bytes(d.get(..4)?.try_into().ok()?);
    v.is_finite().then_some(v as f64)
}

/// All catalogued live PIDs. Indices are stable and used as selection keys.
pub static LIVE_PIDS: &[LivePid] = &[
    // BECM (0x1635) — HV Battery
    LivePid {
        key: "becm_voltage_V",
        label: "Voltage",
        unit: "V",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4803,
        decimals: 0,
        decode: ld_u16,
    },
    LivePid {
        key: "becm_current_A",
        label: "Current",
        unit: "A",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4802,
        decimals: 1,
        decode: ld_i16_x01,
    },
    LivePid {
        key: "becm_soc_pct",
        label: "SoC",
        unit: "%",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4A89,
        decimals: 1,
        decode: ld_soc,
    },
    LivePid {
        key: "becm_soc_cs_pct",
        label: "SoC (alt)",
        unit: "%",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4028,
        decimals: 1,
        decode: ld_soc_cs,
    },
    LivePid {
        key: "becm_soh_pct",
        label: "SoH",
        unit: "%",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x496D,
        decimals: 2,
        decode: ld_soh,
    },
    LivePid {
        key: "becm_power_kW",
        label: "Power",
        unit: "kW",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4A88,
        decimals: 0,
        decode: ld_i16,
    },
    LivePid {
        key: "becm_cellsum_V",
        label: "Cell sum",
        unit: "V",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x497C,
        decimals: 2,
        decode: ld_u16_x001,
    },
    LivePid {
        key: "becm_coolant_in_C",
        label: "Coolant in",
        unit: "°C",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4804,
        decimals: 1,
        decode: ld_temp_x01,
    },
    LivePid {
        key: "becm_coolant_out_C",
        label: "Coolant out",
        unit: "°C",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4990,
        decimals: 1,
        decode: ld_temp_x01,
    },
    LivePid {
        key: "becm_contactor_V",
        label: "Contactor V",
        unit: "V",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4857,
        decimals: 1,
        decode: ld_u16_x01,
    },
    LivePid {
        key: "becm_ihfa_fuse_V",
        label: "IHFA fuse V",
        unit: "V",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4858,
        decimals: 1,
        decode: ld_u16_x01,
    },
    LivePid {
        key: "becm_iem_fuse_V",
        label: "IEM fuse V",
        unit: "V",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4859,
        decimals: 1,
        decode: ld_u16_x01,
    },
    LivePid {
        key: "becm_neg_contactor_V",
        label: "Neg contactor V",
        unit: "V",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4A58,
        decimals: 1,
        decode: ld_i16_x01,
    },
    LivePid {
        key: "becm_charge_lim_kW",
        label: "Charge limit",
        unit: "kW",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x489C,
        decimals: 1,
        decode: ld_u24_pwr,
    },
    LivePid {
        key: "becm_discharge_lim_kW",
        label: "Discharge limit",
        unit: "kW",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x489E,
        decimals: 1,
        decode: ld_u24_pwr,
    },
    LivePid {
        key: "becm_12v_V",
        label: "12V supply",
        unit: "V",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0xF442,
        decimals: 3,
        decode: ld_12v,
    },
    // IEM (0x1637) — Rear motor
    LivePid {
        key: "iem_winding1_C",
        label: "Winding 1",
        unit: "°C",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0x4A00,
        decimals: 1,
        decode: ld_i32_x01,
    },
    LivePid {
        key: "iem_winding2_C",
        label: "Winding 2",
        unit: "°C",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0x4A01,
        decimals: 1,
        decode: ld_i32_x01,
    },
    LivePid {
        key: "iem_speed_rpm",
        label: "Speed",
        unit: "rpm",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0x4A0E,
        decimals: 0,
        decode: ld_i32_x01,
    },
    LivePid {
        key: "iem_hv_voltage_V",
        label: "HV voltage",
        unit: "V",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0x985C,
        decimals: 1,
        decode: ld_u16_x025,
    },
    LivePid {
        key: "iem_hv_current_A",
        label: "HV current",
        unit: "A",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0x9861,
        decimals: 1,
        decode: ld_inv_current,
    },
    LivePid {
        key: "iem_coolant_in_C",
        label: "Coolant in",
        unit: "°C",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0x985E,
        decimals: 0,
        decode: ld_coolant_in,
    },
    LivePid {
        key: "iem_coolant_out_C",
        label: "Coolant out",
        unit: "°C",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0x985E,
        decimals: 0,
        decode: ld_coolant_out,
    },
    LivePid {
        key: "iem_speed_kmh",
        label: "Vehicle speed",
        unit: "km/h",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0xF40D,
        decimals: 0,
        decode: ld_u8,
    },
    LivePid {
        key: "iem_torque_Nm",
        label: "Torque",
        unit: "Nm",
        group: "IEM · ERAD inverter",
        ecu: 0x1637,
        did: 0x49D4,
        decimals: 1,
        decode: ld_torque,
    },
    // IHFA (0x1692) — Front motor
    LivePid {
        key: "ihfa_torque_Nm",
        label: "Torque",
        unit: "Nm",
        group: "IHFA · HV front axle",
        ecu: 0x1692,
        did: 0x49D4,
        decimals: 1,
        decode: ld_torque,
    },
    LivePid {
        key: "ihfa_hv_voltage_V",
        label: "HV voltage",
        unit: "V",
        group: "IHFA · HV front axle",
        ecu: 0x1692,
        did: 0x985C,
        decimals: 1,
        decode: ld_u16_x025,
    },
    LivePid {
        key: "ihfa_hv_current_A",
        label: "HV current",
        unit: "A",
        group: "IHFA · HV front axle",
        ecu: 0x1692,
        did: 0x9861,
        decimals: 1,
        decode: ld_inv_current,
    },
    LivePid {
        key: "ihfa_coolant_in_C",
        label: "Coolant in",
        unit: "°C",
        group: "IHFA · HV front axle",
        ecu: 0x1692,
        did: 0x985E,
        decimals: 0,
        decode: ld_coolant_in,
    },
    LivePid {
        key: "ihfa_coolant_out_C",
        label: "Coolant out",
        unit: "°C",
        group: "IHFA · HV front axle",
        ecu: 0x1692,
        did: 0x985E,
        decimals: 0,
        decode: ld_coolant_out,
    },
    // ECM (0x1630) — Thermal
    LivePid {
        key: "ecm_comp_in_C",
        label: "Compressor in",
        unit: "°C",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE36,
        decimals: 1,
        decode: ld_kelvin,
    },
    LivePid {
        key: "ecm_condenser_C",
        label: "Condenser",
        unit: "°C",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE40,
        decimals: 1,
        decode: ld_kelvin,
    },
    LivePid {
        key: "ecm_batt_cool_C",
        label: "Battery cooling",
        unit: "°C",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE46,
        decimals: 1,
        decode: ld_kelvin,
    },
    LivePid {
        key: "ecm_heatex_C",
        label: "Heat exchanger",
        unit: "°C",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE47,
        decimals: 1,
        decode: ld_kelvin,
    },
    LivePid {
        key: "ecm_fan_pct",
        label: "Radiator fan",
        unit: "%",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE62,
        decimals: 1,
        decode: ld_u16_x001,
    },
    // VCU1 (0x1602) — Climate
    LivePid {
        key: "vcu_comp_rpm",
        label: "Compressor speed",
        unit: "rpm",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x032F,
        decimals: 0,
        decode: ld_comp_rpm,
    },
    LivePid {
        key: "vcu_inlet_bar",
        label: "Inlet pressure",
        unit: "bar",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x0303,
        decimals: 2,
        decode: ld_press,
    },
    LivePid {
        key: "vcu_inlet_C",
        label: "Inlet temp",
        unit: "°C",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x0303,
        decimals: 1,
        decode: ld_pt_temp,
    },
    LivePid {
        key: "vcu_outlet_bar",
        label: "Outlet pressure",
        unit: "bar",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x0329,
        decimals: 2,
        decode: ld_press,
    },
    LivePid {
        key: "vcu_outlet_C",
        label: "Outlet temp",
        unit: "°C",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x0329,
        decimals: 1,
        decode: ld_pt_temp,
    },
    LivePid {
        key: "vcu_heater_in_C",
        label: "Heater in",
        unit: "°C",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x032B,
        decimals: 1,
        decode: ld_heater_in,
    },
    LivePid {
        key: "vcu_heater_out_C",
        label: "Heater out",
        unit: "°C",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x032B,
        decimals: 1,
        decode: ld_heater_out,
    },
    // CEM (0x1A01) — 12V
    LivePid {
        key: "cem_12v_soc_pct",
        label: "12V SoC",
        unit: "%",
        group: "CEM · 12V system",
        ecu: 0x1A01,
        did: 0x4028,
        decimals: 1,
        decode: ld_u16_x01,
    },
    LivePid {
        key: "cem_12v_voltage_V",
        label: "12V voltage",
        unit: "V",
        group: "CEM · 12V system",
        ecu: 0x1A01,
        did: 0x40CD,
        decimals: 2,
        decode: ld_cem_v,
    },
    LivePid {
        key: "cem_12v_current_A",
        label: "12V current",
        unit: "A",
        group: "CEM · 12V system",
        ecu: 0x1A01,
        did: 0x4090,
        decimals: 1,
        decode: ld_cem_a,
    },
    // CCM (0x1A11) — Cabin
    LivePid {
        key: "ccm_evaporator_C",
        label: "Evaporator",
        unit: "°C",
        group: "CCM · Cabin",
        ecu: 0x1A11,
        did: 0x984F,
        decimals: 1,
        decode: ld_temp_x01,
    },
    // OBC (0x1634) — Charger
    LivePid {
        key: "obc_socket_locked",
        label: "Socket locked",
        unit: "",
        group: "OBC · Charger",
        ecu: 0x1634,
        did: 0xEE8C,
        decimals: 0,
        decode: ld_obc_lock,
    },
    LivePid {
        key: "obc_cable_current_A",
        label: "Cable current",
        unit: "A",
        group: "OBC · Charger",
        ecu: 0x1634,
        did: 0xEE8D,
        decimals: 1,
        decode: ld_obc_cable,
    },
    // Found 2026-11-21 during an 8 A single-phase AC charge (0 when unplugged).
    LivePid {
        key: "obc_ac_current_A",
        label: "AC current",
        unit: "A",
        group: "OBC · Charger",
        ecu: 0x1634,
        did: 0xEE81,
        decimals: 1,
        decode: ld_u16_x01,
    },
    LivePid {
        key: "obc_ac_power_W",
        label: "AC input power",
        unit: "W",
        group: "OBC · Charger",
        ecu: 0x1634,
        did: 0xFD2C,
        decimals: 0,
        decode: ld_u16_valid,
    },
    LivePid {
        key: "obc_grid_Hz",
        label: "Grid frequency",
        unit: "Hz",
        group: "OBC · Charger",
        ecu: 0x1634,
        did: 0xEE80,
        decimals: 0,
        decode: ld_u8,
    },
    LivePid {
        key: "obc_evse_limit_A",
        label: "Station limit",
        unit: "A",
        group: "OBC · Charger",
        ecu: 0x1634,
        did: 0xEEA7,
        decimals: 1,
        decode: ld_u16_x01,
    },
    // More refrigerant pressure/temperature sensors (same layout as 0x0303 /
    // 0x0329; all read the same ~4.8 bar with the compressor off, so one
    // circuit). Positions inferred from one heat-pump-on snapshot
    // (2026-11-21): 0x0308 low side (2.75 bar, -3 C), 0x032A high side with
    // liquid ~6 K below boiling (after the condenser?), 0x032C intermediate
    // (4.35 bar). Appended at the end so preset indices stay valid.
    LivePid {
        key: "vcu_refr2_bar",
        label: "Refrigerant 2 p",
        unit: "bar",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x0308,
        decimals: 2,
        decode: ld_press,
    },
    LivePid {
        key: "vcu_refr2_C",
        label: "Refrigerant 2 T",
        unit: "°C",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x0308,
        decimals: 1,
        decode: ld_pt_temp,
    },
    LivePid {
        key: "vcu_refr3_bar",
        label: "Refrigerant 3 p",
        unit: "bar",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x032A,
        decimals: 2,
        decode: ld_press,
    },
    LivePid {
        key: "vcu_refr3_C",
        label: "Refrigerant 3 T",
        unit: "°C",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x032A,
        decimals: 1,
        decode: ld_pt_temp,
    },
    LivePid {
        key: "vcu_refr4_bar",
        label: "Refrigerant 4 p",
        unit: "bar",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x032C,
        decimals: 2,
        decode: ld_press,
    },
    LivePid {
        key: "vcu_refr4_C",
        label: "Refrigerant 4 T",
        unit: "°C",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x032C,
        decimals: 1,
        decode: ld_pt_temp,
    },
    // Pack coolant heat flow (BECM). 0xD965 = coolant in - out across the
    // pack, 0.01 K (590 = 32.6 - 26.7 C exactly), non-zero only during
    // active pack heating. 0xD961 is a signed heat flow into the pack in W:
    // +3.8 kW while the pack was heated on AC (2026-11-21), -340 to -750 W
    // while the heat pump drew heat out of the battery coolant for the cabin
    // (2026-11-23), and exactly 0 while the coolant pump stood still (so it
    // is computed from flow x dT). 0xD963 tracked 0xD961 during AC heating
    // but stayed 0 on 2026-11-23. Keys kept from the first guess ("heat
    // power") so earlier logs stay comparable.
    LivePid {
        key: "becm_heat_power_W",
        label: "Pack heat flow (+in)",
        unit: "W",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0xD961,
        decimals: 0,
        decode: ld_i16,
    },
    LivePid {
        key: "becm_heat_power2_W",
        label: "Pack heating 2 (prob.)",
        unit: "W",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0xD963,
        decimals: 0,
        decode: ld_i16,
    },
    LivePid {
        key: "becm_coolant_dT_K",
        label: "Coolant ΔT in pack",
        unit: "K",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0xD965,
        decimals: 2,
        decode: ld_i16_x001,
    },
    // Heat-pump candidates from on/off/on sweeps with parked preconditioning
    // (2026-11-23, ~3 C). Values are "on 1 / off / on 2"; meanings beyond
    // the compressor speed are guesses to be confirmed by logging a cycle.
    // VCU1 0x0302: 800 / 0 / 4000, the compressor speed (the logger's
    // 0x032F byte read 800 and 4000 rpm at the same moments).
    LivePid {
        key: "vcu_comp_speed_rpm",
        label: "Compressor speed (0x0302)",
        unit: "rpm",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x0302,
        decimals: 0,
        decode: ld_u16,
    },
    // VCU1 0xEF28 (float): the compressor speed target; leads 0x0302 on
    // every ramp and stop (750 while the speed was still 1850, 2026-11-24).
    LivePid {
        key: "vcu_comp_target_rpm",
        label: "Compressor target (0xEF28)",
        unit: "rpm",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0xEF28,
        decimals: 0,
        decode: ld_f32,
    },
    // VCU1 0xEEB7 (float): 2666 / 0 / 2722, unknown (power in W?).
    LivePid {
        key: "vcu_hp_eeb7",
        label: "Heat pump 0xEEB7",
        unit: "",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0xEEB7,
        decimals: 0,
        decode: ld_f32,
    },
    // VCU1 0xEEA6 (float): 6938-6969 whenever the heat pump is requested,
    // 0 otherwise: a limit or capacity rather than a demand.
    LivePid {
        key: "vcu_hp_eea6",
        label: "Heat pump 0xEEA6",
        unit: "",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0xEEA6,
        decimals: 0,
        decode: ld_f32,
    },
    // VCU1 0xEF24 (float): 14.96 / 0 / 9.28, unknown (a pressure target in bar?).
    LivePid {
        key: "vcu_hp_ef24",
        label: "Heat pump 0xEF24",
        unit: "",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0xEF24,
        decimals: 2,
        decode: ld_f32,
    },
    // VCU1 0x0342 (= 0xEF37): 18 / 0 / 18, a heat-pump mode code?
    LivePid {
        key: "vcu_hp_mode",
        label: "Heat pump mode? (0x0342)",
        unit: "",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0x0342,
        decimals: 0,
        decode: ld_u8,
    },
    // VCU1 0xEF23 (float): 6 idle, rose to ~150 with the cabin blower and
    // fell back with it: cabin air side (blend door or air heat?).
    LivePid {
        key: "vcu_hp_ef23",
        label: "Heat pump 0xEF23",
        unit: "",
        group: "VCU · Climate",
        ecu: 0x1602,
        did: 0xEF23,
        decimals: 0,
        decode: ld_f32,
    },
    // CCM 0x9855: cabin blower speed; started only once the heater loop
    // reached ~30 °C and stopped first at climate off (2026-11-24).
    LivePid {
        key: "ccm_blower_rpm",
        label: "Blower (0x9855)",
        unit: "rpm",
        group: "CCM · Cabin",
        ecu: 0x1A11,
        did: 0x9855,
        decimals: 0,
        decode: ld_u16,
    },
    // CCM 0x4387: 0 off / 100 on, a flap or blower demand in %?
    LivePid {
        key: "ccm_4387_pct",
        label: "Cabin 0x4387",
        unit: "%",
        group: "CCM · Cabin",
        ecu: 0x1A11,
        did: 0x4387,
        decimals: 0,
        decode: ld_u8,
    },
    // ECM 0xEE59 / 0xEE64 / 0xEE70 / 0xEE72: 0 off / 10000 on, i.e. 0 or
    // 100.00 %: coolant pumps or valves?
    LivePid {
        key: "ecm_ee59_pct",
        label: "Thermal 0xEE59",
        unit: "%",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE59,
        decimals: 1,
        decode: ld_u16_x001,
    },
    LivePid {
        key: "ecm_ee64_pct",
        label: "Thermal 0xEE64",
        unit: "%",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE64,
        decimals: 1,
        decode: ld_u16_x001,
    },
    LivePid {
        key: "ecm_ee70_pct",
        label: "Thermal 0xEE70",
        unit: "%",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE70,
        decimals: 1,
        decode: ld_u16_x001,
    },
    LivePid {
        key: "ecm_ee72_pct",
        label: "Thermal 0xEE72",
        unit: "%",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE72,
        decimals: 1,
        decode: ld_u16_x001,
    },
    // ECM 0xEE41 (float): ~4460 off / ~17000 on, a pump speed?
    LivePid {
        key: "ecm_ee41",
        label: "Thermal 0xEE41",
        unit: "",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE41,
        decimals: 0,
        decode: ld_f32,
    },
    // ECM 0xEE44 (float): a coolant temperature in °C; followed the heater
    // loop outlet ~2.5 K behind from 3.6 to 52 °C (2026-11-24).
    LivePid {
        key: "ecm_ee44",
        label: "Coolant 0xEE44",
        unit: "°C",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xEE44,
        decimals: 1,
        decode: ld_f32,
    },
    // BECM 0xD971: 0 when the coolant pump stands still, ~900-1500 with it
    // running (coolant flow; 0xD961 is exactly 0 whenever this is 0).
    // 0x4864: 0 with the car idle, then cycles 0/1/2 sample by sample
    // whenever climate runs or ran (2026-11-24), so not a heating mode.
    // 0xD96B: battery mode (0 idle, 2 AC charging, 3 AC with pack heating,
    // 5 DC charging; 0 throughout 2026-11-23/24).
    LivePid {
        key: "becm_coolant_flow",
        label: "Coolant flow? (0xD971)",
        unit: "",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0xD971,
        decimals: 0,
        decode: ld_u16,
    },
    LivePid {
        key: "becm_4864",
        label: "Battery 0x4864 (0/1/2)",
        unit: "",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0x4864,
        decimals: 0,
        decode: ld_u16,
    },
    LivePid {
        key: "becm_battery_mode",
        label: "Battery mode (0xD96B)",
        unit: "",
        group: "BECM · Battery",
        ecu: 0x1635,
        did: 0xD96B,
        decimals: 0,
        decode: ld_u8,
    },
    // Standard OBD values the ECM answers (0xF4xx = SAE J1979 PID 0xxx):
    // 0xF446 ambient air temperature, A - 40 (5 C in a 2.5 C garage,
    // 2026-11-23); 0xF45B battery remaining charge, A x 100 / 255 (66.7 %).
    LivePid {
        key: "ecm_ambient_C",
        label: "Outside air",
        unit: "°C",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xF446,
        decimals: 0,
        decode: ld_obd_temp,
    },
    LivePid {
        key: "ecm_obd_soc_pct",
        label: "SoC (OBD)",
        unit: "%",
        group: "ECM · Thermal",
        ecu: 0x1630,
        did: 0xF45B,
        decimals: 1,
        decode: ld_obd_pct,
    },
];

/// Keys for the heating preset: pack heat flow, pack power and
/// temperatures, the heater loop, the refrigerant circuit, and the
/// heat-pump candidates (compressor, mode, blower, coolant pumps), and
/// the outside air temperature.
const HEATING_KEYS: &[&str] = &[
    "becm_power_kW",
    "becm_current_A",
    "becm_coolant_in_C",
    "becm_coolant_out_C",
    "becm_heat_power_W",
    "becm_heat_power2_W",
    "becm_coolant_dT_K",
    "vcu_heater_in_C",
    "vcu_heater_out_C",
    "vcu_comp_rpm",
    "vcu_inlet_bar",
    "vcu_inlet_C",
    "vcu_outlet_bar",
    "vcu_outlet_C",
    "ecm_heatex_C",
    "ecm_batt_cool_C",
    "obc_ac_power_W",
    "obc_socket_locked",
    "vcu_comp_speed_rpm",
    "vcu_comp_target_rpm",
    "vcu_hp_eeb7",
    "vcu_hp_eea6",
    "vcu_hp_ef24",
    "vcu_hp_mode",
    "vcu_hp_ef23",
    "ccm_blower_rpm",
    "ccm_4387_pct",
    "ecm_ee59_pct",
    "ecm_ee64_pct",
    "ecm_ee70_pct",
    "ecm_ee72_pct",
    "ecm_ee41",
    "ecm_ee44",
    "becm_coolant_flow",
    "becm_4864",
    "becm_battery_mode",
    "ecm_ambient_C",
    "ecm_obd_soc_pct",
];

/// Preset selection: heating (pack heating, heater loop, heat pump, charger).
pub fn preset_heating() -> Vec<usize> {
    select_keys(HEATING_KEYS).expect("heating keys are catalogued")
}

/// Keys added to the thermal preset after the fixed index list.
const EXTRA_THERMAL_KEYS: &[&str] = &[
    "vcu_refr2_bar",
    "vcu_refr2_C",
    "vcu_refr3_bar",
    "vcu_refr3_C",
    "vcu_refr4_bar",
    "vcu_refr4_C",
];

/// Preset selection: the 16 BECM battery PIDs.
pub fn preset_battery() -> Vec<usize> {
    (0..16).collect()
}
/// Preset selection: drivetrain (motor speed/torque/current).
pub fn preset_drivetrain() -> Vec<usize> {
    vec![0, 1, 5, 18, 19, 20, 23, 24, 25, 26, 27]
}
/// Preset selection: thermal / climate sensors.
pub fn preset_thermal() -> Vec<usize> {
    let mut v = vec![
        7, 8, 16, 17, 21, 22, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 45,
    ];
    v.extend(select_keys(EXTRA_THERMAL_KEYS).expect("extra thermal keys are catalogued"));
    v
}
/// Keys in the charging preset: pack voltage/current/power/SoC/charge limit
/// plus the charger's AC values.
const CHARGING_KEYS: &[&str] = &[
    "becm_voltage_V",
    "becm_current_A",
    "becm_power_kW",
    "becm_soc_pct",
    "becm_charge_lim_kW",
    "becm_coolant_in_C",
    "becm_coolant_out_C",
    "obc_socket_locked",
    "obc_cable_current_A",
    "obc_ac_current_A",
    "obc_ac_power_W",
    "obc_grid_Hz",
    "obc_evse_limit_A",
];

/// Preset selection: charging (pack side and charger side).
pub fn preset_charging() -> Vec<usize> {
    LIVE_PIDS
        .iter()
        .enumerate()
        .filter(|(_, p)| CHARGING_KEYS.contains(&p.key))
        .map(|(i, _)| i)
        .collect()
}

/// A preset by name: `battery`, `drivetrain`, `thermal`, `charging`,
/// `heating`, `all`.
pub fn preset(name: &str) -> Option<Vec<usize>> {
    match name {
        "battery" => Some(preset_battery()),
        "drivetrain" => Some(preset_drivetrain()),
        "thermal" => Some(preset_thermal()),
        "charging" => Some(preset_charging()),
        "heating" => Some(preset_heating()),
        "all" => Some(preset_all()),
        _ => None,
    }
}

/// Select PIDs by key; errors on an unknown key.
pub fn select_keys(keys: &[&str]) -> Result<Vec<usize>, String> {
    keys.iter()
        .map(|k| {
            LIVE_PIDS
                .iter()
                .position(|p| p.key == *k)
                .ok_or_else(|| format!("unknown PID key '{k}'"))
        })
        .collect()
}

/// Preset selection: every catalogued PID.
pub fn preset_all() -> Vec<usize> {
    (0..LIVE_PIDS.len()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heating_values_decode_and_have_a_preset() {
        let get = |k: &str| LIVE_PIDS.iter().find(|p| p.key == k).unwrap();
        // From the AC-heating sweep: 3757 W, 5.90 K; zero when not heating.
        assert!(close(
            (get("becm_heat_power_W").decode)(&[0x0E, 0xAD]),
            3757.0
        ));
        assert!(close(
            (get("becm_coolant_dT_K").decode)(&[0x02, 0x4E]),
            5.90
        ));
        assert!(
            close((get("becm_coolant_dT_K").decode)(&[0xFF, 0x9C]), -1.0),
            "signed"
        );
        let h = preset("heating").unwrap();
        assert_eq!(h.len(), HEATING_KEYS.len());
    }

    #[test]
    fn extra_refrigerant_sensors_decode_and_are_in_the_thermal_preset() {
        // 0x032A from 2026-11-21 (heat pump on): 9.78 bar, 31.6 C.
        let raw = [0x26, 0x34, 0x1B, 0xF8];
        let get = |k: &str| LIVE_PIDS.iter().find(|p| p.key == k).unwrap();
        assert!(close((get("vcu_refr3_bar").decode)(&raw), 9.78));
        assert!(close((get("vcu_refr3_C").decode)(&raw), 31.6));
        let thermal = preset_thermal();
        for k in EXTRA_THERMAL_KEYS {
            assert!(thermal.contains(&select_keys(&[k]).unwrap()[0]), "{k}");
        }
        assert_eq!(preset_drivetrain()[3], 18, "existing indices unchanged");
    }

    #[test]
    fn heat_pump_candidates_decode() {
        // Raw replies from the 2026-11-23 heat-pump-on sweep.
        let get = |k: &str| LIVE_PIDS.iter().find(|p| p.key == k).unwrap();
        assert!(close(
            (get("vcu_comp_speed_rpm").decode)(&[0x0F, 0xA0]),
            4000.0
        ));
        assert!(close(
            (get("vcu_comp_target_rpm").decode)(&[0x45, 0x7A, 0x00, 0x00]),
            4000.0
        ));
        assert!(close((get("ecm_ee59_pct").decode)(&[0x27, 0x10]), 100.0));
        assert!(
            close((get("becm_heat_power_W").decode)(&[0xFE, 0x83]), -381.0),
            "heat out of the pack"
        );
        assert!(close((get("ecm_ambient_C").decode)(&[0x2D]), 5.0));
        assert!(((get("ecm_obd_soc_pct").decode)(&[0xAA]).unwrap() - 66.67).abs() < 0.01);
        assert_eq!(
            ld_f32(&[0x7F, 0xC0, 0x00, 0x00]),
            None,
            "NaN is not a value"
        );
        assert_eq!(ld_f32(&[0x45, 0x7A]), None, "too short");
    }

    #[test]
    fn coolant_temperatures_below_zero_are_negative() {
        let get = |k: &str| LIVE_PIDS.iter().find(|p| p.key == k).unwrap();
        for k in [
            "becm_coolant_in_C",
            "becm_coolant_out_C",
            "ccm_evaporator_C",
        ] {
            assert!(close((get(k).decode)(&[0xFF, 0xFD]), -0.3), "{k}");
            assert!(close((get(k).decode)(&[0x00, 0x22]), 3.4), "{k}");
        }
    }

    fn close(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-9)
    }

    #[test]
    fn inverter_current_is_signed_tenths_of_an_amp() {
        // 0xFFFF at standstill is -0.1 A, not "invalid".
        assert!(close(ld_inv_current(&[0xFF, 0xFF]), -0.1));
        // A full-power pull: ~404 A per inverter.
        assert!(close(ld_inv_current(&[0x0F, 0xC7]), 403.9));
        // Regen: negative.
        assert!(close(ld_inv_current(&[0xFE, 0x0C]), -50.0));
    }

    #[test]
    fn negative_contactor_voltage_is_signed() {
        let pid = LIVE_PIDS
            .iter()
            .find(|p| p.key == "becm_neg_contactor_V")
            .unwrap();
        assert!(close((pid.decode)(&[0xFF, 0xFE]), -0.2));
    }

    #[test]
    fn unsigned_markers_are_not_values() {
        assert_eq!(ld_u16_x01(&[0xFF, 0xFE]), None);
        assert_eq!(ld_u16_x01(&[0xFF, 0xFF]), None);
        assert!(close(ld_u16_x01(&[0x10, 0xC2]), 429.0));
        assert_eq!(ld_u16_x01(&[0x00]), None);
    }

    #[test]
    fn charger_values_from_the_ac_charge() {
        let get = |k: &str| LIVE_PIDS.iter().find(|p| p.key == k).unwrap();
        assert!(close((get("obc_ac_current_A").decode)(&[0x00, 0x4F]), 7.9));
        assert!(close(
            (get("obc_ac_power_W").decode)(&[0x06, 0xDC, 0x04, 0xB6]),
            1756.0
        ));
        assert!(close((get("obc_grid_Hz").decode)(&[0x32]), 50.0));
        assert!(close((get("obc_evse_limit_A").decode)(&[0x00, 0x50]), 8.0));
    }

    #[test]
    fn presets_and_key_selection() {
        let charging = preset("charging").unwrap();
        assert_eq!(charging.len(), CHARGING_KEYS.len());
        assert!(preset("nope").is_none());
        assert_eq!(
            select_keys(&["becm_soc_pct", "obc_grid_Hz"]).unwrap().len(),
            2
        );
        assert!(select_keys(&["becm_soc_pct", "bogus"]).is_err());
    }

    #[test]
    fn live_pid_keys_are_unique() {
        let mut keys: Vec<&str> = LIVE_PIDS.iter().map(|p| p.key).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    // Each preset returns valid, distinct indices of the PIDs it names.
    #[test]
    fn presets_select_the_expected_pids() {
        let key = |i: usize| LIVE_PIDS[i].key;
        let heating = preset_heating();
        assert_eq!(
            heating.iter().map(|&i| key(i)).collect::<Vec<_>>(),
            HEATING_KEYS
        );
        let battery = preset_battery();
        assert_eq!(battery.len(), 16);
        assert!(
            battery.iter().all(|&i| LIVE_PIDS[i].ecu == 0x1635),
            "all BECM"
        );
        let charging = preset_charging();
        assert!(charging.iter().all(|&i| CHARGING_KEYS.contains(&key(i))));
        assert_eq!(charging.len(), CHARGING_KEYS.len());
        let all = preset_all();
        assert_eq!(all.len(), LIVE_PIDS.len());
        assert_eq!(all.last(), Some(&(LIVE_PIDS.len() - 1)));
    }
}
