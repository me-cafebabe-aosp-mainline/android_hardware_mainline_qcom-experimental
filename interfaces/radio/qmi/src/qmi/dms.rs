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
    // Prefer SW version (0x0051 TLV 0x10) for MPSS string; fallback to revision (0x0023 TLV 0x01).
    if let Ok(resp) = qrtr.send_recv(
        ServiceId::Dms,
        MSG_GET_SW_VERSION,
        &[],
        Duration::from_secs(2),
    ) {
        if let Ok(r) = TlvReader::from_packet(&resp) {
            if r.check_result().is_ok() {
                // TLV 0x10 contains length-prefixed/NUL-separated image versions; extract MPSS.* substring.
                if let Some(v) = r.find(0x10) {
                    let raw = String::from_utf8_lossy(v);
                    if let Some(pos) = raw.find("MPSS.") {
                        let mpss: String = raw[pos..]
                            .chars()
                            .take_while(|c| c.is_ascii_graphic())
                            .collect();
                        if !mpss.is_empty() {
                            return Ok(mpss);
                        }
                    }
                }
            }
        }
    }
    let resp = qrtr.send_recv(
        ServiceId::Dms,
        MSG_GET_REVISION,
        &[],
        Duration::from_secs(2),
    )?;
    let r = TlvReader::from_packet(&resp)?;
    r.check_result()?;
    let v = r
        .find(0x01)
        .ok_or(QmiError::Malformed("missing DMS revision TLV 0x01"))?;
    Ok(String::from_utf8_lossy(v)
        .trim_matches(['\0', ' ', '\r', '\n'])
        .to_string())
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
