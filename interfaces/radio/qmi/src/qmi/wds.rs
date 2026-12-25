//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! QMI WDA (`26`) + WDS (`1`) in-process QMAPv5 data plane.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::Duration;

use log::{info, warn};

use crate::netlink::ParentInterface;
use crate::qmi::{le_u16, le_u32, QmiError, ServiceId, TlvReader, TlvWriter};
use crate::qrtr::{open_qrtr_socket, QrtrTransport};

const WDA_SET_DATA_FORMAT: u16 = 0x0020;
const WDA_GET_DATA_FORMAT: u16 = 0x0021;
const WDS_START_NETWORK: u16 = 0x0020;
const WDS_STOP_NETWORK: u16 = 0x0021;
pub const IND_PKT_SRVC_STATUS: u16 = 0x0022;
const WDS_GO_DORMANT: u16 = 0x0025;
const WDS_GET_PROFILE_LIST: u16 = 0x002A;
const WDS_GET_PROFILE_SETTINGS: u16 = 0x002B;
const WDS_GET_CURRENT_SETTINGS: u16 = 0x002D;
const WDS_SET_CLIENT_IP_FAMILY_PREF: u16 = 0x004D;
const WDS_BIND_MUX_DATA_PORT: u16 = 0x00A2;
const WDS_BIND_SUBSCRIPTION: u16 = 0x00AF;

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
    pub fd: Option<OwnedFd>,
    pub aux_fd: Option<OwnedFd>,
    pub stop_efd: Option<OwnedFd>,
    pub packet_handle: u32,
    pub aux_packet_handle: Option<u32>,
    pub mux_id: u8,
    pub ifname: String,
    pub apn: String,
    pub settings: PdnSettings,
}

pub fn configure_wda_qmapv5(qrtr: &QrtrTransport, parent: &ParentInterface) -> Result<(), QmiError> {
    let mut ep = [0u8; 8];
    ep[0..4].copy_from_slice(&parent.ep_type.to_le_bytes());
    ep[4..8].copy_from_slice(&parent.ep_iface.to_le_bytes());

    // Check current WDA format first to avoid disrupting an already-configured link.
    let mut g = TlvWriter::new();
    g.put_tlv(0x10, &ep);
    if let Ok(gresp) = qrtr.send_recv(
        ServiceId::Wda,
        WDA_GET_DATA_FORMAT,
        g.as_slice(),
        Duration::from_secs(2),
    ) {
        if let Ok(gr) = TlvReader::from_packet(&gresp) {
            if gr.check_result().is_ok() {
                let llp = gr.find(0x11).and_then(le_u32).unwrap_or(0);
                let ul = gr.find(0x12).and_then(le_u32).unwrap_or(0);
                let dl = gr.find(0x13).and_then(le_u32).unwrap_or(0);
                if llp == 2 && ul == 9 && dl == 9 {
                    info!("QMI WDA: already configured for RAW_IP + QMAPv5 on {}", parent.name);
                    return Ok(());
                }
            }
        }
    }

    let mut w = TlvWriter::new();
    w.put_u32(0x11, 2); // Link layer protocol = RAW_IP (2)
    w.put_u32(0x12, 9); // UL aggregation = QMAPv5 (9)
    w.put_u32(0x13, 9); // DL aggregation = QMAPv5 (9)
    w.put_u32(0x15, 32); // DL max datagrams
    w.put_u32(0x16, 31744); // DL max size (32 KiB slab)
    w.put_tlv(0x17, &ep);
    w.put_u32(0x1B, 32); // UL max datagrams
    w.put_u32(0x1C, 16384); // UL max size

    let resp = qrtr.send_recv(
        ServiceId::Wda,
        WDA_SET_DATA_FORMAT,
        w.as_slice(),
        Duration::from_secs(3),
    )?;
    if let Err(e) = TlvReader::from_packet(&resp)?.check_result() {
        warn!("QMI WDA: set_data_format failed on {}: {:?}", parent.name, e);
        return Err(e);
    }
    info!(
        "QMI WDA: configured RAW_IP + QMAPv5 on {} (ep_type={} iface={})",
        parent.name, parent.ep_type, parent.ep_iface
    );
    Ok(())
}

/// Resolve an existing 3GPP profile index matching `apn` (case-insensitive).
/// On 5G NR SA, passing the matching 3GPP profile index prevents secondary APNs
/// (e.g. `ims`) from colliding with profile 1 (`INTERNAL_CALL_ALREADY_PRESENT`).
fn find_3gpp_profile(qrtr: &QrtrTransport, sub_id: u32, apn: &str) -> Option<u8> {
    if apn.is_empty() {
        return None;
    }
    let fd = open_qrtr_socket().ok()?;
    if sub_id > 0 {
        let mut sub = TlvWriter::new();
        sub.put_u32(0x01, sub_id);
        let _ = qrtr.send_recv_on_fd(
            fd.as_raw_fd(),
            ServiceId::Wds,
            WDS_BIND_SUBSCRIPTION,
            sub.as_slice(),
            Duration::from_secs(2),
        );
    }
    let mut pl = TlvWriter::new();
    pl.put_u8(0x10, 0); // Profile type = 3GPP (0)
    let resp = qrtr
        .send_recv_on_fd(
            fd.as_raw_fd(),
            ServiceId::Wds,
            WDS_GET_PROFILE_LIST,
            pl.as_slice(),
            Duration::from_secs(2),
        )
        .ok()?;
    let r = TlvReader::from_packet(&resp).ok()?;
    r.check_result().ok()?;
    let list = r.find(0x01)?;
    let count = *list.first()? as usize;
    let mut off = 1usize;
    for _ in 0..count {
        if off + 3 > list.len() {
            break;
        }
        let _ptype = list[off];
        let pidx = list[off + 1];
        let name_len = list[off + 2] as usize;
        off += 3 + name_len;
        if off > list.len() {
            break;
        }
        let mut ps = TlvWriter::new();
        ps.put_tlv(0x01, &[0u8, pidx]); // 3GPP + profile_index
        if let Ok(sresp) = qrtr.send_recv_on_fd(
            fd.as_raw_fd(),
            ServiceId::Wds,
            WDS_GET_PROFILE_SETTINGS,
            ps.as_slice(),
            Duration::from_secs(2),
        ) {
            if let Ok(sr) = TlvReader::from_packet(&sresp) {
                if sr.check_result().is_ok() {
                    if let Some(a) = sr.find(0x14) {
                        let prof_apn = String::from_utf8_lossy(a)
                            .trim_matches('\0')
                            .to_string();
                        if prof_apn.eq_ignore_ascii_case(apn) {
                            return Some(pidx);
                        }
                    }
                }
            }
        }
    }
    None
}

fn start_pdn_family(
    qrtr: &QrtrTransport,
    parent: &ParentInterface,
    sub_id: u32,
    mux_id: u8,
    apn: &str,
    profile_idx: Option<u8>,
    ip_family: u8, // 4 = IPv4, 6 = IPv6
) -> Result<(OwnedFd, u32, PdnSettings), QmiError> {
    let fd = open_qrtr_socket()?;

    // 0. Bind subscription (DSDS: 0 = primary, 1 = secondary).
    if sub_id > 0 {
        let mut sub = TlvWriter::new();
        sub.put_u32(0x01, sub_id);
        let _ = qrtr.send_recv_on_fd(
            fd.as_raw_fd(),
            ServiceId::Wds,
            WDS_BIND_SUBSCRIPTION,
            sub.as_slice(),
            Duration::from_secs(2),
        );
    }

    // 1. Set client IP family preference BEFORE binding mux data port.
    let mut ipf = TlvWriter::new();
    ipf.put_u8(0x01, ip_family);
    let _ = qrtr.send_recv_on_fd(
        fd.as_raw_fd(),
        ServiceId::Wds,
        WDS_SET_CLIENT_IP_FAMILY_PREF,
        ipf.as_slice(),
        Duration::from_secs(2),
    );

    // 2. Bind Mux Data Port on this persistent WDS client socket.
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
    if let Err(e) = TlvReader::from_packet(&r)?.check_result() {
        warn!("QMI WDS: bind_mux_data_port(mux={mux_id}) failed: {e:?}");
        return Err(e);
    }

    // 3. Start Network Interface (with matching 3GPP profile index when available).
    let mut start = TlvWriter::new();
    if !apn.is_empty() {
        start.put_tlv(0x14, apn.as_bytes());
    }
    start.put_u8(0x19, ip_family);
    if let Some(pidx) = profile_idx {
        start.put_u8(0x31, pidx);
    }
    let r2 = qrtr.send_recv_on_fd(
        fd.as_raw_fd(),
        ServiceId::Wds,
        WDS_START_NETWORK,
        start.as_slice(),
        Duration::from_secs(15),
    )?;
    let reader = TlvReader::from_packet(&r2)?;
    if let Err(e) = reader.check_result() {
        let cer = reader.find(0x10).and_then(le_u16);
        let vcer = reader.find(0x11).and_then(|v| {
            if v.len() >= 4 {
                Some((le_u16(&v[0..2])?, le_u16(&v[2..4])?))
            } else {
                None
            }
        });
        warn!(
            "QMI WDS: start_network(apn='{apn}', ip={ip_family}, prof={profile_idx:?}) failed: {e:?} cer={cer:?} vcer={vcer:?}"
        );
        return Err(e);
    }
    let packet_handle = reader
        .find(0x01)
        .and_then(le_u32)
        .ok_or(QmiError::Malformed("missing WDS packet handle TLV 0x01"))?;

    // 4. Get Current Settings (IP, Gateway, DNS, MTU, P-CSCF TLV 0x2C/0x2E).
    let mut mask = TlvWriter::new();
    // APN(3)|DNS(4)|IP(8)|GW(9)|PCSCF_ADDR(10)|PCSCF_LIST(11)|PCSCF_DOM(12)|MTU(13) = 0x3F18
    mask.put_u32(0x10, 0x0000_3F18);
    let r3 = qrtr.send_recv_on_fd(
        fd.as_raw_fd(),
        ServiceId::Wds,
        WDS_GET_CURRENT_SETTINGS,
        mask.as_slice(),
        Duration::from_secs(3),
    )?;
    let sr = TlvReader::from_packet(&r3)?;
    if let Err(e) = sr.check_result() {
        warn!("QMI WDS: get_current_settings(apn='{apn}', ip={ip_family}) failed: {e:?}");
        return Err(e);
    }
    let settings = parse_current_settings(&sr);
    Ok((fd, packet_handle, settings))
}

/// Starts a single-stack (`IP` or `IPV6`) or true dual-stack (`IPV4V6`) PDN
/// session on `mux_id`. For `IPV4V6`, IPv6 is brought up first (avoiding modem
/// CLAT interference on IPv6-only 5G SA networks) and IPv4 is brought up on a
/// companion WDS client bound to the same `mux_id` when supported by the carrier.
pub fn start_pdn(
    qrtr: &QrtrTransport,
    parent: &ParentInterface,
    sub_id: u32,
    mux_id: u8,
    ifname: String,
    apn: &str,
    want_v4: bool,
    want_v6: bool,
) -> Result<WdsSession, QmiError> {
    let profile_idx = find_3gpp_profile(qrtr, sub_id, apn);

    let v6_res = if want_v6 {
        Some(start_pdn_family(qrtr, parent, sub_id, mux_id, apn, profile_idx, 6))
    } else {
        None
    };

    let v4_res = if want_v4 {
        Some(start_pdn_family(qrtr, parent, sub_id, mux_id, apn, profile_idx, 4))
    } else {
        None
    };

    let (fd, packet_handle, aux_fd, aux_packet_handle, settings) = match (v6_res, v4_res) {
        (Some(Ok((fd6, h6, mut s6))), Some(Ok((fd4, h4, s4)))) => {
            s6.ipv4_addr = s4.ipv4_addr;
            s6.ipv4_prefix = s4.ipv4_prefix;
            s6.ipv4_gw = s4.ipv4_gw;
            s6.ipv4_dns = s4.ipv4_dns;
            for p in s4.pcscf {
                if !s6.pcscf.contains(&p) {
                    s6.pcscf.push(p);
                }
            }
            if s4.mtu > 0 && (s6.mtu == 0 || s4.mtu < s6.mtu) {
                s6.mtu = s4.mtu;
            }
            (fd6, h6, Some(fd4), Some(h4), s6)
        }
        (Some(Ok((fd6, h6, s6))), _) => (fd6, h6, None, None, s6),
        (_, Some(Ok((fd4, h4, s4)))) => (fd4, h4, None, None, s4),
        (Some(Err(e)), _) => return Err(e),
        (_, Some(Err(e))) => return Err(e),
        (None, None) => return Err(QmiError::Malformed("neither IPv4 nor IPv6 requested")),
    };

    info!(
        "QMI WDS: started PDN sub={} apn='{}' mux={} if={} prof={:?} handle=0x{:x} aux={:?} v4={:?} v6={:?} pcscf={:?}",
        sub_id, apn, mux_id, ifname, profile_idx, packet_handle, aux_packet_handle, settings.ipv4_addr, settings.ipv6_addr, settings.pcscf
    );

    Ok(WdsSession {
        fd: Some(fd),
        aux_fd,
        stop_efd: None,
        packet_handle,
        aux_packet_handle,
        mux_id,
        ifname,
        apn: apn.to_string(),
        settings,
    })
}

pub fn go_dormant_on_fd(qrtr: &QrtrTransport, raw_fd: libc::c_int) {
    let _ = qrtr.send_recv_on_fd(
        raw_fd,
        ServiceId::Wds,
        WDS_GO_DORMANT,
        &[],
        Duration::from_secs(2),
    );
}

pub fn stop_pdn_on_fd(qrtr: &QrtrTransport, raw_fd: libc::c_int, packet_handle: u32) {
    let mut w = TlvWriter::new();
    w.put_u32(0x01, packet_handle);
    let _ = qrtr.send_recv_on_fd(
        raw_fd,
        ServiceId::Wds,
        WDS_STOP_NETWORK,
        w.as_slice(),
        Duration::from_secs(3),
    );
}

pub fn stop_pdn(qrtr: &QrtrTransport, session: &WdsSession) {
    if let Some(efd) = session.stop_efd.as_ref() {
        let val: u64 = 1;
        let _ = unsafe {
            libc::write(
                efd.as_raw_fd(),
                &val as *const u64 as *const libc::c_void,
                std::mem::size_of::<u64>(),
            )
        };
    } else if let Some(fd) = session.fd.as_ref() {
        stop_pdn_on_fd(qrtr, fd.as_raw_fd(), session.packet_handle);
    }
    if let (Some(afd), Some(ah)) = (session.aux_fd.as_ref(), session.aux_packet_handle) {
        stop_pdn_on_fd(qrtr, afd.as_raw_fd(), ah);
    }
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
