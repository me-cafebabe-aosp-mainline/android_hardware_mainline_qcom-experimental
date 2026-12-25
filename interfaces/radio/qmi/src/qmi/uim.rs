//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! QMI User Identity Module Service (`QMI_SERVICE_UIM = 11`).

use std::time::Duration;

use crate::qmi::{hex_decode, le_u16, le_u32, QmiError, ServiceId, TlvReader, TlvWriter};
use crate::qrtr::QrtrTransport;

const MSG_READ_TRANSPARENT: u16 = 0x0020;
const MSG_READ_RECORD: u16 = 0x0021;
const MSG_WRITE_TRANSPARENT: u16 = 0x0022;
const MSG_WRITE_RECORD: u16 = 0x0023;
const MSG_GET_FILE_ATTRS: u16 = 0x0024;
const MSG_SET_PIN_PROTECTION: u16 = 0x0025;
const MSG_VERIFY_PIN: u16 = 0x0026;
const MSG_UNBLOCK_PIN: u16 = 0x0027;
const MSG_CHANGE_PIN: u16 = 0x0028;
pub const MSG_EVENT_REG: u16 = 0x002E;
const MSG_GET_CARD_STATUS: u16 = 0x002F;
pub const IND_STATUS_CHANGE: u16 = 0x0032;
const MSG_SEND_APDU: u16 = 0x003B;
const MSG_LOGICAL_CHANNEL: u16 = 0x003F;
const MSG_OPEN_LOGICAL_CHANNEL: u16 = 0x0042;
const MSG_GET_SLOTS_STATUS: u16 = 0x0047;
const MSG_AUTHENTICATE: u16 = 0x0034;

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct UimSlotInfo {
    pub physical_slot: u8,
    pub card_present: bool,
    pub slot_active: bool,
    pub logical_slot: u8,
    pub iccid: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct UimAppInfo {
    pub app_type: u8,
    pub app_state: u8,
    pub perso_state: u8,
    pub aid: Vec<u8>,
    pub pin1_state: u8,
    pub pin1_retries: u8,
    pub puk1_retries: u8,
    pub pin2_state: u8,
    pub pin2_retries: u8,
    pub puk2_retries: u8,
}

#[derive(Clone, Debug, Default)]
pub struct UimCardStatus {
    pub card_state: u8, // 0=absent, 1=present, 2=error
    pub apps: Vec<UimAppInfo>,
    pub gw_primary_app: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct SimIoResult {
    pub sw1: u8,
    pub sw2: u8,
    pub data: Vec<u8>,
}

pub fn decode_bcd_iccid(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for &b in raw {
        let lo = b & 0x0f;
        let hi = (b >> 4) & 0x0f;
        if lo <= 9 {
            out.push((b'0' + lo) as char);
        }
        if hi <= 9 {
            out.push((b'0' + hi) as char);
        }
    }
    out
}

pub fn get_slots_status(qrtr: &QrtrTransport) -> Result<Vec<UimSlotInfo>, QmiError> {
    let resp = qrtr.send_recv(
        ServiceId::Uim,
        MSG_GET_SLOTS_STATUS,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    let Some(v) = r.find(0x10) else {
        return Ok(Vec::new());
    };
    if v.is_empty() {
        return Ok(Vec::new());
    }
    let count = v[0] as usize;
    let mut off = 1usize;
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        // QMI_UIM_GET_SLOTS_STATUS (0x0047) TLV 0x10 per-slot layout:
        //   physical_card_status: u32 (0=unknown, 1=absent, 2=present)
        //   physical_slot_state:  u32 (0=inactive, 1=active)
        //   logical_slot:         u8  (1-based)
        //   iccid_len:            u8
        //   iccid:                [u8; iccid_len]
        if off + 10 > v.len() {
            break;
        }
        let card_state = le_u32(&v[off..off + 4]).unwrap_or(0);
        let slot_state = le_u32(&v[off + 4..off + 8]).unwrap_or(0);
        let logical_slot = v[off + 8];
        let iccid_len = v[off + 9] as usize;
        off += 10;
        if off + iccid_len > v.len() {
            break;
        }
        let iccid = decode_bcd_iccid(&v[off..off + iccid_len]);
        off += iccid_len;
        out.push(UimSlotInfo {
            physical_slot: (idx + 1) as u8,
            card_present: card_state == 2,
            slot_active: slot_state == 1,
            logical_slot: logical_slot.saturating_sub(1),
            iccid,
        });
    }
    Ok(out)
}

pub fn get_card_status(qrtr: &QrtrTransport, slot_idx: usize) -> Result<UimCardStatus, QmiError> {
    let resp = qrtr.send_recv(
        ServiceId::Uim,
        MSG_GET_CARD_STATUS,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    let v = r
        .find(0x10)
        .ok_or(QmiError::Malformed("missing UIM card status TLV 0x10"))?;
    if v.len() < 9 {
        return Err(QmiError::Malformed("short UIM card status"));
    }
    // QMI_UIM_GET_CARD_STATUS TLV 0x10 header:
    //   [0..2] index_gw_pri  (low byte = app_idx, high byte = card_idx)
    //   [2..4] index_1x_pri
    //   [4..6] index_gw_sec  (low byte = app_idx, high byte = card_idx)
    //   [6..8] index_1x_sec
    //   [8]    num_cards
    let gw_pri = le_u16(&v[0..2]).unwrap_or(0xFFFF);
    let gw_pri_app = (gw_pri & 0xFF) as usize;
    let gw_pri_slot = ((gw_pri >> 8) & 0xFF) as usize;
    let gw_sec = le_u16(&v[4..6]).unwrap_or(0xFFFF);
    let gw_sec_app = (gw_sec & 0xFF) as usize;
    let gw_sec_slot = ((gw_sec >> 8) & 0xFF) as usize;
    let num_cards = v[8] as usize;
    let mut off = 9usize;

    for c in 0..num_cards {
        if off + 6 > v.len() {
            break;
        }
        let card_state = v[off];
        let num_apps = v[off + 5] as usize;
        off += 6;
        let mut apps = Vec::with_capacity(num_apps);
        for _ in 0..num_apps {
            if off + 7 > v.len() {
                return Err(QmiError::Malformed("truncated UIM app"));
            }
            let app_type = v[off];
            let app_state = v[off + 1];
            let perso_state = v[off + 2];
            let aid_len = v[off + 6] as usize;
            off += 7;
            if off + aid_len + 7 > v.len() {
                return Err(QmiError::Malformed("truncated UIM app aid/pin"));
            }
            let aid = v[off..off + aid_len].to_vec();
            off += aid_len;
            let pin = &v[off..off + 7];
            off += 7;
            apps.push(UimAppInfo {
                app_type,
                app_state,
                perso_state,
                aid,
                pin1_state: pin[1],
                pin1_retries: pin[2],
                puk1_retries: pin[3],
                pin2_state: pin[4],
                pin2_retries: pin[5],
                puk2_retries: pin[6],
            });
        }
        if c == slot_idx {
            let gw_app = if gw_pri != 0xFFFF && gw_pri_slot == c && gw_pri_app < apps.len() {
                Some(gw_pri_app)
            } else if gw_sec != 0xFFFF && gw_sec_slot == c && gw_sec_app < apps.len() {
                Some(gw_sec_app)
            } else if card_state == 1 {
                apps.iter().position(|a| matches!(a.app_type, 1 | 2))
            } else {
                None
            };
            return Ok(UimCardStatus {
                card_state,
                apps,
                gw_primary_app: gw_app,
            });
        }
    }
    Ok(UimCardStatus::default())
}

fn encode_qmi_file_path(path_hex: &str, file_id: u16) -> Vec<u8> {
    let effective = if path_hex.is_empty() {
        if (file_id & 0xFF00) == 0x2F00 {
            "3F00"
        } else {
            "3F007FFF"
        }
    } else {
        path_hex
    };
    let mut bytes = hex_decode(effective).unwrap_or_default();
    // QMI UIM TLV 0x02 encodes each 16-bit MF/DF element in little-endian.
    for pair in bytes.chunks_exact_mut(2) {
        pair.swap(0, 1);
    }
    bytes
}

fn put_session_and_file(
    w: &mut TlvWriter,
    session_type: u8,
    aid: &[u8],
    file_id: u16,
    path_hex: &str,
) {
    let mut sess = Vec::with_capacity(2 + aid.len());
    sess.push(session_type);
    sess.push(aid.len() as u8);
    sess.extend_from_slice(aid);
    w.put_tlv(0x01, &sess);
    let path = encode_qmi_file_path(path_hex, file_id);
    let mut f = Vec::with_capacity(3 + path.len());
    f.extend_from_slice(&file_id.to_le_bytes());
    f.push(path.len() as u8);
    f.extend_from_slice(&path);
    w.put_tlv(0x02, &f);
}

pub fn sim_io(
    qrtr: &QrtrTransport,
    session_type: u8,
    command: i32,
    file_id: u16,
    path_hex: &str,
    p1: u16,
    p2: u16,
    p3: u16,
    write_hex: &str,
) -> Result<SimIoResult, QmiError> {
    sim_io_with_aid(
        qrtr,
        session_type,
        &[],
        command,
        file_id,
        path_hex,
        p1,
        p2,
        p3,
        write_hex,
    )
}

pub fn sim_io_with_aid(
    qrtr: &QrtrTransport,
    session_type: u8,
    aid: &[u8],
    command: i32,
    file_id: u16,
    path_hex: &str,
    p1: u16,
    p2: u16,
    p3: u16,
    write_hex: &str,
) -> Result<SimIoResult, QmiError> {
    let mut w = TlvWriter::new();
    put_session_and_file(&mut w, session_type, aid, file_id, path_hex);

    let msg_id = match command {
        176 => {
            let offset = (p1 << 8) | p2;
            let mut ri = [0u8; 4];
            ri[0..2].copy_from_slice(&offset.to_le_bytes());
            ri[2..4].copy_from_slice(&p3.to_le_bytes());
            w.put_tlv(0x03, &ri);
            MSG_READ_TRANSPARENT
        }
        178 => {
            let mut ri = [0u8; 4];
            ri[0..2].copy_from_slice(&p1.to_le_bytes());
            ri[2..4].copy_from_slice(&p3.to_le_bytes());
            w.put_tlv(0x03, &ri);
            MSG_READ_RECORD
        }
        214 | 220 => {
            let data = hex_decode(write_hex).ok_or(QmiError::Malformed("bad write hex"))?;
            let idx = if command == 214 { (p1 << 8) | p2 } else { p1 };
            let mut wi = Vec::with_capacity(4 + data.len());
            wi.extend_from_slice(&idx.to_le_bytes());
            wi.extend_from_slice(&(data.len() as u16).to_le_bytes());
            wi.extend_from_slice(&data);
            w.put_tlv(0x03, &wi);
            if command == 214 {
                MSG_WRITE_TRANSPARENT
            } else {
                MSG_WRITE_RECORD
            }
        }
        192 => MSG_GET_FILE_ATTRS,
        _ => return Err(QmiError::Malformed("unsupported SIM_IO command")),
    };

    let resp = qrtr.send_recv(ServiceId::Uim, msg_id, w.as_slice(), Duration::from_secs(2))?;
    let r = TlvReader::from_packet(&resp)?;
    let (sw1, sw2) = r
        .find(0x10)
        .filter(|v| v.len() >= 2)
        .map(|v| (v[0], v[1]))
        .unwrap_or((0x90, 0x00));
    if r.check_result().is_err() && r.find(0x10).is_none() {
        r.check_result()?;
    }

    let data = if let Some(v) = r.find(0x11) {
        if msg_id == MSG_GET_FILE_ATTRS {
            if v.len() >= 26 {
                let raw_len = le_u16(&v[24..26]).unwrap_or(0) as usize;
                v.get(26..26 + raw_len).unwrap_or(&[]).to_vec()
            } else {
                Vec::new()
            }
        } else if v.len() >= 2 {
            let rlen = le_u16(&v[0..2]).unwrap_or(0) as usize;
            v.get(2..2 + rlen).unwrap_or(&[]).to_vec()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    Ok(SimIoResult { sw1, sw2, data })
}

pub fn get_imsi(qrtr: &QrtrTransport, session_type: u8) -> Result<String, QmiError> {
    let res = sim_io(qrtr, session_type, 176, 0x6F07, "3F007FFF", 0, 0, 9, "")?;
    if res.sw1 != 0x90 || res.data.len() < 2 {
        return Err(QmiError::Malformed("failed to read EF_IMSI"));
    }
    let len = (res.data[0] as usize).min(res.data.len() - 1);
    let mut imsi = String::with_capacity(16);
    let d0 = (res.data[1] >> 4) & 0x0f;
    if d0 <= 9 {
        imsi.push((b'0' + d0) as char);
    }
    for &b in &res.data[2..=len] {
        let lo = b & 0x0f;
        let hi = (b >> 4) & 0x0f;
        if lo <= 9 {
            imsi.push((b'0' + lo) as char);
        }
        if hi <= 9 {
            imsi.push((b'0' + hi) as char);
        }
    }
    Ok(imsi)
}

pub fn open_logical_channel(
    qrtr: &QrtrTransport,
    slot: u8,
    aid: &[u8],
    p2: Option<u8>,
) -> Result<(u8, Vec<u8>), QmiError> {
    let mut w = TlvWriter::new();
    w.put_u8(0x01, slot);
    if !aid.is_empty() {
        w.put_tlv(0x10, aid);
    }
    if let Some(p2v) = p2 {
        w.put_u8(0x11, p2v);
    }
    let resp = qrtr.send_recv(
        ServiceId::Uim,
        MSG_OPEN_LOGICAL_CHANNEL,
        w.as_slice(),
        Duration::from_secs(3),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    let ch = r
        .find(0x10)
        .and_then(|v| v.first().copied())
        .ok_or(QmiError::Malformed("missing channel ID TLV 0x10"))?;
    let select_resp = r
        .find(0x12)
        .and_then(|v| {
            let l = *v.first()? as usize;
            v.get(1..1 + l).map(|s| s.to_vec())
        })
        .unwrap_or_else(|| vec![0x90, 0x00]);
    Ok((ch, select_resp))
}

pub fn close_logical_channel(qrtr: &QrtrTransport, slot: u8, ch: u8) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    w.put_u8(0x01, slot);
    w.put_u8(0x11, ch);
    let resp = qrtr.send_recv(
        ServiceId::Uim,
        MSG_LOGICAL_CHANNEL,
        w.as_slice(),
        Duration::from_secs(2),
    )?;
    TlvReader::from_packet(&resp)?.check_result()
}

pub fn send_apdu(qrtr: &QrtrTransport, slot: u8, ch: u8, apdu: &[u8]) -> Result<Vec<u8>, QmiError> {
    let mut w = TlvWriter::new();
    w.put_u8(0x01, slot);
    let mut a = Vec::with_capacity(2 + apdu.len());
    a.extend_from_slice(&(apdu.len() as u16).to_le_bytes());
    a.extend_from_slice(apdu);
    w.put_tlv(0x02, &a);
    w.put_u8(0x10, ch);
    let resp = qrtr.send_recv(
        ServiceId::Uim,
        MSG_SEND_APDU,
        w.as_slice(),
        Duration::from_secs(5),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    let v = r
        .find(0x10)
        .ok_or(QmiError::Malformed("missing APDU response TLV 0x10"))?;
    if v.len() < 2 {
        return Err(QmiError::Malformed("short APDU response"));
    }
    let len = le_u16(&v[0..2]).unwrap_or(0) as usize;
    Ok(v.get(2..2 + len).unwrap_or(&[]).to_vec())
}

pub fn authenticate(
    qrtr: &QrtrTransport,
    session_type: u8,
    aid: &[u8],
    context: u8,
    data: &[u8],
) -> Result<SimIoResult, QmiError> {
    let mut w = TlvWriter::new();
    let mut sess = Vec::with_capacity(2 + aid.len());
    sess.push(session_type);
    sess.push(aid.len() as u8);
    sess.extend_from_slice(aid);
    w.put_tlv(0x01, &sess);

    let mut auth = Vec::with_capacity(3 + data.len());
    auth.push(context);
    auth.extend_from_slice(&(data.len() as u16).to_le_bytes());
    auth.extend_from_slice(data);
    w.put_tlv(0x02, &auth);

    let resp = qrtr.send_recv(
        ServiceId::Uim,
        MSG_AUTHENTICATE,
        w.as_slice(),
        Duration::from_secs(5),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    let (sw1, sw2) = r
        .find(0x10)
        .filter(|v| v.len() >= 2)
        .map(|v| (v[0], v[1]))
        .unwrap_or((0x90, 0x00));
    if r.check_result().is_err() && r.find(0x10).is_none() {
        r.check_result()?;
    }
    let payload = r
        .find(0x11)
        .and_then(|v| {
            let l = le_u16(v)? as usize;
            v.get(2..2 + l).map(|s| s.to_vec())
        })
        .unwrap_or_default();
    Ok(SimIoResult {
        sw1,
        sw2,
        data: payload,
    })
}

pub fn pin_operation(
    qrtr: &QrtrTransport,
    session_type: u8,
    op: u16,
    pin_id: u8,
    enable: Option<bool>,
    s1: &str,
    s2: Option<&str>,
) -> Result<(), (QmiError, i32)> {
    let mut w = TlvWriter::new();
    w.put_tlv(0x01, &[session_type, 0x00]);
    let mut info = Vec::new();
    info.push(pin_id);
    if let Some(en) = enable {
        info.push(u8::from(en));
    }
    info.push(s1.len() as u8);
    info.extend_from_slice(s1.as_bytes());
    if let Some(second) = s2 {
        info.push(second.len() as u8);
        info.extend_from_slice(second.as_bytes());
    }
    w.put_tlv(0x02, &info);

    let resp = qrtr
        .send_recv(ServiceId::Uim, op, w.as_slice(), Duration::from_secs(3))
        .map_err(|e| (e, -1))?;
    let r = TlvReader::from_packet(&resp).map_err(|e| (e, -1))?;
    let retries = r
        .find(0x10)
        .filter(|v| v.len() >= 2)
        .map(|v| if op == MSG_UNBLOCK_PIN { v[1] } else { v[0] } as i32)
        .unwrap_or(-1);
    r.check_result().map_err(|e| (e, retries))
}

pub const PIN_OP_SET_PROTECTION: u16 = MSG_SET_PIN_PROTECTION;
pub const PIN_OP_VERIFY: u16 = MSG_VERIFY_PIN;
pub const PIN_OP_UNBLOCK: u16 = MSG_UNBLOCK_PIN;
pub const PIN_OP_CHANGE: u16 = MSG_CHANGE_PIN;

/// Build TLV payload for `QMI_UIM_EVENT_REG` (0x002E) subscribing to card status
/// (bit 0) and slot status (bit 12) indications.
pub fn build_event_reg_tlvs() -> Vec<u8> {
    let mut w = TlvWriter::new();
    // Event mask (TLV 0x01, u32): bit 0 = card status, bit 12 = slot status.
    w.put_u32(0x01, 0x0000_1001);
    w.as_slice().to_vec()
}
