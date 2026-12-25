//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! QMI WDA (`26`) + WDS (`1`) in-process QMAPv5 data plane.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::Duration;

use log::info;

use crate::netlink::ParentInterface;
use crate::qmi::{le_u32, QmiError, ServiceId, TlvReader, TlvWriter};
use crate::qrtr::{open_qrtr_socket, QrtrTransport};

const WDA_SET_DATA_FORMAT: u16 = 0x0020;
const WDS_START_NETWORK: u16 = 0x0020;
const WDS_STOP_NETWORK: u16 = 0x0021;
const WDS_GET_CURRENT_SETTINGS: u16 = 0x002D;
const WDS_SET_CLIENT_IP_FAMILY_PREF: u16 = 0x004D;
const WDS_BIND_MUX_DATA_PORT: u16 = 0x00A2;

#[derive(Clone, Debug, Default)]
pub struct PdnSettings {
    pub ipv4_addr: Option<Ipv4Addr>,
    pub ipv4_prefix: u8,
    pub ipv4_gw: Option<Ipv4Addr>,
    pub ipv4_dns: Vec<Ipv4Addr>,
    pub ipv6_addr: Option<Ipv6Addr>,
    pub ipv6_prefix: u8,
    pub ipv6_gw: Option<Ipv6Addr>,
    pub ipv6_dns: Vec<Ipv6Addr>,
    pub pcscf: Vec<String>,
    pub mtu: u32,
}

#[allow(dead_code)]
pub struct WdsSession {
    pub fd: OwnedFd,
    pub packet_handle: u32,
    pub mux_id: u8,
    pub ifname: String,
    pub apn: String,
    pub settings: PdnSettings,
}

pub fn configure_wda_qmapv5(qrtr: &QrtrTransport, parent: &ParentInterface) -> Result<(), QmiError> {
    let mut w = TlvWriter::new();
    w.put_u32(0x11, 2); // Link layer protocol = RAW_IP (2)
    w.put_u32(0x12, 9); // UL aggregation = QMAPv5 (9)
    w.put_u32(0x13, 9); // DL aggregation = QMAPv5 (9)
    w.put_u32(0x15, 32); // DL max datagrams
    w.put_u32(0x16, 16384); // DL max size
    let mut ep = [0u8; 8];
    ep[0..4].copy_from_slice(&parent.ep_type.to_le_bytes());
    ep[4..8].copy_from_slice(&parent.ep_iface.to_le_bytes());
    w.put_tlv(0x17, &ep);
    w.put_u32(0x1B, 16); // UL max datagrams
    w.put_u32(0x1C, 8192); // UL max size

    let resp = qrtr.send_recv(
        ServiceId::Wda,
        WDA_SET_DATA_FORMAT,
        w.as_slice(),
        Duration::from_secs(3),
    )?;
    TlvReader::from_packet(&resp)?.check_result()?;
    info!(
        "QMI WDA: configured RAW_IP + QMAPv5 on {} (ep_type={} iface={})",
        parent.name, parent.ep_type, parent.ep_iface
    );
    Ok(())
}

pub fn start_pdn(
    qrtr: &QrtrTransport,
    parent: &ParentInterface,
    mux_id: u8,
    ifname: String,
    apn: &str,
    ip_family: u8, // 4 = IPv4, 6 = IPv6
) -> Result<WdsSession, QmiError> {
    let fd = open_qrtr_socket()?;

    // 1. Bind Mux Data Port on this persistent WDS client socket.
    let mut bind = TlvWriter::new();
    let mut ep = [0u8; 8];
    ep[0..4].copy_from_slice(&parent.ep_type.to_le_bytes());
    ep[4..8].copy_from_slice(&parent.ep_iface.to_le_bytes());
    bind.put_tlv(0x10, &ep);
    bind.put_u8(0x11, mux_id);
    bind.put_u32(0x13, 1); // QMI_WDS_CLIENT_TYPE_TETHERED = 1
    let r = qrtr.send_recv_on_fd(
        fd.as_raw_fd(),
        ServiceId::Wds,
        WDS_BIND_MUX_DATA_PORT,
        bind.as_slice(),
        Duration::from_secs(3),
    )?;
    TlvReader::from_packet(&r)?.check_result()?;

    // 1b. Set client IP family preference so GET_CURRENT_SETTINGS matches the PDN family.
    let mut ipf = TlvWriter::new();
    ipf.put_u8(0x01, ip_family);
    let _ = qrtr.send_recv_on_fd(
        fd.as_raw_fd(),
        ServiceId::Wds,
        WDS_SET_CLIENT_IP_FAMILY_PREF,
        ipf.as_slice(),
        Duration::from_secs(2),
    );

    // 2. Start Network Interface.
    let mut start = TlvWriter::new();
    if !apn.is_empty() {
        start.put_tlv(0x14, apn.as_bytes());
    }
    start.put_u8(0x19, ip_family);
    let r2 = qrtr.send_recv_on_fd(
        fd.as_raw_fd(),
        ServiceId::Wds,
        WDS_START_NETWORK,
        start.as_slice(),
        Duration::from_secs(15),
    )?;
    let reader = TlvReader::from_packet(&r2)?;
    reader.check_result()?;
    let packet_handle = reader
        .find(0x01)
        .and_then(le_u32)
        .ok_or(QmiError::Malformed("missing WDS packet handle TLV 0x01"))?;

    // 3. Get Current Settings (IP, Gateway, DNS, MTU, P-CSCF TLV 0x2E).
    let mut mask = TlvWriter::new();
    // Request IPv4/IPv6 addr, gateway, DNS, MTU, P-CSCF (0x23318 | 0x00038818 -> 0x0007FFFF)
    mask.put_u32(0x10, 0x0007_FFFF);
    let r3 = qrtr.send_recv_on_fd(
        fd.as_raw_fd(),
        ServiceId::Wds,
        WDS_GET_CURRENT_SETTINGS,
        mask.as_slice(),
        Duration::from_secs(3),
    )?;
    let sr = TlvReader::from_packet(&r3)?;
    sr.check_result()?;
    let settings = parse_current_settings(&sr);

    info!(
        "QMI WDS: started PDN apn='{}' mux={} if={} handle=0x{:x} v4={:?} v6={:?} pcscf={:?}",
        apn, mux_id, ifname, packet_handle, settings.ipv4_addr, settings.ipv6_addr, settings.pcscf
    );

    Ok(WdsSession {
        fd,
        packet_handle,
        mux_id,
        ifname,
        apn: apn.to_string(),
        settings,
    })
}

pub fn stop_pdn(qrtr: &QrtrTransport, session: &WdsSession) {
    let mut w = TlvWriter::new();
    w.put_u32(0x01, session.packet_handle);
    let _ = qrtr.send_recv_on_fd(
        session.fd.as_raw_fd(),
        ServiceId::Wds,
        WDS_STOP_NETWORK,
        w.as_slice(),
        Duration::from_secs(3),
    );
}

fn parse_ipv4_le(v: &[u8]) -> Option<Ipv4Addr> {
    let ip = le_u32(v)?;
    Some(Ipv4Addr::from(ip))
}

fn parse_ipv6(v: &[u8]) -> Option<Ipv6Addr> {
    let arr: [u8; 16] = v.get(0..16)?.try_into().ok()?;
    Some(Ipv6Addr::from(arr))
}

fn parse_current_settings(r: &TlvReader<'_>) -> PdnSettings {
    let mut s = PdnSettings {
        mtu: 1400,
        ..Default::default()
    };
    if let Some(v) = r.find(0x1E) {
        s.ipv4_addr = parse_ipv4_le(v);
        s.ipv4_prefix = 32;
    }
    if let Some(v) = r.find(0x20) {
        s.ipv4_gw = parse_ipv4_le(v);
    }
    if let Some(v) = r.find(0x21) {
        if let Some(mask) = le_u32(v) {
            s.ipv4_prefix = mask.count_ones() as u8;
        }
    }
    if let Some(v) = r.find(0x15) {
        if let Some(ip) = parse_ipv4_le(v) {
            s.ipv4_dns.push(ip);
        }
    }
    if let Some(v) = r.find(0x16) {
        if let Some(ip) = parse_ipv4_le(v) {
            s.ipv4_dns.push(ip);
        }
    }
    if let Some(v) = r.find(0x25) {
        if v.len() >= 17 {
            s.ipv6_addr = parse_ipv6(&v[0..16]);
            s.ipv6_prefix = v[16];
        }
    }
    if let Some(v) = r.find(0x26) {
        if v.len() >= 16 {
            s.ipv6_gw = parse_ipv6(&v[0..16]);
        }
    }
    if let Some(v) = r.find(0x27) {
        if let Some(ip) = parse_ipv6(v) {
            s.ipv6_dns.push(ip);
        }
    }
    if let Some(v) = r.find(0x28) {
        if let Some(ip) = parse_ipv6(v) {
            s.ipv6_dns.push(ip);
        }
    }
    if let Some(v) = r.find(0x29) {
        if let Some(mtu) = le_u32(v) {
            if mtu > 0 {
                s.mtu = mtu;
            }
        }
    }
    // TLV 0x2E: IPv6 P-CSCF address list (count u8 + N * 16 bytes)
    if let Some(v) = r.find(0x2E) {
        if let Some(&cnt) = v.first() {
            for i in 0..cnt as usize {
                if let Some(ip) = v.get(1 + i * 16..1 + (i + 1) * 16).and_then(parse_ipv6) {
                    s.pcscf.push(ip.to_string());
                }
            }
        }
    }
    // TLV 0x2C: IPv4 P-CSCF address list (count u8 + N * 4 bytes)
    if let Some(v) = r.find(0x2C) {
        if let Some(&cnt) = v.first() {
            for i in 0..cnt as usize {
                if let Some(ip) = v.get(1 + i * 4..1 + (i + 1) * 4).and_then(parse_ipv4_le) {
                    s.pcscf.push(ip.to_string());
                }
            }
        }
    }
    s
}
