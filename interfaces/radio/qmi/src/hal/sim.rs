//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! `android.hardware.radio.sim.IRadioSim` (AIDL v5) — QMI UIM.

use std::sync::{Arc, Mutex};

use android_hardware_radio::aidl::android::hardware::radio::{
    RadioError::RadioError, RadioIndicationType::RadioIndicationType,
};
use android_hardware_radio_config::aidl::android::hardware::radio::config::SlotPortMapping::SlotPortMapping;
use android_hardware_radio_modem::aidl::android::hardware::radio::modem::RadioState::RadioState;
use android_hardware_radio_sim::aidl::android::hardware::radio::sim::{
    AppStatus::{self as AppStatusConst, AppStatus},
    CardPowerState::CardPowerState,
    CardStatus::{self as CardStatusConst, CardStatus},
    CarrierRestrictions::CarrierRestrictions, CdmaSubscriptionSource::CdmaSubscriptionSource,
    IccIo::IccIo, IccIoResult::IccIoResult, ImsiEncryptionInfo::ImsiEncryptionInfo,
    IRadioSim::IRadioSim, IRadioSimIndication::IRadioSimIndication,
    IRadioSimResponse::IRadioSimResponse, PersoSubstate::PersoSubstate,
    PhonebookCapacity::PhonebookCapacity, PhonebookRecordInfo::PhonebookRecordInfo,
    PinState::PinState, SelectUiccSub::SelectUiccSub, SessionInfo::SessionInfo,
    SimApdu::SimApdu, SimLockMultiSimPolicy::SimLockMultiSimPolicy,
};
use binder::{Interface, Result as BinderResult, Strong};

use crate::hal::{qmi_to_radio_err, resp_err, resp_ok};
use crate::qmi::{hex_decode, hex_encode, uim};
use crate::state::ModemState;

pub struct RadioSimHal {
    slot: usize,
    state: Arc<ModemState>,
    resp: Mutex<Option<Strong<dyn IRadioSimResponse>>>,
}

impl RadioSimHal {
    pub fn new(slot: usize, state: Arc<ModemState>) -> Self {
        Self {
            slot,
            state,
            resp: Mutex::new(None),
        }
    }

    fn response(&self) -> Option<Strong<dyn IRadioSimResponse>> {
        self.resp.lock().unwrap().clone()
    }

    fn session_type(&self) -> u8 {
        if self.slot == 0 { 0x00 } else { 0x02 }
    }

    fn non_provisioning_session_type(&self) -> u8 {
        if self.slot == 0 { 0x04 } else { 0x05 }
    }

    fn pin_state_from_qmi(st: u8) -> PinState {
        match st {
            1 => PinState::ENABLED_NOT_VERIFIED,
            2 => PinState::ENABLED_VERIFIED,
            3 => PinState::DISABLED,
            4 => PinState::ENABLED_BLOCKED,
            5 => PinState::ENABLED_PERM_BLOCKED,
            _ => PinState::UNKNOWN,
        }
    }
}

impl Interface for RadioSimHal {}

impl IRadioSim for RadioSimHal {
    fn setResponseFunctions(
        &self,
        radio_sim_response: &Strong<dyn IRadioSimResponse>,
        radio_sim_indication: &Strong<dyn IRadioSimIndication>,
    ) -> BinderResult<()> {
        *self.resp.lock().unwrap() = Some(radio_sim_response.clone());
        let is_on = {
            let mut s = self.state.slots[self.slot].lock().unwrap();
            s.sim_ind = Some(radio_sim_indication.clone());
            s.radio_state == RadioState::ON
        };
        if is_on {
            let _ = radio_sim_indication.simStatusChanged(RadioIndicationType::UNSOLICITED);
        }
        Ok(())
    }

    fn getIccCardStatus(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        let slots = uim::get_slots_status(&self.state.qrtr).unwrap_or_default();
        let iccid = slots
            .get(self.slot)
            .map(|s| s.iccid.clone())
            .unwrap_or_default();

        match uim::get_card_status(&self.state.qrtr, self.slot) {
            Ok(cs) => {
                let apps: Vec<AppStatus> = cs
                    .apps
                    .iter()
                    .map(|a| AppStatus {
                        appType: match a.app_type {
                            1 => AppStatusConst::APP_TYPE_SIM,
                            2 => AppStatusConst::APP_TYPE_USIM,
                            3 => AppStatusConst::APP_TYPE_RUIM,
                            4 => AppStatusConst::APP_TYPE_CSIM,
                            5 => AppStatusConst::APP_TYPE_ISIM,
                            _ => AppStatusConst::APP_TYPE_UNKNOWN,
                        },
                        appState: match a.app_state {
                            1 if a.app_type == 5 => AppStatusConst::APP_STATE_READY, // ISIM on SDX55
                            1 => AppStatusConst::APP_STATE_DETECTED,
                            2 => AppStatusConst::APP_STATE_PIN,
                            3 => AppStatusConst::APP_STATE_PUK,
                            4 => AppStatusConst::APP_STATE_SUBSCRIPTION_PERSO,
                            7 => AppStatusConst::APP_STATE_READY,
                            _ => AppStatusConst::APP_STATE_UNKNOWN,
                        },
                        persoSubstate: PersoSubstate::UNKNOWN,
                        aidPtr: hex_encode(&a.aid),
                        appLabelPtr: String::new(),
                        pin1Replaced: false,
                        pin1: Self::pin_state_from_qmi(a.pin1_state),
                        pin2: Self::pin_state_from_qmi(a.pin2_state),
                    })
                    .collect();

                let gsm_idx = cs.gw_primary_app.map(|i| i as i32).unwrap_or(-1);
                let ims_idx = cs
                    .apps
                    .iter()
                    .position(|a| a.app_type == 5)
                    .map(|i| i as i32)
                    .unwrap_or(-1);

                let status = CardStatus {
                    cardState: if cs.card_state == 1 {
                        CardStatusConst::STATE_PRESENT
                    } else {
                        CardStatusConst::STATE_ABSENT
                    },
                    universalPinState: PinState::UNKNOWN,
                    gsmUmtsSubscriptionAppIndex: gsm_idx,
                    cdmaSubscriptionAppIndex: -1,
                    imsSubscriptionAppIndex: ims_idx,
                    applications: apps,
                    atr: String::new(),
                    iccid: iccid.clone(),
                    eid: String::new(),
                    slotMap: SlotPortMapping {
                        physicalSlotId: self.slot as i32,
                        portId: 0,
                    },
                    supportedMepMode: Default::default(),
                };
                let _ = cb.getIccCardStatusResponse(&resp_ok(serial), &status);
            }
            Err(e) => {
                let _ = cb.getIccCardStatusResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &CardStatus::default(),
                );
            }
        }
        Ok(())
    }

    fn getImsiForApp(&self, serial: i32, _aid: &str) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        match uim::get_imsi(&self.state.qrtr, self.session_type()) {
            Ok(imsi) => {
                let _ = cb.getImsiForAppResponse(&resp_ok(serial), &imsi);
            }
            Err(e) => {
                let _ = cb.getImsiForAppResponse(&resp_err(serial, qmi_to_radio_err(&e)), "");
            }
        }
        Ok(())
    }

    fn iccIoForApp(&self, serial: i32, icc_io: &IccIo) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        let is_isim = icc_io.aid.to_ascii_uppercase().starts_with("A0000000871004")
            || matches!(icc_io.fileId, 0x6F02 | 0x6F03 | 0x6F04 | 0x6F09);
        let session_type = if is_isim {
            self.non_provisioning_session_type()
        } else {
            self.session_type()
        };
        let aid_bytes = if is_isim {
            hex_decode(&icc_io.aid).unwrap_or_else(|| {
                vec![0xA0, 0x00, 0x00, 0x00, 0x87, 0x10, 0x04, 0xFF, 0xFF, 0xFF, 0xFF, 0x89]
            })
        } else {
            Vec::new()
        };
        match uim::sim_io_with_aid(
            &self.state.qrtr,
            session_type,
            &aid_bytes,
            icc_io.command,
            icc_io.fileId as u16,
            &icc_io.path,
            icc_io.p1 as u16,
            icc_io.p2 as u16,
            icc_io.p3 as u16,
            &icc_io.data,
        ) {
            Ok(res) => {
                let bytes = if icc_io.command == 192 && res.data.first() == Some(&0x62) {
                    convert_usim_fcp_to_sim(&res.data).unwrap_or(res.data)
                } else {
                    res.data
                };
                let out = IccIoResult {
                    sw1: res.sw1 as i32,
                    sw2: res.sw2 as i32,
                    simResponse: hex_encode(&bytes),
                };
                let _ = cb.iccIoForAppResponse(&resp_ok(serial), &out);
            }
            Err(e) => {
                let _ = cb.iccIoForAppResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &IccIoResult::default(),
                );
            }
        }
        Ok(())
    }

    fn iccOpenLogicalChannel(&self, serial: i32, aid: &str, p2: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        let aid_bytes = hex_decode(aid).unwrap_or_default();
        let p2_opt = if p2 >= 0 { Some(p2 as u8) } else { None };
        match uim::open_logical_channel(
            &self.state.qrtr,
            (self.slot + 1) as u8,
            &aid_bytes,
            p2_opt,
        ) {
            Ok((ch, sel)) => {
                let _ = cb.iccOpenLogicalChannelResponse(&resp_ok(serial), ch as i32, &sel);
            }
            Err(e) => {
                let _ = cb.iccOpenLogicalChannelResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    0,
                    &[],
                );
            }
        }
        Ok(())
    }

    fn iccCloseLogicalChannel(&self, serial: i32, channel_id: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match uim::close_logical_channel(
                &self.state.qrtr,
                (self.slot + 1) as u8,
                channel_id as u8,
            ) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.iccCloseLogicalChannelResponse(&info);
        }
        Ok(())
    }

    fn iccCloseLogicalChannelWithSessionInfo(
        &self,
        serial: i32,
        session_info: &SessionInfo,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match uim::close_logical_channel(
                &self.state.qrtr,
                (self.slot + 1) as u8,
                session_info.sessionId as u8,
            ) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.iccCloseLogicalChannelWithSessionInfoResponse(&info);
        }
        Ok(())
    }

    fn iccTransmitApduLogicalChannel(&self, serial: i32, msg: &SimApdu) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        let mut apdu = vec![msg.cla as u8, msg.instruction as u8, msg.p1 as u8, msg.p2 as u8];
        if msg.p3 >= 0 {
            apdu.push(msg.p3 as u8);
        }
        if let Some(d) = hex_decode(&msg.data) {
            apdu.extend_from_slice(&d);
        }
        match uim::send_apdu(
            &self.state.qrtr,
            (self.slot + 1) as u8,
            msg.sessionId as u8,
            &apdu,
        ) {
            Ok(raw) if raw.len() >= 2 => {
                let sw1 = raw[raw.len() - 2] as i32;
                let sw2 = raw[raw.len() - 1] as i32;
                let out = IccIoResult {
                    sw1,
                    sw2,
                    simResponse: hex_encode(&raw[..raw.len() - 2]),
                };
                let _ = cb.iccTransmitApduLogicalChannelResponse(&resp_ok(serial), &out);
            }
            Ok(_) => {
                let _ = cb.iccTransmitApduLogicalChannelResponse(
                    &resp_err(serial, RadioError::INTERNAL_ERR),
                    &IccIoResult::default(),
                );
            }
            Err(e) => {
                let _ = cb.iccTransmitApduLogicalChannelResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &IccIoResult::default(),
                );
            }
        }
        Ok(())
    }

    fn iccTransmitApduBasicChannel(&self, serial: i32, msg: &SimApdu) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        let mut apdu = vec![msg.cla as u8, msg.instruction as u8, msg.p1 as u8, msg.p2 as u8];
        if msg.p3 >= 0 {
            apdu.push(msg.p3 as u8);
        }
        if let Some(d) = hex_decode(&msg.data) {
            apdu.extend_from_slice(&d);
        }
        match uim::send_apdu(&self.state.qrtr, (self.slot + 1) as u8, 0, &apdu) {
            Ok(raw) if raw.len() >= 2 => {
                let out = IccIoResult {
                    sw1: raw[raw.len() - 2] as i32,
                    sw2: raw[raw.len() - 1] as i32,
                    simResponse: hex_encode(&raw[..raw.len() - 2]),
                };
                let _ = cb.iccTransmitApduBasicChannelResponse(&resp_ok(serial), &out);
            }
            Ok(_) => {
                let _ = cb.iccTransmitApduBasicChannelResponse(
                    &resp_err(serial, RadioError::INTERNAL_ERR),
                    &IccIoResult::default(),
                );
            }
            Err(e) => {
                let _ = cb.iccTransmitApduBasicChannelResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &IccIoResult::default(),
                );
            }
        }
        Ok(())
    }

    fn requestIccSimAuthentication(
        &self,
        serial: i32,
        auth_context: i32,
        auth_data: &str,
        aid: &str,
    ) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        let aid_bytes = hex_decode(aid).unwrap_or_default();
        // auth_data is base64 from Telephony; decode standard base64.
        let data = decode_base64(auth_data);
        let qmi_ctx = match auth_context {
            128 => 0x00, // EAP-SIM / GSM
            129 => 0x03, // EAP-AKA / 3G
            _ => 0x03,
        };
        let sess_type = if aid_bytes.is_empty() {
            self.session_type()
        } else {
            self.non_provisioning_session_type()
        };
        match uim::authenticate(&self.state.qrtr, sess_type, &aid_bytes, qmi_ctx, &data) {
            Ok(res) => {
                let out = IccIoResult {
                    sw1: res.sw1 as i32,
                    sw2: res.sw2 as i32,
                    simResponse: encode_base64(&res.data),
                };
                let _ = cb.requestIccSimAuthenticationResponse(&resp_ok(serial), &out);
            }
            Err(e) => {
                let _ = cb.requestIccSimAuthenticationResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &IccIoResult::default(),
                );
            }
        }
        Ok(())
    }

    fn supplyIccPinForApp(&self, serial: i32, pin: &str, _aid: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            match uim::pin_operation(
                &self.state.qrtr,
                self.session_type(),
                uim::PIN_OP_VERIFY,
                1,
                None,
                pin,
                None,
            ) {
                Ok(()) => {
                    let _ = cb.supplyIccPinForAppResponse(&resp_ok(serial), -1);
                }
                Err((_, retries)) => {
                    let _ = cb.supplyIccPinForAppResponse(
                        &resp_err(serial, RadioError::PASSWORD_INCORRECT),
                        retries,
                    );
                }
            }
        }
        Ok(())
    }

    fn supplyIccPin2ForApp(&self, serial: i32, pin2: &str, _aid: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            match uim::pin_operation(
                &self.state.qrtr,
                self.session_type(),
                uim::PIN_OP_VERIFY,
                2,
                None,
                pin2,
                None,
            ) {
                Ok(()) => {
                    let _ = cb.supplyIccPin2ForAppResponse(&resp_ok(serial), -1);
                }
                Err((_, retries)) => {
                    let _ = cb.supplyIccPin2ForAppResponse(
                        &resp_err(serial, RadioError::PASSWORD_INCORRECT),
                        retries,
                    );
                }
            }
        }
        Ok(())
    }

    fn supplyIccPukForApp(
        &self,
        serial: i32,
        puk: &str,
        pin: &str,
        _aid: &str,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            match uim::pin_operation(
                &self.state.qrtr,
                self.session_type(),
                uim::PIN_OP_UNBLOCK,
                1,
                None,
                puk,
                Some(pin),
            ) {
                Ok(()) => {
                    let _ = cb.supplyIccPukForAppResponse(&resp_ok(serial), -1);
                }
                Err((_, retries)) => {
                    let _ = cb.supplyIccPukForAppResponse(
                        &resp_err(serial, RadioError::PASSWORD_INCORRECT),
                        retries,
                    );
                }
            }
        }
        Ok(())
    }

    fn supplyIccPuk2ForApp(
        &self,
        serial: i32,
        puk2: &str,
        pin2: &str,
        _aid: &str,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            match uim::pin_operation(
                &self.state.qrtr,
                self.session_type(),
                uim::PIN_OP_UNBLOCK,
                2,
                None,
                puk2,
                Some(pin2),
            ) {
                Ok(()) => {
                    let _ = cb.supplyIccPuk2ForAppResponse(&resp_ok(serial), -1);
                }
                Err((_, retries)) => {
                    let _ = cb.supplyIccPuk2ForAppResponse(
                        &resp_err(serial, RadioError::PASSWORD_INCORRECT),
                        retries,
                    );
                }
            }
        }
        Ok(())
    }

    fn changeIccPinForApp(
        &self,
        serial: i32,
        old_pin: &str,
        new_pin: &str,
        _aid: &str,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            match uim::pin_operation(
                &self.state.qrtr,
                self.session_type(),
                uim::PIN_OP_CHANGE,
                1,
                None,
                old_pin,
                Some(new_pin),
            ) {
                Ok(()) => {
                    let _ = cb.changeIccPinForAppResponse(&resp_ok(serial), -1);
                }
                Err((_, retries)) => {
                    let _ = cb.changeIccPinForAppResponse(
                        &resp_err(serial, RadioError::PASSWORD_INCORRECT),
                        retries,
                    );
                }
            }
        }
        Ok(())
    }

    fn changeIccPin2ForApp(
        &self,
        serial: i32,
        old_pin2: &str,
        new_pin2: &str,
        _aid: &str,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            match uim::pin_operation(
                &self.state.qrtr,
                self.session_type(),
                uim::PIN_OP_CHANGE,
                2,
                None,
                old_pin2,
                Some(new_pin2),
            ) {
                Ok(()) => {
                    let _ = cb.changeIccPin2ForAppResponse(&resp_ok(serial), -1);
                }
                Err((_, retries)) => {
                    let _ = cb.changeIccPin2ForAppResponse(
                        &resp_err(serial, RadioError::PASSWORD_INCORRECT),
                        retries,
                    );
                }
            }
        }
        Ok(())
    }

    fn getFacilityLockForApp(
        &self,
        serial: i32,
        facility: &str,
        _password: &str,
        _service_class: i32,
        _app_id: &str,
    ) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if facility == "SC" {
            if let Ok(cs) = uim::get_card_status(&self.state.qrtr, self.slot) {
                let locked = cs
                    .gw_primary_app
                    .and_then(|i| cs.apps.get(i))
                    .map(|a| matches!(a.pin1_state, 1 | 2 | 4 | 5))
                    .unwrap_or(false);
                let _ = cb.getFacilityLockForAppResponse(&resp_ok(serial), i32::from(locked));
                return Ok(());
            }
        }
        let _ = cb.getFacilityLockForAppResponse(&resp_ok(serial), 0);
        Ok(())
    }

    fn setFacilityLockForApp(
        &self,
        serial: i32,
        facility: &str,
        lock_state: bool,
        password: &str,
        _service_class: i32,
        _app_id: &str,
    ) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if facility == "SC" {
            match uim::pin_operation(
                &self.state.qrtr,
                self.session_type(),
                uim::PIN_OP_SET_PROTECTION,
                1,
                Some(lock_state),
                password,
                None,
            ) {
                Ok(()) => {
                    let _ = cb.setFacilityLockForAppResponse(&resp_ok(serial), -1);
                }
                Err((_, retries)) => {
                    let _ = cb.setFacilityLockForAppResponse(
                        &resp_err(serial, RadioError::PASSWORD_INCORRECT),
                        retries,
                    );
                }
            }
            return Ok(());
        }
        let _ = cb.setFacilityLockForAppResponse(
            &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
            -1,
        );
        Ok(())
    }

    fn areUiccApplicationsEnabled(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.areUiccApplicationsEnabledResponse(&resp_ok(serial), true);
        }
        Ok(())
    }

    fn enableUiccApplications(&self, serial: i32, _enable: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.enableUiccApplicationsResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getAllowedCarriers(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getAllowedCarriersResponse(
                &resp_ok(serial),
                &CarrierRestrictions::default(),
                SimLockMultiSimPolicy::NO_MULTISIM_POLICY,
            );
        }
        Ok(())
    }

    fn setAllowedCarriers(
        &self,
        serial: i32,
        _carriers: &CarrierRestrictions,
        _policy: SimLockMultiSimPolicy,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setAllowedCarriersResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getCdmaSubscription(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getCdmaSubscriptionResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                "",
                "",
                "",
                "",
                "",
            );
        }
        Ok(())
    }

    fn getCdmaSubscriptionSource(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getCdmaSubscriptionSourceResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                CdmaSubscriptionSource::RUIM_SIM,
            );
        }
        Ok(())
    }

    fn setCdmaSubscriptionSource(
        &self,
        serial: i32,
        _sub: CdmaSubscriptionSource,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCdmaSubscriptionSourceResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getSimPhonebookCapacity(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getSimPhonebookCapacityResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                &PhonebookCapacity::default(),
            );
        }
        Ok(())
    }

    fn getSimPhonebookRecords(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getSimPhonebookRecordsResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
            );
        }
        Ok(())
    }

    fn updateSimPhonebookRecords(
        &self,
        serial: i32,
        _info: &PhonebookRecordInfo,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.updateSimPhonebookRecordsResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                0,
            );
        }
        Ok(())
    }

    fn reportStkServiceIsRunning(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.reportStkServiceIsRunningResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn sendEnvelope(&self, serial: i32, _contents: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.sendEnvelopeResponse(&resp_ok(serial), "");
        }
        Ok(())
    }

    fn sendEnvelopeWithStatus(&self, serial: i32, _contents: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.sendEnvelopeWithStatusResponse(&resp_ok(serial), &IccIoResult::default());
        }
        Ok(())
    }

    fn sendTerminalResponseToSim(&self, serial: i32, _contents: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.sendTerminalResponseToSimResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setCarrierInfoForImsiEncryption(
        &self,
        serial: i32,
        _info: &ImsiEncryptionInfo,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCarrierInfoForImsiEncryptionResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setSimCardPower(&self, serial: i32, _power_up: CardPowerState) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSimCardPowerResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setUiccSubscription(&self, serial: i32, _sub: &SelectUiccSub) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setUiccSubscriptionResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn supplySimDepersonalization(
        &self,
        serial: i32,
        perso_type: PersoSubstate,
        _control_key: &str,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.supplySimDepersonalizationResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                perso_type,
                -1,
            );
        }
        Ok(())
    }

    fn responseAcknowledgement(&self) -> BinderResult<()> {
        Ok(())
    }
}

/// Converts a 3G USIM FCP template (tag 0x62) into the 15-byte 2G SIM
/// GET RESPONSE format expected by Android `IccFileHandler`.
fn convert_usim_fcp_to_sim(fcp: &[u8]) -> Option<Vec<u8>> {
    if fcp.len() < 4 || fcp[0] != 0x62 {
        return None;
    }
    let total = (2 + fcp[1] as usize).min(fcp.len());
    let mut pos = 2usize;
    let mut file_size = 0u16;
    let mut file_id = 0u16;
    let mut ef_type = 0u8; // 0=transparent, 1=linear fixed, 3=cyclic
    let mut rec_len = 0u8;

    while pos + 2 <= total {
        let tag = fcp[pos];
        let len = fcp[pos + 1] as usize;
        pos += 2;
        if pos + len > total {
            break;
        }
        let v = &fcp[pos..pos + len];
        match tag {
            0x80 if len >= 2 => file_size = u16::from_be_bytes([v[0], v[1]]),
            0x82 if len >= 1 => {
                let desc = v[0] & 0x07;
                ef_type = match desc {
                    1 => 0, // transparent
                    2 => 1, // linear fixed
                    6 => 3, // cyclic
                    _ => 0,
                };
                if len >= 4 {
                    rec_len = v[3];
                }
            }
            0x83 if len >= 2 => file_id = u16::from_be_bytes([v[0], v[1]]),
            _ => {}
        }
        pos += len;
    }

    let mut sim = vec![0u8; 15];
    sim[2] = (file_size >> 8) as u8;
    sim[3] = (file_size & 0xFF) as u8;
    sim[4] = (file_id >> 8) as u8;
    sim[5] = (file_id & 0xFF) as u8;
    sim[6] = 0x04; // EF
    sim[12] = 0x02; // length of following data
    sim[13] = ef_type;
    sim[14] = rec_len;
    Some(sim)
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn decode_base64(input: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 2 {
            break;
        }
        let a = match val(chunk[0]) { Some(v) => v, None => break };
        let b = match val(chunk[1]) { Some(v) => v, None => break };
        out.push(((a << 2) | (b >> 4)) as u8);
        if chunk.len() > 2 && chunk[2] != b'=' {
            if let Some(c) = val(chunk[2]) {
                out.push((((b & 0xF) << 4) | (c >> 2)) as u8);
                if chunk.len() > 3 && chunk[3] != b'=' {
                    if let Some(d) = val(chunk[3]) {
                        out.push((((c & 0x3) << 6) | d) as u8);
                    }
                }
            }
        }
    }
    out
}
