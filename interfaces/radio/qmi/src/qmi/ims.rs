//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! QMI IMS Service (`QMI_SERVICE_IMS = 18`): disable modem-side internal IMS so
//! AP-side VoLTE/VoNR/VoWiFi owns the `ims` PDN cleanly.

use std::os::fd::AsRawFd;
use std::time::Duration;

use log::info;

use crate::qmi::{ServiceId, TlvReader, TlvWriter};
use crate::qrtr::{open_qrtr_socket, QrtrTransport};

const MSG_SET_IMS_SERVICES_ENABLED: u16 = 0x008F;
const MSG_IMS_BIND: u16 = 0x0098;

pub fn disable_modem_ims(qrtr: &QrtrTransport) {
    if qrtr.lookup(ServiceId::Ims).is_none() {
        return;
    }
    let mut disable = TlvWriter::new();
    for tlv in [0x10u8, 0x11, 0x14, 0x18, 0x19, 0x1A, 0x1C, 0x1E, 0x21] {
        disable.put_u8(tlv, 0x00);
    }
    for sub in 0u32..2 {
        let Ok(fd) = open_qrtr_socket() else {
            return;
        };
        let mut bind = TlvWriter::new();
        bind.put_u32(0x01, sub);
        let Ok(resp) = qrtr.send_recv_on_fd(
            fd.as_raw_fd(),
            ServiceId::Ims,
            MSG_IMS_BIND,
            bind.as_slice(),
            Duration::from_secs(1),
        ) else {
            continue;
        };
        if TlvReader::from_packet(&resp)
            .and_then(|r| r.check_result())
            .is_err()
        {
            continue;
        }
        if let Ok(r2) = qrtr.send_recv_on_fd(
            fd.as_raw_fd(),
            ServiceId::Ims,
            MSG_SET_IMS_SERVICES_ENABLED,
            disable.as_slice(),
            Duration::from_secs(1),
        ) {
            if TlvReader::from_packet(&r2)
                .and_then(|r| r.check_result())
                .is_ok()
            {
                info!("QMI IMS: disabled modem-side IMS services (sub={sub})");
            }
        }
    }
}
