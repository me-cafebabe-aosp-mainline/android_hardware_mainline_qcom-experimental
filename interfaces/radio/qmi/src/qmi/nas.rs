//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! QMI Network Access Service (`QMI_SERVICE_NAS = 3`).

use std::time::Duration;

use crate::qmi::{le_u16, le_u32, le_u64, QmiError, ServiceId, TlvReader, TlvWriter};
use crate::qrtr::QrtrTransport;

pub const MSG_INDICATION_REGISTER: u16 = 0x0003;
pub const MSG_INITIATE_NETWORK_REGISTER: u16 = 0x0022;
pub const MSG_GET_SERVING_SYSTEM: u16 = 0x0024;
pub const MSG_GET_HOME_NETWORK: u16 = 0x0025;
pub const MSG_SET_SYS_SEL_PREF: u16 = 0x0033;
pub const MSG_GET_SYS_SEL_PREF: u16 = 0x0034;
pub const MSG_BIND_SUBSCRIPTION: u16 = 0x0045;
pub const MSG_GET_SYSTEM_INFO: u16 = 0x004D;
pub const IND_SYSTEM_INFO: u16 = 0x004E;
pub const MSG_GET_SIGNAL_INFO: u16 = 0x004F;
pub const IND_SIGNAL_INFO: u16 = 0x0051;
pub const MSG_CONFIG_SIGNAL_INFO_V2: u16 = 0x006C;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rat {
    Unknown,
    Gsm,
    Umts,
    Lte,
    Nr5g,
}

#[derive(Clone, Debug)]
pub struct RegInfo {
    pub reg_state: i32, // 0=not reg, 1=home, 2=searching, 3=denied, 5=roaming
    pub rat: Rat,
    pub lac_tac: Option<u32>,
    pub cell_id: Option<u64>,
    pub mcc: String,
    pub mnc: String,
    pub endc_available: bool,
}

impl Default for RegInfo {
    fn default() -> Self {
        Self {
            reg_state: 0,
            rat: Rat::Unknown,
            lac_tac: None,
            cell_id: None,
            mcc: String::new(),
            mnc: String::new(),
            endc_available: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct OperatorInfo {
    pub long_name: String,
    pub short_name: String,
    pub numeric: String,
}

#[derive(Clone, Debug, Default)]
pub struct SignalInfo {
    pub gsm_rssi: Option<i8>,
    pub wcdma_rssi: Option<i8>,
    pub lte_rssi: Option<i8>,
    pub lte_rsrp: Option<i16>,
    pub lte_rsrq: Option<i8>,
    pub lte_snr: Option<i16>,
    pub nr_rsrp: Option<i16>,
    pub nr_rsrq: Option<i16>,
    pub nr_snr: Option<i16>,
}

fn parse_sys_info_block(v: &[u8], has_tac16: bool, out: &mut RegInfo) {
    if v.len() < 26 {
        return;
    }
    out.reg_state = if v[4] != 0 && v[5] != 0 { 5 } else { 1 };
    if v[8] != 0 {
        out.lac_tac = le_u16(&v[9..11]).map(u32::from);
    }
    if v[11] != 0 {
        out.cell_id = le_u32(&v[12..16]).map(u64::from);
    }
    if v[19] != 0 {
        let mcc = &v[20..23];
        let mnc = &v[23..26];
        if mcc.iter().all(|b| b.is_ascii_digit()) {
            out.mcc = String::from_utf8_lossy(mcc).into_owned();
        }
        let mnc_slice = if mnc[2].is_ascii_digit() {
            &mnc[0..3]
        } else {
            &mnc[0..2]
        };
        if mnc_slice.iter().all(|b| b.is_ascii_digit()) {
            out.mnc = String::from_utf8_lossy(mnc_slice).into_owned();
        }
    }
    if has_tac16 && v.len() >= 29 && v[26] != 0 {
        out.lac_tac = le_u16(&v[27..29]).map(u32::from);
    }
}

pub fn get_registration_info(qrtr: &QrtrTransport, slot: usize) -> Result<RegInfo, QmiError> {
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Nas,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_GET_SYSTEM_INFO,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;

    let mut out = RegInfo::default();
    let srv_avail = |t: u8| r.find(t).and_then(|v| v.first().copied()) == Some(2);

    if srv_avail(0x4A) {
        out.rat = Rat::Nr5g;
        out.reg_state = 1;
        if let Some(v) = r.find(0x4B) {
            parse_sys_info_block(v, true, &mut out);
        }
        if let Some(v) = r.find(0x50) {
            if v.len() >= 3 {
                out.lac_tac = Some(((v[0] as u32) << 16) | ((v[1] as u32) << 8) | (v[2] as u32));
            }
        }
        if let Some(v) = r.find(0x5E) {
            out.cell_id = le_u64(v);
        }
        return Ok(out);
    }
    if srv_avail(0x14) {
        out.rat = Rat::Lte;
        out.reg_state = 1;
        out.endc_available = r.find(0x4E).and_then(|v| v.first().copied()).unwrap_or(0) != 0;
        if let Some(v) = r.find(0x19) {
            parse_sys_info_block(v, true, &mut out);
        }
        return Ok(out);
    }
    if srv_avail(0x13) {
        out.rat = Rat::Umts;
        out.reg_state = 1;
        if let Some(v) = r.find(0x18) {
            parse_sys_info_block(v, false, &mut out);
        }
        return Ok(out);
    }
    if srv_avail(0x12) {
        out.rat = Rat::Gsm;
        out.reg_state = 1;
        if let Some(v) = r.find(0x17) {
            parse_sys_info_block(v, false, &mut out);
        }
        return Ok(out);
    }

    // Check Serving System for searching/denied states.
    if let Ok(sresp) = qrtr.send_recv_sub_u8(
        ServiceId::Nas,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_GET_SERVING_SYSTEM,
        &[],
        Duration::from_secs(2),
    ) {
        if let Ok(sr) = TlvReader::from_packet(&sresp) {
            if let Some(v) = sr.find(0x01) {
                out.reg_state = match v.first().copied().unwrap_or(0) {
                    2 => 2,
                    3 => 3,
                    _ => 0,
                };
            }
        }
    }
    Ok(out)
}

pub fn get_operator(qrtr: &QrtrTransport, slot: usize) -> Result<Option<OperatorInfo>, QmiError> {
    // Use subscription-aware QMI_NAS_GET_SYSTEM_INFO (0x004D) for the serving
    // PLMN; legacy QMI_NAS_GET_SERVING_SYSTEM (0x0024) is not DSDS-aware on
    // Qualcomm modems and always reports the primary subscription.
    let reg = get_registration_info(qrtr, slot)?;
    if !matches!(reg.reg_state, 1 | 5) || reg.mcc.is_empty() || reg.mnc.is_empty() {
        return Ok(None);
    }
    let numeric = format!("{}{}", reg.mcc, reg.mnc);
    let reg_mcc = reg.mcc.parse::<u16>().unwrap_or(0);
    let reg_mnc = reg.mnc.parse::<u16>().unwrap_or(0);
    let mut desc = String::new();

    if let Ok(hresp) = qrtr.send_recv_sub_u8(
        ServiceId::Nas,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_GET_HOME_NETWORK,
        &[],
        Duration::from_secs(2),
    ) {
        if let Ok(hr) = TlvReader::from_packet(&hresp) {
            if let Some(hv) = hr.find(0x01) {
                if hv.len() >= 5 {
                    let hmcc = le_u16(&hv[0..2]).unwrap_or(0);
                    let hmnc = le_u16(&hv[2..4]).unwrap_or(0);
                    let hlen = hv[4] as usize;
                    if hmcc == reg_mcc && hmnc == reg_mnc && 5 + hlen <= hv.len() && hlen > 0 {
                        desc = String::from_utf8_lossy(&hv[5..5 + hlen]).into_owned();
                    }
                }
            }
        }
    }

    if desc.is_empty() && slot == 0 {
        if let Ok(resp) = qrtr.send_recv(
            ServiceId::Nas,
            MSG_GET_SERVING_SYSTEM,
            &[],
            Duration::from_secs(2),
        ) {
            if let Ok(r) = TlvReader::from_packet(&resp) {
                if let Some(plmn) = r.find(0x12).filter(|v| v.len() >= 5) {
                    let mcc = le_u16(&plmn[0..2]).unwrap_or(0);
                    let mnc = le_u16(&plmn[2..4]).unwrap_or(0);
                    let dlen = plmn[4] as usize;
                    if mcc == reg_mcc && mnc == reg_mnc && 5 + dlen <= plmn.len() && dlen > 0 {
                        desc = String::from_utf8_lossy(&plmn[5..5 + dlen]).into_owned();
                    }
                }
            }
        }
    }

    Ok(Some(OperatorInfo {
        long_name: desc.clone(),
        short_name: desc,
        numeric,
    }))
}

pub fn parse_signal_tlvs(r: &TlvReader<'_>) -> SignalInfo {
    let mut s = SignalInfo::default();
    if let Some(v) = r.find(0x11) {
        if let Some(&b) = v.first() {
            s.gsm_rssi = Some(b as i8);
        }
    }
    if let Some(v) = r.find(0x13) {
        if let Some(&b) = v.first() {
            s.wcdma_rssi = Some(b as i8);
        }
    }
    if let Some(v) = r.find(0x14) {
        if v.len() >= 6 {
            s.lte_rssi = Some(v[0] as i8);
            s.lte_rsrq = Some(v[1] as i8);
            s.lte_rsrp = Some(i16::from_le_bytes([v[2], v[3]]));
            s.lte_snr = Some(i16::from_le_bytes([v[4], v[5]]));
        }
    }
    if let Some(v) = r.find(0x17) {
        if v.len() >= 4 {
            s.nr_rsrp = Some(i16::from_le_bytes([v[0], v[1]]));
            s.nr_snr = Some(i16::from_le_bytes([v[2], v[3]]));
        }
    }
    if let Some(v) = r.find(0x18) {
        if v.len() >= 2 {
            s.nr_rsrq = Some(i16::from_le_bytes([v[0], v[1]]));
        }
    }
    s
}

pub fn get_signal_info(qrtr: &QrtrTransport, slot: usize) -> Result<SignalInfo, QmiError> {
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Nas,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_GET_SIGNAL_INFO,
        &[],
        Duration::from_secs(1),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    Ok(parse_signal_tlvs(&r))
}

pub fn get_network_selection_mode(qrtr: &QrtrTransport, slot: usize) -> Result<bool, QmiError> {
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Nas,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_GET_SYS_SEL_PREF,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    Ok(r.find(0x16).and_then(|v| v.first().copied()).unwrap_or(0) != 0)
}

pub fn initiate_network_register(
    qrtr: &QrtrTransport,
    slot: usize,
    manual: Option<(&str, u8)>,
) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    match manual {
        None => w.put_u8(0x01, 0x01),
        Some((mccmnc, radio_if)) => {
            if mccmnc.len() != 5 && mccmnc.len() != 6 {
                return Err(QmiError::Malformed("invalid PLMN length"));
            }
            let mcc: u16 = mccmnc[0..3].parse().map_err(|_| QmiError::Malformed("bad MCC"))?;
            let mnc: u16 = mccmnc[3..].parse().map_err(|_| QmiError::Malformed("bad MNC"))?;
            w.put_u8(0x01, 0x02);
            let mut info = [0u8; 5];
            info[0..2].copy_from_slice(&mcc.to_le_bytes());
            info[2..4].copy_from_slice(&mnc.to_le_bytes());
            info[4] = radio_if;
            w.put_tlv(0x10, &info);
            w.put_u8(0x12, if mccmnc.len() == 6 { 1 } else { 0 });
        }
    }
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Nas,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_INITIATE_NETWORK_REGISTER,
        w.as_slice(),
        Duration::from_secs(10),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    match r.check_result() {
        Ok(()) | Err(QmiError::QmiStatus(0x001A)) => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn set_system_selection_preference(
    qrtr: &QrtrTransport,
    slot: usize,
    mode_pref: u16,
) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    w.put_u16(0x11, mode_pref);
    w.put_u8(0x17, 0x01); // permanent
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Nas,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_SET_SYS_SEL_PREF,
        w.as_slice(),
        Duration::from_secs(3),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    match r.check_result() {
        Ok(()) | Err(QmiError::QmiStatus(0x001A)) => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn build_indication_register_tlvs(serving: bool, sys_info: bool, sig_info: bool) -> Vec<u8> {
    let mut w = TlvWriter::new();
    w.put_u8(0x13, u8::from(serving));
    w.put_u8(0x18, u8::from(sys_info));
    w.put_u8(0x19, u8::from(sig_info));
    w.as_slice().to_vec()
}

pub fn build_config_signal_info_v2_tlvs(delta_db: u16) -> Vec<u8> {
    let delta_tenth = delta_db.saturating_mul(10);
    let mut w = TlvWriter::new();
    w.put_u16(0x1D, delta_tenth); // GSM RSSI delta
    w.put_u16(0x1F, delta_tenth); // WCDMA RSSI delta
    w.put_u16(0x29, delta_tenth); // LTE RSRP delta
    w.put_u16(0x36, delta_tenth); // NR5G RSRP delta
    w.as_slice().to_vec()
}
