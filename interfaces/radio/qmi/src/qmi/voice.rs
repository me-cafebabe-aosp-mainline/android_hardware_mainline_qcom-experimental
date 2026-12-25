//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! QMI Voice Service (`QMI_SERVICE_VOICE = 9`).

use std::time::Duration;

use crate::qmi::{QmiError, ServiceId, TlvReader, TlvWriter};
use crate::qrtr::QrtrTransport;

pub const MSG_INDICATION_REGISTER: u16 = 0x0003;
const MSG_DIAL_CALL: u16 = 0x0020;
const MSG_END_CALL: u16 = 0x0021;
const MSG_ANSWER_CALL: u16 = 0x0022;
const MSG_BURST_DTMF: u16 = 0x0028;
pub const IND_ALL_CALL_STATUS: u16 = 0x002E;
const MSG_GET_ALL_CALL_INFO: u16 = 0x002F;
const MSG_MANAGE_CALLS: u16 = 0x0031;
pub const MSG_BIND_SUBSCRIPTION: u16 = 0x0044;

#[derive(Clone, Debug)]
pub struct VoiceCall {
    pub id: u8,
    pub state: u8,
    pub is_mt: bool,
    pub is_mpty: bool,
    pub als: u8,
    pub number: String,
    pub presentation: u8,
}

pub fn build_indication_register_tlvs() -> Vec<u8> {
    let mut w = TlvWriter::new();
    w.put_u8(0x13, 0x01); // Call Notification Events
    w.as_slice().to_vec()
}

pub fn get_all_call_info(qrtr: &QrtrTransport, slot: usize) -> Result<Vec<VoiceCall>, QmiError> {
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Voice,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_GET_ALL_CALL_INFO,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;

    let mut calls = Vec::new();
    if let Some(v) = r.find(0x10) {
        if let Some(&ncalls) = v.first() {
            let mut off = 1usize;
            for _ in 0..ncalls {
                if off + 7 > v.len() {
                    break;
                }
                let id = v[off];
                let state = v[off + 1];
                let ctype = v[off + 2];
                let dir = v[off + 3];
                let mpty = v[off + 5];
                let als = v[off + 6];
                off += 7;
                if matches!(state, 8 | 9) || !matches!(ctype, 0 | 9) {
                    continue;
                }
                calls.push(VoiceCall {
                    id,
                    state,
                    is_mt: dir == 2,
                    is_mpty: mpty != 0,
                    als,
                    number: String::new(),
                    presentation: 0,
                });
            }
        }
    }

    if let Some(v) = r.find(0x11) {
        if let Some(&nnums) = v.first() {
            let mut off = 1usize;
            for _ in 0..nnums {
                if off + 3 > v.len() {
                    break;
                }
                let cid = v[off];
                let pres = v[off + 1];
                let nlen = v[off + 2] as usize;
                off += 3;
                if off + nlen > v.len() {
                    break;
                }
                let num = String::from_utf8_lossy(&v[off..off + nlen]).into_owned();
                off += nlen;
                if let Some(c) = calls.iter_mut().find(|c| c.id == cid) {
                    c.number = num;
                    c.presentation = pres;
                }
            }
        }
    }

    Ok(calls)
}

pub fn dial_call(qrtr: &QrtrTransport, slot: usize, number: &str) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    w.put_tlv(0x01, number.as_bytes());
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Voice,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_DIAL_CALL,
        w.as_slice(),
        Duration::from_secs(5),
    )?;
    TlvReader::from_packet(&resp)?.check_result()
}

pub fn end_call(qrtr: &QrtrTransport, slot: usize, call_id: u8) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    w.put_u8(0x01, call_id);
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Voice,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_END_CALL,
        w.as_slice(),
        Duration::from_secs(3),
    )?;
    TlvReader::from_packet(&resp)?.check_result()
}

pub fn answer_call(qrtr: &QrtrTransport, slot: usize, call_id: u8) -> Result<(), QmiError> {
    let target = if call_id != 0 {
        call_id
    } else {
        get_all_call_info(qrtr, slot)
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|c| matches!(c.state, 2 | 7 | 10))
                    .map(|c| c.id)
            })
            .unwrap_or(1)
    };
    let mut w = TlvWriter::new();
    w.put_u8(0x01, target);
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Voice,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_ANSWER_CALL,
        w.as_slice(),
        Duration::from_secs(3),
    )?;
    TlvReader::from_packet(&resp)?.check_result()
}

pub fn manage_calls(
    qrtr: &QrtrTransport,
    slot: usize,
    sups_type: u8,
    call_id: u8,
) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    w.put_u8(0x01, sups_type);
    if call_id > 0 {
        w.put_u8(0x10, call_id);
    }
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Voice,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_MANAGE_CALLS,
        w.as_slice(),
        Duration::from_secs(3),
    )?;
    TlvReader::from_packet(&resp)?.check_result()
}

pub fn burst_dtmf(qrtr: &QrtrTransport, slot: usize, digit: u8) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    w.put_tlv(0x01, &[0xFF, 0x01, digit]);
    let resp = qrtr.send_recv_sub_u8(
        ServiceId::Voice,
        MSG_BIND_SUBSCRIPTION,
        slot,
        MSG_BURST_DTMF,
        w.as_slice(),
        Duration::from_secs(2),
    )?;
    TlvReader::from_packet(&resp)?.check_result()
}
