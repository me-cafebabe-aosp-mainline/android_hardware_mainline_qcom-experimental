//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! `android.hardware.radio.data.IRadioData` (AIDL v5) — in-process QMI WDA/WDS + RMNET.

use std::sync::{Arc, Mutex};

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
use log::warn;

use crate::hal::{qmi_to_radio_err, resp_err, resp_ok};
use crate::netlink;
use crate::qmi::wds;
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
        if self.slot != 0 {
            let _ = cb.setupDataCallResponse(
                &resp_err(serial, RadioError::RADIO_NOT_AVAILABLE),
                &SetupDataCallResult::default(),
            );
            return Ok(());
        }

        let Some(parent) = self.state.ensure_parent_and_wda() else {
            warn!("No RMNET parent interface found for setupDataCall");
            let _ = cb.setupDataCallResponse(
                &resp_err(serial, RadioError::INTERNAL_ERR),
                &SetupDataCallResult::default(),
            );
            return Ok(());
        };

        let (cid, mux_id, ifname) = {
            let mut s = self.state.slots[0].lock().unwrap();
            let cid = s.next_cid;
            s.next_cid = if cid >= 8 { 1 } else { cid + 1 };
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

        let ip_family = match data_profile_info.protocol {
            PdpProtocolType::IP => 4,
            _ => 6, // Prefer IPv6 (with fallback to IPv4 if needed)
        };

        let sess = match wds::start_pdn(
            &self.state.qrtr,
            &parent,
            mux_id,
            ifname.clone(),
            &data_profile_info.apn,
            ip_family,
        ) {
            Ok(sess) => sess,
            Err(_) if ip_family == 6 => {
                match wds::start_pdn(
                    &self.state.qrtr,
                    &parent,
                    mux_id,
                    ifname.clone(),
                    &data_profile_info.apn,
                    4,
                ) {
                    Ok(sess) => sess,
                    Err(e) => {
                        warn!(
                            "QMI WDS start_pdn failed for apn='{}' mux={}: {:?}",
                            data_profile_info.apn, mux_id, e
                        );
                        let _ = netlink::delete_link(&ifname);
                        let _ = cb.setupDataCallResponse(
                            &resp_err(serial, qmi_to_radio_err(&e)),
                            &SetupDataCallResult::default(),
                        );
                        return Ok(());
                    }
                }
            }
            Err(e) => {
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

        let res = Self::build_call_result(cid, &sess);
        self.state.slots[0]
            .lock()
            .unwrap()
            .wds_sessions
            .insert(cid, sess);
        let _ = cb.setupDataCallResponse(&resp_ok(serial), &res);
        self.notify_call_list_changed();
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
