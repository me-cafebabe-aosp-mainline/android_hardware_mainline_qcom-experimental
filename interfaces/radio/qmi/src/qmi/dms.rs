//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! QMI Device Management Service (`QMI_SERVICE_DMS = 2`).

use std::time::Duration;

use crate::qmi::{QmiError, ServiceId, TlvReader, TlvWriter};
use crate::qrtr::QrtrTransport;

pub const OPERATING_MODE_ONLINE: u8 = 0x00;
pub const OPERATING_MODE_LOW_POWER: u8 = 0x01;

const MSG_GET_REVISION: u16 = 0x0023;
const MSG_GET_IDS: u16 = 0x0025;
const MSG_GET_OPERATING_MODE: u16 = 0x002D;
const MSG_SET_OPERATING_MODE: u16 = 0x002E;
const MSG_GET_SW_VERSION: u16 = 0x0051;

#[derive(Clone, Debug, Default)]
pub struct DeviceIds {
    pub imei: String,
    pub imeisv: String,
    pub meid: String,
    pub esn: String,
}

pub fn get_operating_mode(qrtr: &QrtrTransport) -> Result<u8, QmiError> {
    let resp = qrtr.send_recv(
        ServiceId::Dms,
        MSG_GET_OPERATING_MODE,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    r.find(0x01)
        .and_then(|v| v.first().copied())
        .ok_or(QmiError::Malformed("missing DMS operating mode TLV 0x01"))
}

pub fn set_operating_mode(qrtr: &QrtrTransport, mode: u8) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    w.put_u8(0x01, mode);
    let resp = qrtr.send_recv(
        ServiceId::Dms,
        MSG_SET_OPERATING_MODE,
        w.as_slice(),
        Duration::from_secs(5),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    match r.check_result() {
        Ok(()) | Err(QmiError::QmiStatus(0x001A)) => Ok(()), // NO_EFFECT is success
        Err(e) => Err(e),
    }
}

pub fn get_baseband_version(qrtr: &QrtrTransport) -> Result<String, QmiError> {
    // Prefer DMS_GET_REVISION (0x0023 TLV 0x01) — matches stock Qualcomm RIL
    // (e.g. "Q_V1_P14") and fits within Android's 91-byte dual-SIM property limit.
    if let Ok(resp) = qrtr.send_recv(
        ServiceId::Dms,
        MSG_GET_REVISION,
        &[],
        Duration::from_secs(2),
    ) {
        if let Ok(r) = TlvReader::from_packet(&resp) {
            if r.check_result().is_ok() {
                if let Some(v) = r.find(0x01) {
                    let rev = String::from_utf8_lossy(v)
                        .trim_matches(['\0', ' ', '\r', '\n'])
                        .to_string();
                    if !rev.is_empty() {
                        return Ok(rev);
                    }
                }
            }
        }
    }
    // Fallback to DMS_GET_SW_VERSION (0x0051): clean MPSS ID (TLV 0x11) or short version (TLV 0x01).
    let resp = qrtr.send_recv(
        ServiceId::Dms,
        MSG_GET_SW_VERSION,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    for tlv in [0x11u8, 0x01u8] {
        if let Some(v) = r.find(tlv) {
            let s = String::from_utf8_lossy(v)
                .trim_matches(['\0', ' ', '\r', '\n'])
                .to_string();
            if !s.is_empty() {
                return Ok(s);
            }
        }
    }
    Err(QmiError::Malformed("missing DMS baseband version TLV"))
}

pub fn get_device_ids(qrtr: &QrtrTransport) -> Result<DeviceIds, QmiError> {
    let resp = qrtr.send_recv(ServiceId::Dms, MSG_GET_IDS, &[], Duration::from_secs(2))?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;

    let clean = |tlv: u8| -> String {
        r.find(tlv)
            .map(|v| {
                String::from_utf8_lossy(v)
                    .trim_matches(['\0', ' ', '\r', '\n'])
                    .to_string()
            })
            .unwrap_or_default()
    };

    Ok(DeviceIds {
        esn: clean(0x10),
        imei: clean(0x11),
        meid: clean(0x12),
        imeisv: clean(0x13),
    })
}
