//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! Linux QRTR (`AF_QIPCRTR`) service discovery and QMI datagram transport.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use log::{debug, info, warn};

use crate::qmi::{QmiError, QmiHeader, ServiceId};

const AF_QIPCRTR: libc::c_int = 42;
const QRTR_PORT_CTRL: u32 = 0xfffffffe;
const QRTR_TYPE_NEW_SERVER: u32 = 4;
const QRTR_TYPE_DEL_SERVER: u32 = 5;
const QRTR_TYPE_NEW_LOOKUP: u32 = 10;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SockAddrQrtr {
    sq_family: u16,
    sq_node: u32,
    sq_port: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct QrtrCtrlPkt {
    cmd: u32,
    service: u32,
    instance: u32,
    node: u32,
    port: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QrtrEndpoint {
    pub node: u32,
    pub port: u32,
}

struct RegistryState {
    services: HashMap<u32, QrtrEndpoint>,
}

struct ThreadQrtrCache {
    generation: u32,
    unbound: Option<OwnedFd>,
    bound: HashMap<(u32, usize), OwnedFd>,
}

impl ThreadQrtrCache {
    fn sync_generation(&mut self, gen: u32) {
        if self.generation != gen {
            self.unbound = None;
            self.bound.clear();
            self.generation = gen;
        }
    }
}

thread_local! {
    static THREAD_QRTR_CACHE: RefCell<ThreadQrtrCache> = RefCell::new(ThreadQrtrCache {
        generation: 0,
        unbound: None,
        bound: HashMap::new(),
    });
}

/// Shared QRTR transport managing dynamic service discovery and QMI RPCs.
pub struct QrtrTransport {
    registry: Arc<(Mutex<RegistryState>, Condvar)>,
    generation: Arc<AtomicU32>,
    txn: AtomicU16,
}

impl QrtrTransport {
    pub fn start() -> Result<Arc<Self>, QmiError> {
        let ctrl_fd = open_qrtr_socket()?;
        let local_node = get_local_node(ctrl_fd.as_raw_fd())?;

        // Subscribe to all QRTR service announcements (service=0, instance=0).
        let pkt = QrtrCtrlPkt {
            cmd: QRTR_TYPE_NEW_LOOKUP,
            service: 0,
            instance: 0,
            node: 0,
            port: 0,
        };
        let dst = SockAddrQrtr {
            sq_family: AF_QIPCRTR as u16,
            sq_node: local_node,
            sq_port: QRTR_PORT_CTRL,
        };
        send_raw(ctrl_fd.as_raw_fd(), &dst, as_bytes(&pkt))?;

        let registry = Arc::new((
            Mutex::new(RegistryState {
                services: HashMap::new(),
            }),
            Condvar::new(),
        ));
        let reg_clone = Arc::clone(&registry);
        let generation = Arc::new(AtomicU32::new(0));
        let gen_clone = Arc::clone(&generation);

        thread::Builder::new()
            .name("qrtr-ctrl".into())
            .spawn(move || ctrl_loop(ctrl_fd, reg_clone, gen_clone))
            .map_err(|_| QmiError::Transport(libc::EAGAIN))?;

        Ok(Arc::new(Self {
            registry,
            generation,
            txn: AtomicU16::new(1),
        }))
    }

    pub fn lookup(&self, svc: ServiceId) -> Option<QrtrEndpoint> {
        let (lock, _) = &*self.registry;
        lock.lock().unwrap().services.get(&(svc as u32)).copied()
    }

    pub fn wait_for_service(&self, svc: ServiceId, timeout: Duration) -> Option<QrtrEndpoint> {
        let (lock, cvar) = &*self.registry;
        let deadline = Instant::now() + timeout;
        let mut guard = lock.lock().unwrap();
        loop {
            if let Some(ep) = guard.services.get(&(svc as u32)).copied() {
                return Some(ep);
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return None;
            }
            let (g, res) = cvar.wait_timeout(guard, rem).unwrap();
            guard = g;
            if res.timed_out() {
                return guard.services.get(&(svc as u32)).copied();
            }
        }
    }

    pub fn next_txn(&self) -> u16 {
        let t = self.txn.fetch_add(1, Ordering::Relaxed);
        if t == 0 {
            self.txn.fetch_add(1, Ordering::Relaxed)
        } else {
            t
        }
    }

    /// Synchronous QMI request/response using a lock-free thread-local QRTR socket.
    pub fn send_recv(
        &self,
        svc: ServiceId,
        msg_id: u16,
        tlvs: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, QmiError> {
        let gen = self.generation.load(Ordering::Acquire);
        let fd = THREAD_QRTR_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            cache.sync_generation(gen);
            cache.unbound.take()
        });
        let fd = match fd {
            Some(f) => f,
            None => open_qrtr_socket()?,
        };
        let res = self.send_recv_on_fd(fd.as_raw_fd(), svc, msg_id, tlvs, timeout);
        if res.is_ok() && self.generation.load(Ordering::Acquire) == gen {
            THREAD_QRTR_CACHE.with(|cell| {
                let mut cache = cell.borrow_mut();
                if cache.generation == gen {
                    cache.unbound = Some(fd);
                }
            });
        }
        res
    }

    /// Bind a persistent QRTR socket to a DSDS subscription (`0 = primary`,
    /// `1 = secondary`) using a service-specific `BIND_SUBSCRIPTION` message
    /// whose TLV `0x01` is a `u8` subscription index.
    pub fn bind_sub_u8_on_fd(
        &self,
        fd: libc::c_int,
        svc: ServiceId,
        bind_msg_id: u16,
        sub: usize,
    ) -> Result<(), QmiError> {
        if sub == 0 {
            return Ok(());
        }
        let tlv = [0x01u8, 0x01, 0x00, sub as u8];
        let resp = self.send_recv_on_fd(fd, svc, bind_msg_id, &tlv, Duration::from_secs(2))?;
        crate::qmi::TlvReader::from_packet(&resp)?.check_result()
    }

    /// Synchronous QMI request/response bound to a DSDS subscription (`0 = primary`,
    /// `1 = secondary`) using a lock-free thread-local pre-bound QRTR socket.
    pub fn send_recv_sub_u8(
        &self,
        svc: ServiceId,
        bind_msg_id: u16,
        sub: usize,
        msg_id: u16,
        tlvs: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, QmiError> {
        if sub == 0 {
            return self.send_recv(svc, msg_id, tlvs, timeout);
        }
        let gen = self.generation.load(Ordering::Acquire);
        let key = (svc as u32, sub);
        let cached = THREAD_QRTR_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            cache.sync_generation(gen);
            cache.bound.remove(&key)
        });
        let fd = match cached {
            Some(f) => f,
            None => {
                let f = open_qrtr_socket()?;
                self.bind_sub_u8_on_fd(f.as_raw_fd(), svc, bind_msg_id, sub)?;
                f
            }
        };
        let res = self.send_recv_on_fd(fd.as_raw_fd(), svc, msg_id, tlvs, timeout);
        if res.is_ok() && self.generation.load(Ordering::Acquire) == gen {
            THREAD_QRTR_CACHE.with(|cell| {
                let mut cache = cell.borrow_mut();
                if cache.generation == gen {
                    cache.bound.insert(key, fd);
                }
            });
        }
        res
    }

    /// Synchronous QMI request/response on a caller-owned persistent QRTR socket
    /// (required for stateful services such as WDS/IMS client bindings).
    pub fn send_recv_on_fd(
        &self,
        fd: libc::c_int,
        svc: ServiceId,
        msg_id: u16,
        tlvs: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, QmiError> {
        let ep = self
            .lookup(svc)
            .ok_or(QmiError::ServiceUnavailable(svc as u32))?;
        let txn = self.next_txn();

        let mut pkt = Vec::with_capacity(7 + tlvs.len());
        pkt.extend_from_slice(&QmiHeader::request(txn, msg_id, tlvs.len() as u16).to_bytes());
        pkt.extend_from_slice(tlvs);

        let dst = SockAddrQrtr {
            sq_family: AF_QIPCRTR as u16,
            sq_node: ep.node,
            sq_port: ep.port,
        };
        send_raw(fd, &dst, &pkt)?;

        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; 4096];
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(QmiError::Timeout);
            }
            let ms = rem.as_millis().min(i32::MAX as u128) as libc::c_int;
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let pr = unsafe { libc::poll(&mut pfd, 1, ms) };
            if pr == 0 {
                return Err(QmiError::Timeout);
            }
            if pr < 0 {
                let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
                if err == libc::EINTR {
                    continue;
                }
                return Err(QmiError::Transport(err));
            }
            let n = unsafe {
                libc::recv(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0)
            };
            if n < 0 {
                let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
                return Err(QmiError::Transport(err));
            }
            let n = n as usize;
            if n < 7 {
                continue;
            }
            let hdr = QmiHeader::parse(&buf[..n])?;
            if hdr.flags == 0x02 && hdr.txn_id == txn && hdr.msg_id == msg_id {
                return Ok(buf[..n].to_vec());
            }
        }
    }

    /// Fire-and-forget QMI request on a persistent indication socket.
    pub fn send_on_fd(
        &self,
        fd: libc::c_int,
        svc: ServiceId,
        msg_id: u16,
        tlvs: &[u8],
    ) -> Result<u16, QmiError> {
        let ep = self
            .lookup(svc)
            .ok_or(QmiError::ServiceUnavailable(svc as u32))?;
        let txn = self.next_txn();

        let mut pkt = Vec::with_capacity(7 + tlvs.len());
        pkt.extend_from_slice(&QmiHeader::request(txn, msg_id, tlvs.len() as u16).to_bytes());
        pkt.extend_from_slice(tlvs);

        let dst = SockAddrQrtr {
            sq_family: AF_QIPCRTR as u16,
            sq_node: ep.node,
            sq_port: ep.port,
        };
        send_raw(fd, &dst, &pkt)?;
        Ok(txn)
    }
}

pub fn open_qrtr_socket() -> Result<OwnedFd, QmiError> {
    let fd = unsafe {
        libc::socket(
            AF_QIPCRTR,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
        return Err(QmiError::Transport(err));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn get_local_node(fd: libc::c_int) -> Result<u32, QmiError> {
    let mut addr = SockAddrQrtr::default();
    let mut len = std::mem::size_of::<SockAddrQrtr>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockname(
            fd,
            &mut addr as *mut SockAddrQrtr as *mut libc::sockaddr,
            &mut len,
        )
    };
    if rc < 0 {
        let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
        return Err(QmiError::Transport(err));
    }
    Ok(addr.sq_node)
}

fn send_raw(fd: libc::c_int, dst: &SockAddrQrtr, data: &[u8]) -> Result<(), QmiError> {
    let n = unsafe {
        libc::sendto(
            fd,
            data.as_ptr() as *const libc::c_void,
            data.len(),
            0,
            dst as *const SockAddrQrtr as *const libc::sockaddr,
            std::mem::size_of::<SockAddrQrtr>() as libc::socklen_t,
        )
    };
    if n < 0 {
        let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
        return Err(QmiError::Transport(err));
    }
    Ok(())
}

fn as_bytes<T: Sized>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}

fn ctrl_loop(
    ctrl_fd: OwnedFd,
    registry: Arc<(Mutex<RegistryState>, Condvar)>,
    generation: Arc<AtomicU32>,
) {
    let mut buf = [0u8; 256];
    loop {
        let n = unsafe {
            libc::recv(
                ctrl_fd.as_raw_fd(),
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
                0,
            )
        };
        if n < 0 {
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
            if err == libc::EINTR {
                continue;
            }
            warn!("QRTR ctrl recv error: {err}");
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        let n = n as usize;
        if n < std::mem::size_of::<QrtrCtrlPkt>() {
            continue;
        }
        let cmd = u32::from_ne_bytes(buf[0..4].try_into().unwrap());
        let service = u32::from_ne_bytes(buf[4..8].try_into().unwrap());
        let _instance = u32::from_ne_bytes(buf[8..12].try_into().unwrap());
        let node = u32::from_ne_bytes(buf[12..16].try_into().unwrap());
        let port = u32::from_ne_bytes(buf[16..20].try_into().unwrap());

        if service == 0 && node == 0 && port == 0 {
            continue;
        }

        let (lock, cvar) = &*registry;
        let mut guard = lock.lock().unwrap();
        match cmd {
            QRTR_TYPE_NEW_SERVER => {
                let ep = QrtrEndpoint { node, port };
                guard.services.insert(service, ep);
                if matches!(service, 1 | 2 | 3 | 5 | 9 | 11 | 18 | 26) {
                    info!("QRTR service {service} online at node={node} port={port}");
                } else {
                    debug!("QRTR service {service} online at node={node} port={port}");
                }
                cvar.notify_all();
            }
            QRTR_TYPE_DEL_SERVER => {
                if guard
                    .services
                    .get(&service)
                    .map(|e| e.node == node && e.port == port)
                    .unwrap_or(false)
                {
                    guard.services.remove(&service);
                    generation.fetch_add(1, Ordering::Release);
                    if matches!(service, 1 | 2 | 3 | 5 | 9 | 11 | 18 | 26) {
                        warn!("QRTR service {service} offline (node={node} port={port})");
                    }
                }
            }
            _ => {}
        }
    }
}
