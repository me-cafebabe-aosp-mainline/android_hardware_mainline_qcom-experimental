//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! QMI Wireless Messaging Service (`QMI_SERVICE_WMS = 5`).

use std::time::Duration;

use crate::qmi::{hex_decode, le_u16, le_u32, QmiError, ServiceId, TlvReader, TlvWriter};
use crate::qrtr::QrtrTransport;

pub const MSG_SET_EVENT_REPORT: u16 = 0x0001;
pub const IND_EVENT_REPORT: u16 = 0x0001;
const MSG_RAW_SEND: u16 = 0x0020;
const MSG_SET_ROUTES: u16 = 0x0032;
const MSG_GET_SMSC_ADDRESS: u16 = 0x0034;
const MSG_SEND_ACK: u16 = 0x0037;
pub const MSG_BIND_SUBSCRIPTION: u16 = 0x004C;

pub struct MtSms {
    pub txn_id: u32,
    pub need_ack: bool,
    pub pdu: Vec<u8>,
}

pub fn build_set_event_report_tlvs() -> Vec<u8> {
    let mut w = TlvWriter::new();
    w.put_u8(0x10, 0x01); // New MT Message Indicator = true
    w.as_slice().to_vec()
}

pub fn get_smsc_address(qrtr: &QrtrTransport, slot: usize) -> Result<String, QmiError> {
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Wms,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_GET_SMSC_ADDRESS,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    // TLV 0x01: 3-byte ASCII type ("145" = international) + u8 len + ASCII digits
    let v = r
        .find(0x01)
        .filter(|v| v.len() >= 4)
        .ok_or(QmiError::Malformed("missing WMS SMSC address TLV 0x01"))?;
    let addr_type = std::str::from_utf8(&v[0..3]).unwrap_or("");
    let len = (v[3] as usize).min(v.len() - 4);
    let digits = String::from_utf8_lossy(&v[4..4 + len])
        .trim_matches('\0')
        .to_string();
    if addr_type == "145" && !digits.starts_with('+') {
        Ok(format!("\"+{digits}\",145"))
    } else {
        Ok(format!("\"{digits}\",{}", if addr_type.is_empty() { "129" } else { addr_type }))
    }
}

pub fn set_routes(qrtr: &QrtrTransport, slot: usize) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    let mut routes = Vec::with_capacity(2 + 5 * 4);
    routes.extend_from_slice(&5u16.to_le_bytes());
    for class in [0u8, 1, 2, 3, 5] {
        routes.extend_from_slice(&[0x00, class, 0xFF, 0x03]); // PP, storage none, transfer-and-ack
    }
    w.put_tlv(0x01, &routes);
    w.put_u8(0x10, 0x01); // Transfer Status Report = true
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Wms,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_SET_ROUTES,
        w.as_slice(),
        Duration::from_secs(2),
    )?;
    TlvReader::from_packet(&resp)?.check_result()
}

pub fn raw_send(
    qrtr: &QrtrTransport,
    slot: usize,
    smsc_hex: &str,
    pdu_hex: &str,
) -> Result<i32, QmiError> {
    let sc = if smsc_hex.is_empty() { "00" } else { smsc_hex };
    let mut raw = hex_decode(sc).ok_or(QmiError::Malformed("bad SMSC hex"))?;
    raw.extend_from_slice(&hex_decode(pdu_hex).ok_or(QmiError::Malformed("bad PDU hex"))?);

    let mut w = TlvWriter::new();
    let mut body = Vec::with_capacity(3 + raw.len());
    body.push(0x06); // GW_PP (3GPP)
    body.extend_from_slice(&(raw.len() as u16).to_le_bytes());
    body.extend_from_slice(&raw);
    w.put_tlv(0x01, &body);

    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Wms,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_RAW_SEND,
        w.as_slice(),
        Duration::from_secs(15),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    let msg_ref = r
        .find(0x01)
        .and_then(le_u16)
        .map(i32::from)
        .unwrap_or(1);
    Ok(msg_ref)
}

pub fn send_ack(
    qrtr: &QrtrTransport,
    slot: usize,
    txn_id: u32,
    success: bool,
) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    let mut info = [0u8; 6];
    info[0..4].copy_from_slice(&txn_id.to_le_bytes());
    info[4] = 0x01; // 3GPP WCDMA/GSM protocol
    info[5] = u8::from(success);
    w.put_tlv(0x01, &info);

    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Wms,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_SEND_ACK,
        w.as_slice(),
        Duration::from_secs(3),
    )?;
    TlvReader::from_packet(&resp)?.check_result()
}

pub fn parse_mt_sms_ind(r: &TlvReader<'_>) -> Option<MtSms> {
    let v = r.find(0x11)?;
    if v.len() < 8 {
        return None;
    }
    let ack_ind = v[0];
    let txn_id = le_u32(&v[1..5])?;
    let format = v[5];
    let raw_len = le_u16(&v[6..8])? as usize;
    if format != 0x06 || v.len() < 8 + raw_len || raw_len == 0 {
        return None;
    }
    Some(MtSms {
        txn_id,
        need_ack: ack_ind == 0,
        pdu: v[8..8 + raw_len].to_vec(),
    })
}
