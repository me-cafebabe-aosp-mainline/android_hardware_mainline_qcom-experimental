//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! `android.hardware.radio.data.IRadioData` (AIDL v5) — in-process QMI WDA/WDS + RMNET.

use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use android_hardware_radio::aidl::android::hardware::radio::{
    AccessNetwork::AccessNetwork, RadioError::RadioError, RadioIndicationType::RadioIndicationType,
};
use android_hardware_radio_data::aidl::android::hardware::radio::data::{
    DataCallFailCause::DataCallFailCause, DataProfileInfo::DataProfileInfo,
    DataRequestReason::DataRequestReason, DataThrottlingAction::DataThrottlingAction,
    ImsDataNetworkInfo::ImsDataNetworkInfo, IRadioData::IRadioData,
    IRadioDataIndication::IRadioDataIndication, IRadioDataResponse::IRadioDataResponse,
    KeepaliveRequest::KeepaliveRequest, KeepaliveStatus::KeepaliveStatus,
    LinkAddress::LinkAddress, PdpProtocolType::PdpProtocolType,
    SetupDataCallResult::{self as SetupDataCallResultConst, SetupDataCallResult},
    SliceInfo::SliceInfo, SlicingConfig::SlicingConfig,
};
use binder::{Interface, Result as BinderResult, Strong};
use log::{info, warn};

use crate::hal::{qmi_to_radio_err, resp_err, resp_ok};
use crate::netlink;
use crate::qmi::{wds, QmiHeader, TlvReader};
use crate::state::ModemState;

pub struct RadioDataHal {
    slot: usize,
    state: Arc<ModemState>,
    resp: Mutex<Option<Strong<dyn IRadioDataResponse>>>,
}

impl RadioDataHal {
    pub fn new(slot: usize, state: Arc<ModemState>) -> Self {
        Self {
            slot,
            state,
            resp: Mutex::new(None),
        }
    }

    fn response(&self) -> Option<Strong<dyn IRadioDataResponse>> {
        self.resp.lock().unwrap().clone()
    }

    fn build_call_result(cid: i32, sess: &wds::WdsSession) -> SetupDataCallResult {
        let s = &sess.settings;
        let mut addresses = Vec::new();
        let mut dnses = Vec::new();
        let mut gateways = Vec::new();

        if let Some(v4) = s.ipv4_addr {
            addresses.push(LinkAddress {
                address: format!("{v4}/{}", s.ipv4_prefix),
                addressProperties: 0,
                deprecationTime: -1,
                expirationTime: -1,
            });
        }
        if let Some(v6) = s.ipv6_addr {
            addresses.push(LinkAddress {
                address: format!("{v6}/{}", s.ipv6_prefix),
                addressProperties: 0,
                deprecationTime: -1,
                expirationTime: -1,
            });
        }
        for d in &s.ipv4_dns {
            dnses.push(d.to_string());
        }
        for d in &s.ipv6_dns {
            dnses.push(d.to_string());
        }
        if let Some(g) = s.ipv4_gw {
            gateways.push(g.to_string());
        }
        if let Some(g) = s.ipv6_gw {
            gateways.push(g.to_string());
        }

        let proto = match (s.ipv4_addr.is_some(), s.ipv6_addr.is_some()) {
            (true, true) => PdpProtocolType::IPV4V6,
            (false, true) => PdpProtocolType::IPV6,
            _ => PdpProtocolType::IP,
        };

        SetupDataCallResult {
            cause: DataCallFailCause::NONE,
            suggestedRetryTime: -1,
            cid,
            active: SetupDataCallResultConst::DATA_CONNECTION_STATUS_ACTIVE,
            r#type: proto,
            ifname: sess.ifname.clone(),
            addresses,
            dnses,
            gateways,
            pcscf: s.pcscf.clone(),
            mtuV4: s.mtu as i32,
            mtuV6: s.mtu as i32,
            ..Default::default()
        }
    }

    fn notify_call_list_changed(&self) {
        let (ind, list) = {
            let s = self.state.slots[self.slot].lock().unwrap();
            let list: Vec<SetupDataCallResult> = s
                .wds_sessions
                .iter()
                .map(|(&cid, sess)| Self::build_call_result(cid, sess))
                .collect();
            (s.data_ind.clone(), list)
        };
        if let Some(cb) = ind {
            let _ = cb.dataCallListChanged(RadioIndicationType::UNSOLICITED, &list);
        }
    }
}

impl Interface for RadioDataHal {}

impl IRadioData for RadioDataHal {
    fn setResponseFunctions(
        &self,
        radio_data_response: &Strong<dyn IRadioDataResponse>,
        radio_data_indication: &Strong<dyn IRadioDataIndication>,
    ) -> BinderResult<()> {
        *self.resp.lock().unwrap() = Some(radio_data_response.clone());
        self.state.slots[self.slot].lock().unwrap().data_ind = Some(radio_data_indication.clone());
        Ok(())
    }

    fn setupDataCall(
        &self,
        serial: i32,
        _access_network: AccessNetwork,
        data_profile_info: &DataProfileInfo,
        _roaming_allowed: bool,
        _reason: DataRequestReason,
        _addresses: &[LinkAddress],
        _dnses: &[String],
        _pdu_session_id: i32,
        _slice_info: Option<&SliceInfo>,
        _match_all_rule_allowed: bool,
    ) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        let Some(parent) = self.state.ensure_parent_and_wda() else {
            warn!("No RMNET parent interface found for setupDataCall");
            let _ = cb.setupDataCallResponse(
                &resp_err(serial, RadioError::INTERNAL_ERR),
                &SetupDataCallResult::default(),
            );
            return Ok(());
        };

        let slot = self.slot;
        let (cid, mux_id, ifname) = {
            let mut s = self.state.slots[slot].lock().unwrap();
            let base = if slot == 0 { 1 } else { 5 };
            let local = ((s.next_cid - 1) % 4) + 1;
            s.next_cid = if local >= 4 { 1 } else { local + 1 };
            let cid = base + local - 1;
            let mux_id = cid as u8;
            let ifname = format!("rmnet_data{}", cid - 1);
            (cid, mux_id, ifname)
        };

        if let Err(e) = netlink::create_rmnet_link(&parent, &ifname, mux_id as u16) {
            warn!("Failed to create {ifname} (mux={mux_id}): errno={e}");
            let _ = cb.setupDataCallResponse(
                &resp_err(serial, RadioError::INTERNAL_ERR),
                &SetupDataCallResult::default(),
            );
            return Ok(());
        }

        let (want_v4, want_v6) = match data_profile_info.protocol {
            PdpProtocolType::IP => (true, false),
            PdpProtocolType::IPV6 => (false, true),
            _ => (true, true), // True dual-stack IPV4V6 (IPv6 first, companion IPv4 if supported)
        };

        let sess = match wds::start_pdn(
            &self.state.qrtr,
            &parent,
            slot as u32,
            mux_id,
            ifname.clone(),
            &data_profile_info.apn,
            want_v4,
            want_v6,
        ) {
            Ok(sess) => sess,
            Err(e) => {
                warn!(
                    "QMI WDS start_pdn failed for slot={} apn='{}' mux={}: {:?}",
                    slot, data_profile_info.apn, mux_id, e
                );
                let _ = netlink::delete_link(&ifname);
                let _ = cb.setupDataCallResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &SetupDataCallResult::default(),
                );
                return Ok(());
            }
        };

        if let Some(v4) = sess.settings.ipv4_addr {
            if let Err(e) = netlink::add_ipv4_addr(&ifname, v4, sess.settings.ipv4_prefix) {
                warn!("Failed to assign IPv4 {v4} on {ifname}: errno={e}");
            }
        }
        if let Some(v6) = sess.settings.ipv6_addr {
            if let Err(e) = netlink::add_ipv6_addr(&ifname, v6, sess.settings.ipv6_prefix) {
                warn!("Failed to assign IPv6 {v6} on {ifname}: errno={e}");
            }
        }

        let mut sess = sess;
        let res = Self::build_call_result(cid, &sess);
        let mon_fd = sess.fd.take();
        let efd_raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        let mon_stop = if efd_raw >= 0 {
            let dup_raw = unsafe { libc::fcntl(efd_raw, libc::F_DUPFD_CLOEXEC, 0) };
            if dup_raw >= 0 {
                sess.stop_efd = Some(unsafe { OwnedFd::from_raw_fd(efd_raw) });
                Some(unsafe { OwnedFd::from_raw_fd(dup_raw) })
            } else {
                unsafe { libc::close(efd_raw) };
                None
            }
        } else {
            None
        };
        let packet_handle = sess.packet_handle;
        let mon_ifname = sess.ifname.clone();
        let mon_apn = sess.apn.clone();

        self.state.slots[slot]
            .lock()
            .unwrap()
            .wds_sessions
            .insert(cid, sess);
        let _ = cb.setupDataCallResponse(&resp_ok(serial), &res);
        self.notify_call_list_changed();

        if let (Some(wds_fd), Some(stop_fd)) = (mon_fd, mon_stop) {
            let st = Arc::clone(&self.state);
            let enable_dormancy =
                !mon_apn.eq_ignore_ascii_case("ims") && !mon_apn.eq_ignore_ascii_case("sos");
            let _ = thread::Builder::new()
                .name(format!("qmi-wds-{cid}"))
                .spawn(move || {
                    let raw_fd = wds_fd.as_raw_fd();
                    let stop_raw = stop_fd.as_raw_fd();
                    let mut buf = [0u8; 1024];
                    let mut last_bytes = read_iface_bytes(&mon_ifname);
                    let mut idle_secs = 0u32;
                    let mut had_traffic = false;
                    let mut dormant_sent = false;
                    loop {
                        let low_data = st.slots[slot].lock().unwrap().low_data_expected;
                        let timeout_ms: libc::c_int = if !enable_dormancy {
                            -1
                        } else if dormant_sent {
                            if low_data { 60_000 } else { 30_000 }
                        } else if low_data {
                            3_000
                        } else {
                            15_000
                        };
                        let mut pfds = [
                            libc::pollfd {
                                fd: raw_fd,
                                events: libc::POLLIN,
                                revents: 0,
                            },
                            libc::pollfd {
                                fd: stop_raw,
                                events: libc::POLLIN,
                                revents: 0,
                            },
                        ];
                        let pr = unsafe { libc::poll(pfds.as_mut_ptr(), 2, timeout_ms) };
                        if pr == 0 {
                            // Idle timeout: evaluate fast dormancy (QMI_WDS_GO_DORMANT).
                            let cur = read_iface_bytes(&mon_ifname);
                            if cur != last_bytes {
                                last_bytes = cur;
                                idle_secs = 0;
                                had_traffic = true;
                                dormant_sent = false;
                            } else if had_traffic && !dormant_sent {
                                idle_secs += (timeout_ms / 1000) as u32;
                                let threshold = if low_data { 3 } else { 15 };
                                if idle_secs >= threshold {
                                    wds::go_dormant_on_fd(&st.qrtr, raw_fd);
                                    dormant_sent = true;
                                    had_traffic = false;
                                    idle_secs = 0;
                                }
                            }
                            continue;
                        }
                        if pr < 0 {
                            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                            if err != libc::EINTR {
                                thread::sleep(Duration::from_millis(100));
                            }
                            continue;
                        }
                        if (pfds[1].revents & libc::POLLIN) != 0 {
                            wds::stop_pdn_on_fd(&st.qrtr, raw_fd, packet_handle);
                            break;
                        }
                        if (pfds[0].revents & libc::POLLIN) == 0 {
                            continue;
                        }
                        let n = unsafe {
                            libc::recv(
                                raw_fd,
                                buf.as_mut_ptr() as *mut libc::c_void,
                                buf.len(),
                                libc::MSG_DONTWAIT,
                            )
                        };
                        if n < 7 {
                            continue;
                        }
                        let pkt = &buf[..n as usize];
                        let Ok(hdr) = QmiHeader::parse(pkt) else {
                            continue;
                        };
                        if hdr.flags == 0x04 && hdr.msg_id == wds::IND_PKT_SRVC_STATUS {
                            if let Ok(r) = TlvReader::from_packet(pkt) {
                                // TLV 0x01 byte 0: 1 = DISCONNECTED, 2 = CONNECTED
                                let conn_status = r.find(0x01).and_then(|v| v.first().copied());
                                if conn_status == Some(1) {
                                    info!(
                                        "QMI WDS: modem disconnected PDN slot={slot} cid={cid} apn='{mon_apn}' if={mon_ifname}"
                                    );
                                    let (ind, list) = {
                                        let mut s = st.slots[slot].lock().unwrap();
                                        s.wds_sessions.remove(&cid);
                                        let list: Vec<SetupDataCallResult> = s
                                            .wds_sessions
                                            .iter()
                                            .map(|(&c, se)| Self::build_call_result(c, se))
                                            .collect();
                                        (s.data_ind.clone(), list)
                                    };
                                    let _ = netlink::delete_link(&mon_ifname);
                                    if let Some(cb_ind) = ind {
                                        let _ = cb_ind.dataCallListChanged(
                                            RadioIndicationType::UNSOLICITED,
                                            &list,
                                        );
                                    }
                                    break;
                                }
                            }
                        }
                    }
                });
        }
        Ok(())
    }

    fn deactivateDataCall(
        &self,
        serial: i32,
        cid: i32,
        _reason: DataRequestReason,
    ) -> BinderResult<()> {
        let removed = self.state.slots[self.slot]
            .lock()
            .unwrap()
            .wds_sessions
            .remove(&cid);
        if let Some(sess) = removed {
            wds::stop_pdn(&self.state.qrtr, &sess);
            let _ = netlink::delete_link(&sess.ifname);
        }
        if let Some(cb) = self.response() {
            let _ = cb.deactivateDataCallResponse(&resp_ok(serial));
        }
        self.notify_call_list_changed();
        Ok(())
    }

    fn getDataCallList(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let list: Vec<SetupDataCallResult> = self.state.slots[self.slot]
                .lock()
                .unwrap()
                .wds_sessions
                .iter()
                .map(|(&cid, sess)| Self::build_call_result(cid, sess))
                .collect();
            let _ = cb.getDataCallListResponse(&resp_ok(serial), &list);
        }
        Ok(())
    }

    fn setInitialAttachApn(
        &self,
        serial: i32,
        _data_profile_info: Option<&DataProfileInfo>,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setInitialAttachApnResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setDataProfile(&self, serial: i32, _profiles: &[DataProfileInfo]) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setDataProfileResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setDataAllowed(&self, serial: i32, allow: bool) -> BinderResult<()> {
        self.state.slots[self.slot].lock().unwrap().data_allowed = allow;
        if let Some(cb) = self.response() {
            let _ = cb.setDataAllowedResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn allocatePduSessionId(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.allocatePduSessionIdResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                0,
            );
        }
        Ok(())
    }

    fn releasePduSessionId(&self, serial: i32, _id: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.releasePduSessionIdResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn startHandover(&self, serial: i32, _call_id: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.startHandoverResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn cancelHandover(&self, serial: i32, _call_id: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.cancelHandoverResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn getSlicingConfig(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getSlicingConfigResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                &SlicingConfig::default(),
            );
        }
        Ok(())
    }

    fn setDataThrottling(
        &self,
        serial: i32,
        _action: DataThrottlingAction,
        _duration_ms: i64,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setDataThrottlingResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn startKeepalive(&self, serial: i32, _keepalive: &KeepaliveRequest) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.startKeepaliveResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                &KeepaliveStatus::default(),
            );
        }
        Ok(())
    }

    fn stopKeepalive(&self, serial: i32, _session_handle: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.stopKeepaliveResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setUserDataEnabled(&self, serial: i32, _enabled: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setUserDataEnabledResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setUserDataRoamingEnabled(&self, serial: i32, _enabled: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setUserDataRoamingEnabledResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn notifyImsDataNetwork(&self, serial: i32, _info: &ImsDataNetworkInfo) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.notifyImsDataNetworkResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn responseAcknowledgement(&self) -> BinderResult<()> {
        Ok(())
    }
}

fn read_iface_bytes(ifname: &str) -> u64 {
    let rx: u64 = fs::read_to_string(format!("/sys/class/net/{ifname}/statistics/rx_bytes"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    let tx: u64 = fs::read_to_string(format!("/sys/class/net/{ifname}/statistics/tx_bytes"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    rx.saturating_add(tx)
}
