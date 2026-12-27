//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! Shared thread-safe modem state and background QRTR indication reactors.

use std::collections::HashMap;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use android_hardware_radio::aidl::android::hardware::radio::RadioIndicationType::RadioIndicationType;
use android_hardware_radio_config::aidl::android::hardware::radio::config::IRadioConfigIndication::IRadioConfigIndication;
use android_hardware_radio_data::aidl::android::hardware::radio::data::IRadioDataIndication::IRadioDataIndication;
use android_hardware_radio_messaging::aidl::android::hardware::radio::messaging::IRadioMessagingIndication::IRadioMessagingIndication;
use android_hardware_radio_modem::aidl::android::hardware::radio::modem::{
    IRadioModemIndication::IRadioModemIndication, RadioState::RadioState,
};
use android_hardware_radio_network::aidl::android::hardware::radio::network::IRadioNetworkIndication::IRadioNetworkIndication;
use android_hardware_radio_sim::aidl::android::hardware::radio::sim::IRadioSimIndication::IRadioSimIndication;
use android_hardware_radio_voice::aidl::android::hardware::radio::voice::IRadioVoiceIndication::IRadioVoiceIndication;
use binder::Strong;
use log::{info, warn};

use crate::netlink::{detect_parent_interface, ParentInterface};
use crate::qmi::{dms, ims, nas, uim, voice, wds, wms, QmiHeader, ServiceId, TlvReader};
use crate::qrtr::{open_qrtr_socket, QrtrTransport};

pub struct SlotState {
    pub radio_state: RadioState,
    pub modem_enabled: bool,
    pub allowed_network_types: i32,
    pub indication_filter: i32,
    pub low_data_expected: bool,
    pub power_save_mode: bool,
    pub charging_state: bool,
    pub location_updates: bool,
    pub data_allowed: bool,
    pub mute: bool,
    pub vonr_enabled: bool,
    pub last_mt_sms_txn: Option<u32>,
    pub wds_sessions: HashMap<i32, wds::WdsSession>,
    pub next_cid: i32,
    pub modem_ind: Option<Strong<dyn IRadioModemIndication>>,
    pub network_ind: Option<Strong<dyn IRadioNetworkIndication>>,
    pub sim_ind: Option<Strong<dyn IRadioSimIndication>>,
    pub data_ind: Option<Strong<dyn IRadioDataIndication>>,
    pub messaging_ind: Option<Strong<dyn IRadioMessagingIndication>>,
    pub voice_ind: Option<Strong<dyn IRadioVoiceIndication>>,
    pub nas_wake_fd: Option<OwnedFd>,
}

impl Default for SlotState {
    fn default() -> Self {
        Self {
            radio_state: RadioState::UNAVAILABLE,
            modem_enabled: true,
            allowed_network_types: 0x0011_CE0E, // GSM|WCDMA|LTE|NR
            indication_filter: 0x7F,
            low_data_expected: false,
            power_save_mode: false,
            charging_state: false,
            location_updates: true,
            data_allowed: true,
            mute: false,
            vonr_enabled: true,
            last_mt_sms_txn: None,
            wds_sessions: HashMap::new(),
            next_cid: 1,
            modem_ind: None,
            network_ind: None,
            sim_ind: None,
            data_ind: None,
            messaging_ind: None,
            voice_ind: None,
            nas_wake_fd: None,
        }
    }
}

pub struct ModemState {
    pub qrtr: Arc<QrtrTransport>,
    pub parent_if: Mutex<Option<ParentInterface>>,
    pub wda_configured: Mutex<bool>,
    pub config_ind: Mutex<Option<Strong<dyn IRadioConfigIndication>>>,
    pub slots: [Mutex<SlotState>; 2],
}

impl ModemState {
    pub fn new(qrtr: Arc<QrtrTransport>) -> Arc<Self> {
        let state = Arc::new(Self {
            qrtr,
            parent_if: Mutex::new(detect_parent_interface()),
            wda_configured: Mutex::new(false),
            config_ind: Mutex::new(None),
            slots: [
                Mutex::new(SlotState::default()),
                Mutex::new(SlotState::default()),
            ],
        });
        Self::spawn_bootstrap_and_reactors(Arc::clone(&state));
        state
    }

    pub fn ensure_parent_and_wda(&self) -> Option<ParentInterface> {
        let mut pguard = self.parent_if.lock().unwrap();
        if pguard.is_none() {
            *pguard = detect_parent_interface();
        }
        let parent = pguard.clone()?;
        let mut wda_ok = self.wda_configured.lock().unwrap();
        if !*wda_ok && wds::configure_wda_qmapv5(&self.qrtr, &parent).is_ok() {
            *wda_ok = true;
        }
        Some(parent)
    }

    pub fn set_radio_state(&self, slot: usize, new_state: RadioState) {
        let ind = {
            let mut s = self.slots[slot].lock().unwrap();
            if s.radio_state == new_state {
                return;
            }
            s.radio_state = new_state;
            s.modem_ind.clone()
        };
        if let Some(cb) = ind {
            let _ = cb.radioStateChanged(RadioIndicationType::UNSOLICITED, new_state);
        }
    }

    /// Notify the slot's NAS indication reactor to re-apply the current
    /// power/filter policy on its own QRTR socket (avoids calling `sendto` on a
    /// socket blocked in `recv`, which deadlocks on `lock_sock` in Linux `af_qrtr`).
    pub fn sync_nas_power_policy(&self, slot: usize) {
        let guard = self.slots[slot].lock().unwrap();
        if let Some(efd) = guard.nas_wake_fd.as_ref() {
            let val: u64 = 1;
            let _ = unsafe {
                libc::write(
                    efd.as_raw_fd(),
                    &val as *const u64 as *const libc::c_void,
                    std::mem::size_of::<u64>(),
                )
            };
        }
    }

    fn apply_nas_policy_on_fd(&self, slot: usize, fd: libc::c_int) {
        let (want_serving, want_sys, want_sig, hyst_db) = {
            let s = self.slots[slot].lock().unwrap();
            let is_on = s.radio_state == RadioState::ON;
            let want_serving =
                is_on && !s.low_data_expected && (s.indication_filter & 0x02 != 0);
            let want_sys = want_serving && s.location_updates;
            let want_sig = is_on && !s.low_data_expected && (s.indication_filter & 0x01 != 0);
            let hyst = if s.power_save_mode && !s.charging_state {
                6u16
            } else {
                3u16
            };
            (want_serving, want_sys, want_sig, hyst)
        };
        let reg_tlvs = nas::build_indication_register_tlvs(want_serving, want_sys, want_sig);
        let _ = self
            .qrtr
            .send_on_fd(fd, ServiceId::Nas, nas::MSG_INDICATION_REGISTER, &reg_tlvs);
        if want_sig {
            let sig_tlvs = nas::build_config_signal_info_v2_tlvs(hyst_db);
            let _ = self
                .qrtr
                .send_on_fd(fd, ServiceId::Nas, nas::MSG_CONFIG_SIGNAL_INFO_V2, &sig_tlvs);
        }
    }

    pub fn notify_sim_status_changed(&self) {
        for slot in 0..2 {
            let ind = self.slots[slot].lock().unwrap().sim_ind.clone();
            if let Some(cb) = ind {
                let _ = cb.simStatusChanged(RadioIndicationType::UNSOLICITED);
            }
        }
    }

    fn spawn_bootstrap_and_reactors(state: Arc<Self>) {
        thread::Builder::new()
            .name("qmi-bootstrap".into())
            .spawn(move || {
                // Wait for core QMI services (DMS + NAS + UIM) to appear on QRTR.
                loop {
                    if state.qrtr.wait_for_service(ServiceId::Dms, Duration::from_secs(5)).is_some()
                        && state.qrtr.wait_for_service(ServiceId::Nas, Duration::from_secs(5)).is_some()
                        && state.qrtr.wait_for_service(ServiceId::Uim, Duration::from_secs(5)).is_some()
                    {
                        break;
                    }
                    warn!("Waiting for QMI DMS/NAS/UIM on QRTR...");
                }
                info!("Core QMI services online on QRTR; initializing modem state");

                ims::disable_modem_ims(&state.qrtr);
                let _ = wms::set_routes(&state.qrtr, 0);
                let _ = wms::set_routes(&state.qrtr, 1);
                let _ = state.ensure_parent_and_wda();

                let initial_state = match dms::get_operating_mode(&state.qrtr) {
                    Ok(dms::OPERATING_MODE_ONLINE) => RadioState::ON,
                    _ => RadioState::OFF,
                };
                state.set_radio_state(0, initial_state);
                state.set_radio_state(1, initial_state);

                for slot in 0..2 {
                    Self::spawn_nas_reactor(Arc::clone(&state), slot);
                    Self::spawn_wms_reactor(Arc::clone(&state), slot);
                    Self::spawn_voice_reactor(Arc::clone(&state), slot);
                }
                Self::spawn_uim_reactor(Arc::clone(&state));
                state.sync_nas_power_policy(0);
                state.sync_nas_power_policy(1);
                state.notify_sim_status_changed();
            })
            .expect("spawn qmi-bootstrap");
    }

    fn spawn_nas_reactor(state: Arc<Self>, slot: usize) {
        let Ok(fd) = open_qrtr_socket() else {
            return;
        };
        let efd_raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if efd_raw < 0 {
            warn!("eventfd() failed for NAS reactor slot={slot}");
            return;
        }
        let wake_fd = unsafe { OwnedFd::from_raw_fd(efd_raw) };
        let wake_raw = wake_fd.as_raw_fd();
        state.slots[slot].lock().unwrap().nas_wake_fd = Some(wake_fd);

        thread::Builder::new()
            .name(format!("qmi-nas-ind-{slot}"))
            .spawn(move || {
                let raw_fd = fd.as_raw_fd();
                if let Err(e) = state.qrtr.bind_sub_u8_on_fd(
                    raw_fd,
                    ServiceId::Nas,
                    nas::MSG_BIND_SUBSCRIPTION,
                    slot,
                ) {
                    warn!("QMI NAS bind_subscription(slot={slot}) failed: {e:?}");
                }
                state.apply_nas_policy_on_fd(slot, raw_fd);
                let mut buf = [0u8; 2048];
                loop {
                    let mut pfds = [
                        libc::pollfd {
                            fd: raw_fd,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: wake_raw,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    let pr = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
                    if pr < 0 {
                        let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                        if err != libc::EINTR {
                            thread::sleep(Duration::from_millis(100));
                        }
                        continue;
                    }
                    if (pfds[1].revents & libc::POLLIN) != 0 {
                        let mut val: u64 = 0;
                        let _ = unsafe {
                            libc::read(
                                wake_raw,
                                &mut val as *mut u64 as *mut libc::c_void,
                                std::mem::size_of::<u64>(),
                            )
                        };
                        state.apply_nas_policy_on_fd(slot, raw_fd);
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
                    if hdr.flags != 0x04 {
                        continue;
                    }
                    match hdr.msg_id {
                        nas::MSG_GET_SERVING_SYSTEM | nas::IND_SYSTEM_INFO => {
                            let ind = state.slots[slot].lock().unwrap().network_ind.clone();
                            if let Some(cb) = ind {
                                let _ = cb.networkStateChanged(RadioIndicationType::UNSOLICITED);
                            }
                        }
                        nas::IND_SIGNAL_INFO => {
                            if let Ok(r) = TlvReader::from_packet(pkt) {
                                let sig = nas::parse_signal_tlvs(&r);
                                let ind = state.slots[slot].lock().unwrap().network_ind.clone();
                                if let Some(cb) = ind {
                                    let _ = cb.currentSignalStrength(
                                        RadioIndicationType::UNSOLICITED,
                                        &crate::hal::network::to_aidl_signal_strength(&sig),
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
            })
            .expect("spawn qmi-nas-ind");
    }

    fn spawn_uim_reactor(state: Arc<Self>) {
        let Ok(fd) = open_qrtr_socket() else {
            return;
        };
        let tlvs = uim::build_event_reg_tlvs();
        let _ = state.qrtr.send_on_fd(
            fd.as_raw_fd(),
            ServiceId::Uim,
            uim::MSG_EVENT_REG,
            &tlvs,
        );

        thread::Builder::new()
            .name("qmi-uim-ind".into())
            .spawn(move || {
                let mut buf = [0u8; 2048];
                loop {
                    let n = unsafe {
                        libc::recv(
                            fd.as_raw_fd(),
                            buf.as_mut_ptr() as *mut libc::c_void,
                            buf.len(),
                            0,
                        )
                    };
                    if n < 7 {
                        if n < 0 {
                            thread::sleep(Duration::from_millis(100));
                        }
                        continue;
                    }
                    let pkt = &buf[..n as usize];
                    let Ok(hdr) = QmiHeader::parse(pkt) else {
                        continue;
                    };
                    if hdr.flags == 0x04 && hdr.msg_id == uim::IND_STATUS_CHANGE {
                        info!("QMI UIM: card/slot status changed indication");
                        state.notify_sim_status_changed();
                    }
                }
            })
            .expect("spawn qmi-uim-ind");
    }

    fn spawn_wms_reactor(state: Arc<Self>, slot: usize) {
        let Ok(fd) = open_qrtr_socket() else {
            return;
        };
        if let Err(e) = state.qrtr.bind_sub_u8_on_fd(
            fd.as_raw_fd(),
            ServiceId::Wms,
            wms::MSG_BIND_SUBSCRIPTION,
            slot,
        ) {
            warn!("QMI WMS bind_subscription(slot={slot}) failed: {e:?}");
        }
        let tlvs = wms::build_set_event_report_tlvs();
        let _ = state.qrtr.send_on_fd(
            fd.as_raw_fd(),
            ServiceId::Wms,
            wms::MSG_SET_EVENT_REPORT,
            &tlvs,
        );

        thread::Builder::new()
            .name(format!("qmi-wms-ind-{slot}"))
            .spawn(move || {
                let mut buf = [0u8; 2048];
                loop {
                    let n = unsafe {
                        libc::recv(
                            fd.as_raw_fd(),
                            buf.as_mut_ptr() as *mut libc::c_void,
                            buf.len(),
                            0,
                        )
                    };
                    if n < 7 {
                        if n < 0 {
                            thread::sleep(Duration::from_millis(100));
                        }
                        continue;
                    }
                    let pkt = &buf[..n as usize];
                    let Ok(hdr) = QmiHeader::parse(pkt) else {
                        continue;
                    };
                    if hdr.flags == 0x04 && hdr.msg_id == wms::IND_EVENT_REPORT {
                        if let Ok(r) = TlvReader::from_packet(pkt) {
                            if let Some(mt) = wms::parse_mt_sms_ind(&r) {
                                let ind = {
                                    let mut s = state.slots[slot].lock().unwrap();
                                    s.last_mt_sms_txn = if mt.need_ack { Some(mt.txn_id) } else { None };
                                    s.messaging_ind.clone()
                                };
                                if let Some(cb) = ind {
                                    let _ = cb.newSms(RadioIndicationType::UNSOLICITED, &mt.pdu);
                                }
                            }
                        }
                    }
                }
            })
            .expect("spawn qmi-wms-ind");
    }

    fn spawn_voice_reactor(state: Arc<Self>, slot: usize) {
        let Ok(fd) = open_qrtr_socket() else {
            return;
        };
        if let Err(e) = state.qrtr.bind_sub_u8_on_fd(
            fd.as_raw_fd(),
            ServiceId::Voice,
            voice::MSG_BIND_SUBSCRIPTION,
            slot,
        ) {
            warn!("QMI VOICE bind_subscription(slot={slot}) failed: {e:?}");
        }
        let tlvs = voice::build_indication_register_tlvs();
        let _ = state.qrtr.send_on_fd(
            fd.as_raw_fd(),
            ServiceId::Voice,
            voice::MSG_INDICATION_REGISTER,
            &tlvs,
        );

        thread::Builder::new()
            .name(format!("qmi-voice-ind-{slot}"))
            .spawn(move || {
                let mut buf = [0u8; 1024];
                loop {
                    let n = unsafe {
                        libc::recv(
                            fd.as_raw_fd(),
                            buf.as_mut_ptr() as *mut libc::c_void,
                            buf.len(),
                            0,
                        )
                    };
                    if n < 7 {
                        if n < 0 {
                            thread::sleep(Duration::from_millis(100));
                        }
                        continue;
                    }
                    let pkt = &buf[..n as usize];
                    let Ok(hdr) = QmiHeader::parse(pkt) else {
                        continue;
                    };
                    if hdr.flags == 0x04 && hdr.msg_id == voice::IND_ALL_CALL_STATUS {
                        let ind = state.slots[slot].lock().unwrap().voice_ind.clone();
                        if let Some(cb) = ind {
                            let _ = cb.callStateChanged(RadioIndicationType::UNSOLICITED);
                        }
                    }
                }
            })
            .expect("spawn qmi-voice-ind");
    }
}
