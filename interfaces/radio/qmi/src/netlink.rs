//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! Pure-Rust `NETLINK_ROUTE` RMNET link management and parent netdev probing.

use std::ffi::CString;
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use log::{info, warn};

const RTM_NEWLINK: u16 = 16;
const RTM_DELLINK: u16 = 17;
const RTM_NEWADDR: u16 = 20;
const NLM_F_REQUEST: u16 = 0x0001;
const NLM_F_ACK: u16 = 0x0004;
const NLM_F_REPLACE: u16 = 0x0100;
const NLM_F_EXCL: u16 = 0x0200;
const NLM_F_CREATE: u16 = 0x0400;

const IFA_ADDRESS: u16 = 1;
const IFA_LOCAL: u16 = 2;
const IFA_F_NODAD: u8 = 0x02;

const IFLA_IFNAME: u16 = 3;
const IFLA_LINK: u16 = 5;
const IFLA_LINKINFO: u16 = 18;
const IFLA_INFO_KIND: u16 = 1;
const IFLA_INFO_DATA: u16 = 2;
const IFLA_RMNET_MUX_ID: u16 = 1;
const IFLA_RMNET_FLAGS: u16 = 2;

const RMNET_FLAGS_INGRESS_DEAGGREGATION: u32 = 0x0000_0001;
const RMNET_FLAGS_INGRESS_MAP_COMMANDS: u32 = 0x0000_0002;
const RMNET_FLAGS_INGRESS_MAP_CKSUMV5: u32 = 0x0000_0010;
const RMNET_FLAGS_EGRESS_MAP_CKSUMV5: u32 = 0x0000_0020;

#[derive(Clone, Debug)]
pub struct ParentInterface {
    pub name: String,
    pub ifindex: u32,
    pub ep_type: u32,  // 3 = PCIE, 4 = EMBEDDED (QmiDataEndpointType)
    pub ep_iface: u32, // 4 = MHI_IP_HW0 on SDX55, 1 = IPA embedded
}

/// Auto-detects the Qualcomm raw-IP WWAN parent netdev from `/sys/class/net`.
pub fn detect_parent_interface() -> Option<ParentInterface> {
    const CANDIDATES: &[(&str, u32, u32)] = &[
        ("mhi_hwip0", 3, 4), // External MHI PCIe modem (SDX55/SDX65/SDX75)
        ("rmnet_ipa0", 4, 1), // Internal SoC IPA modem
        ("ipa0", 4, 1),
    ];
    for &(name, ep_type, ep_iface) in CANDIDATES {
        let path = format!("/sys/class/net/{name}/ifindex");
        if let Ok(s) = fs::read_to_string(&path) {
            if let Ok(ifindex) = s.trim().parse::<u32>() {
                info!("Detected RMNET parent interface '{name}' (ifindex={ifindex})");
                return Some(ParentInterface {
                    name: name.to_string(),
                    ifindex,
                    ep_type,
                    ep_iface,
                });
            }
        }
    }
    None
}

fn open_netlink() -> Result<OwnedFd, i32> {
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn put_nla(buf: &mut Vec<u8>, nla_type: u16, payload: &[u8]) {
    let len = (4 + payload.len()) as u16;
    buf.extend_from_slice(&len.to_ne_bytes());
    buf.extend_from_slice(&nla_type.to_ne_bytes());
    buf.extend_from_slice(payload);
    let pad = align4(buf.len()) - buf.len();
    buf.resize(buf.len() + pad, 0);
}

fn nl_transact(msg: &[u8]) -> Result<(), i32> {
    let fd = open_netlink()?;
    let n = unsafe { libc::send(fd.as_raw_fd(), msg.as_ptr() as *const libc::c_void, msg.len(), 0) };
    if n < 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO));
    }
    let mut resp = [0u8; 512];
    let rn = unsafe {
        libc::recv(
            fd.as_raw_fd(),
            resp.as_mut_ptr() as *mut libc::c_void,
            resp.len(),
            0,
        )
    };
    if rn < 20 {
        return Err(libc::EIO);
    }
    let msg_type = u16::from_ne_bytes([resp[4], resp[5]]);
    if msg_type == libc::NLMSG_ERROR as u16 {
        let err = i32::from_ne_bytes([resp[16], resp[17], resp[18], resp[19]]);
        if err != 0 {
            return Err(-err);
        }
    }
    Ok(())
}

pub fn set_link_up(ifname: &str) -> Result<(), i32> {
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(libc::EIO);
    }
    let _owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut ifr: libc::ifreq = unsafe { std::mem::zeroed() };
    let c = CString::new(ifname).map_err(|_| libc::EINVAL)?;
    let bytes = c.as_bytes_with_nul();
    if bytes.len() > ifr.ifr_name.len() {
        return Err(libc::EINVAL);
    }
    for (dst, &src) in ifr.ifr_name.iter_mut().zip(bytes.iter()) {
        *dst = src as libc::c_char;
    }
    unsafe {
        if libc::ioctl(fd, libc::SIOCGIFFLAGS as _, &mut ifr) < 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO));
        }
        ifr.ifr_ifru.ifru_flags |= libc::IFF_UP as libc::c_short;
        if libc::ioctl(fd, libc::SIOCSIFFLAGS as _, &mut ifr) < 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO));
        }
    }
    Ok(())
}

pub fn create_rmnet_link(parent: &ParentInterface, ifname: &str, mux_id: u16) -> Result<(), i32> {
    // Clean up any stale link left from a prior crash.
    let _ = delete_link(ifname);

    let mut info_data = Vec::new();
    put_nla(&mut info_data, IFLA_RMNET_MUX_ID, &mux_id.to_ne_bytes());
    let flags = RMNET_FLAGS_INGRESS_DEAGGREGATION
        | RMNET_FLAGS_INGRESS_MAP_COMMANDS
        | RMNET_FLAGS_INGRESS_MAP_CKSUMV5
        | RMNET_FLAGS_EGRESS_MAP_CKSUMV5;
    let mut flags_pair = [0u8; 8];
    flags_pair[0..4].copy_from_slice(&flags.to_ne_bytes());
    flags_pair[4..8].copy_from_slice(&flags.to_ne_bytes());
    put_nla(&mut info_data, IFLA_RMNET_FLAGS, &flags_pair);

    let mut linkinfo = Vec::new();
    put_nla(&mut linkinfo, IFLA_INFO_KIND, b"rmnet\0");
    put_nla(&mut linkinfo, IFLA_INFO_DATA | 0x8000, &info_data);

    let mut msg = Vec::with_capacity(128);
    // nlmsghdr (16) + ifinfomsg (16)
    msg.resize(32, 0);
    let mut name_nul = ifname.as_bytes().to_vec();
    name_nul.push(0);
    put_nla(&mut msg, IFLA_IFNAME, &name_nul);
    put_nla(&mut msg, IFLA_LINK, &parent.ifindex.to_ne_bytes());
    put_nla(&mut msg, IFLA_LINKINFO | 0x8000, &linkinfo);

    let total_len = msg.len() as u32;
    msg[0..4].copy_from_slice(&total_len.to_ne_bytes());
    msg[4..6].copy_from_slice(&RTM_NEWLINK.to_ne_bytes());
    msg[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_EXCL).to_ne_bytes());
    msg[8..12].copy_from_slice(&1u32.to_ne_bytes());

    nl_transact(&msg)?;
    let _ = set_link_up(&parent.name);
    if let Err(e) = set_link_up(ifname) {
        warn!("Failed to bring {ifname} UP: errno={e}");
    }
    Ok(())
}

pub fn delete_link(ifname: &str) -> Result<(), i32> {
    let mut msg = Vec::with_capacity(64);
    msg.resize(32, 0);
    let mut name_nul = ifname.as_bytes().to_vec();
    name_nul.push(0);
    put_nla(&mut msg, IFLA_IFNAME, &name_nul);

    let total_len = msg.len() as u32;
    msg[0..4].copy_from_slice(&total_len.to_ne_bytes());
    msg[4..6].copy_from_slice(&RTM_DELLINK.to_ne_bytes());
    msg[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_ACK).to_ne_bytes());
    msg[8..12].copy_from_slice(&2u32.to_ne_bytes());

    nl_transact(&msg)
}

fn add_addr_raw(ifname: &str, family: u8, prefix: u8, addr: &[u8]) -> Result<(), i32> {
    let ifindex: u32 = fs::read_to_string(format!("/sys/class/net/{ifname}/ifindex"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .ok_or(libc::ENODEV)?;

    let mut msg = Vec::with_capacity(64);
    // nlmsghdr (16) + ifaddrmsg (8)
    msg.resize(24, 0);
    msg[16] = family;
    msg[17] = prefix;
    msg[18] = if family == libc::AF_INET6 as u8 {
        IFA_F_NODAD
    } else {
        0
    };
    msg[19] = 0; // RT_SCOPE_UNIVERSE
    msg[20..24].copy_from_slice(&ifindex.to_ne_bytes());

    put_nla(&mut msg, IFA_LOCAL, addr);
    put_nla(&mut msg, IFA_ADDRESS, addr);

    let total_len = msg.len() as u32;
    msg[0..4].copy_from_slice(&total_len.to_ne_bytes());
    msg[4..6].copy_from_slice(&RTM_NEWADDR.to_ne_bytes());
    msg[6..8]
        .copy_from_slice(&(NLM_F_REQUEST | NLM_F_CREATE | NLM_F_REPLACE | NLM_F_ACK).to_ne_bytes());
    msg[8..12].copy_from_slice(&3u32.to_ne_bytes());

    nl_transact(&msg)
}

pub fn add_ipv4_addr(ifname: &str, addr: Ipv4Addr, prefix: u8) -> Result<(), i32> {
    add_addr_raw(ifname, libc::AF_INET as u8, prefix, &addr.octets())
}

pub fn add_ipv6_addr(ifname: &str, addr: Ipv6Addr, prefix: u8) -> Result<(), i32> {
    add_addr_raw(ifname, libc::AF_INET6 as u8, prefix, &addr.octets())
}
