//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! `android.hardware.radio.voice.IRadioVoice` (AIDL v5) — QMI VOICE.

use std::sync::{Arc, Mutex};

use android_hardware_radio::aidl::android::hardware::radio::RadioError::RadioError;
use android_hardware_radio_voice::aidl::android::hardware::radio::voice::{
    Call::{self as CallConst, Call},
    CallForwardInfo::CallForwardInfo, ClipStatus::ClipStatus, Dial::Dial,
    EmergencyCallRouting::EmergencyCallRouting, IRadioVoice::IRadioVoice,
    IRadioVoiceIndication::IRadioVoiceIndication, IRadioVoiceResponse::IRadioVoiceResponse,
    LastCallFailCauseInfo::LastCallFailCauseInfo, TtyMode::TtyMode,
};
use binder::{Interface, Result as BinderResult, Strong};

use crate::hal::{qmi_to_radio_err, resp_err, resp_ok};
use crate::qmi::voice;
use crate::state::ModemState;

pub struct RadioVoiceHal {
    slot: usize,
    state: Arc<ModemState>,
    resp: Mutex<Option<Strong<dyn IRadioVoiceResponse>>>,
}

impl RadioVoiceHal {
    pub fn new(slot: usize, state: Arc<ModemState>) -> Self {
        Self {
            slot,
            state,
            resp: Mutex::new(None),
        }
    }

    fn response(&self) -> Option<Strong<dyn IRadioVoiceResponse>> {
        self.resp.lock().unwrap().clone()
    }
}

impl Interface for RadioVoiceHal {}

impl IRadioVoice for RadioVoiceHal {
    fn setResponseFunctions(
        &self,
        radio_voice_response: &Strong<dyn IRadioVoiceResponse>,
        radio_voice_indication: &Strong<dyn IRadioVoiceIndication>,
    ) -> BinderResult<()> {
        *self.resp.lock().unwrap() = Some(radio_voice_response.clone());
        self.state.slots[self.slot].lock().unwrap().voice_ind = Some(radio_voice_indication.clone());
        Ok(())
    }

    fn getCurrentCalls(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        match voice::get_all_call_info(&self.state.qrtr, self.slot) {
            Ok(list) => {
                let calls: Vec<Call> = list
                    .into_iter()
                    .map(|c| Call {
                        state: match c.state {
                            1 | 4 => CallConst::STATE_DIALING,
                            2 | 10 => CallConst::STATE_INCOMING,
                            3 => CallConst::STATE_ACTIVE,
                            5 => CallConst::STATE_ALERTING,
                            6 => CallConst::STATE_HOLDING,
                            7 => CallConst::STATE_WAITING,
                            _ => CallConst::STATE_DIALING,
                        },
                        index: c.id as i32,
                        toa: if c.number.starts_with('+') { 145 } else { 129 },
                        isMpty: c.is_mpty,
                        isMT: c.is_mt,
                        als: c.als as i8,
                        isVoice: true,
                        isVoicePrivacy: false,
                        number: c.number,
                        numberPresentation: c.presentation as i32,
                        name: String::new(),
                        namePresentation: CallConst::PRESENTATION_UNKNOWN,
                        uusInfo: vec![],
                        audioQuality: Default::default(),
                        forwardedNumber: String::new(),
                    })
                    .collect();
                let _ = cb.getCurrentCallsResponse(&resp_ok(serial), &calls);
            }
            Err(e) => {
                let _ = cb.getCurrentCallsResponse(&resp_err(serial, qmi_to_radio_err(&e)), &[]);
            }
        }
        Ok(())
    }

    fn dial(&self, serial: i32, dial_info: &Dial) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            match voice::dial_call(&self.state.qrtr, self.slot, &dial_info.address) {
                Ok(()) => {
                    let _ = cb.dialResponse(&resp_ok(serial));
                }
                Err(e) => {
                    let _ = cb.dialResponse(&resp_err(serial, qmi_to_radio_err(&e)));
                }
            }
        }
        Ok(())
    }

    fn emergencyDial(
        &self,
        serial: i32,
        dial_info: &Dial,
        _categories: i32,
        _urns: &[String],
        _routing: EmergencyCallRouting,
        _has_known_user_intent_emergency: bool,
        _is_testing: bool,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            match voice::dial_call(&self.state.qrtr, self.slot, &dial_info.address) {
                Ok(()) => {
                    let _ = cb.emergencyDialResponse(&resp_ok(serial));
                }
                Err(e) => {
                    let _ = cb.emergencyDialResponse(&resp_err(serial, qmi_to_radio_err(&e)));
                }
            }
        }
        Ok(())
    }

    fn hangup(&self, serial: i32, gsm_index: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match voice::end_call(&self.state.qrtr, self.slot, gsm_index as u8) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.hangupConnectionResponse(&info);
        }
        Ok(())
    }

    fn acceptCall(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match voice::answer_call(&self.state.qrtr, self.slot, 0) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.acceptCallResponse(&info);
        }
        Ok(())
    }

    fn rejectCall(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match voice::manage_calls(&self.state.qrtr, self.slot, 1, 0) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.rejectCallResponse(&info);
        }
        Ok(())
    }

    fn hangupWaitingOrBackground(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match voice::manage_calls(&self.state.qrtr, self.slot, 1, 0) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.hangupWaitingOrBackgroundResponse(&info);
        }
        Ok(())
    }

    fn hangupForegroundResumeBackground(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match voice::manage_calls(&self.state.qrtr, self.slot, 2, 0) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.hangupForegroundResumeBackgroundResponse(&info);
        }
        Ok(())
    }

    fn switchWaitingOrHoldingAndActive(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match voice::manage_calls(&self.state.qrtr, self.slot, 3, 0) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.switchWaitingOrHoldingAndActiveResponse(&info);
        }
        Ok(())
    }

    fn conference(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match voice::manage_calls(&self.state.qrtr, self.slot, 5, 0) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.conferenceResponse(&info);
        }
        Ok(())
    }

    fn separateConnection(&self, serial: i32, gsm_index: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match voice::manage_calls(&self.state.qrtr, self.slot, 6, gsm_index as u8) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.separateConnectionResponse(&info);
        }
        Ok(())
    }

    fn sendDtmf(&self, serial: i32, s: &str) -> BinderResult<()> {
        if let Some(b) = s.as_bytes().first().copied() {
            let _ = voice::burst_dtmf(&self.state.qrtr, self.slot, b);
        }
        if let Some(cb) = self.response() {
            let _ = cb.sendDtmfResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn startDtmf(&self, serial: i32, s: &str) -> BinderResult<()> {
        if let Some(b) = s.as_bytes().first().copied() {
            let _ = voice::burst_dtmf(&self.state.qrtr, self.slot, b);
        }
        if let Some(cb) = self.response() {
            let _ = cb.startDtmfResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn stopDtmf(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.stopDtmfResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn sendBurstDtmf(&self, serial: i32, dtmf: &str, _on: i32, _off: i32) -> BinderResult<()> {
        for &b in dtmf.as_bytes() {
            let _ = voice::burst_dtmf(&self.state.qrtr, self.slot, b);
        }
        if let Some(cb) = self.response() {
            let _ = cb.sendBurstDtmfResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getMute(&self, serial: i32) -> BinderResult<()> {
        let mute = self.state.slots[self.slot].lock().unwrap().mute;
        if let Some(cb) = self.response() {
            let _ = cb.getMuteResponse(&resp_ok(serial), mute);
        }
        Ok(())
    }

    fn setMute(&self, serial: i32, enable: bool) -> BinderResult<()> {
        self.state.slots[self.slot].lock().unwrap().mute = enable;
        if let Some(cb) = self.response() {
            let _ = cb.setMuteResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn isVoNrEnabled(&self, serial: i32) -> BinderResult<()> {
        let en = self.state.slots[self.slot].lock().unwrap().vonr_enabled;
        if let Some(cb) = self.response() {
            let _ = cb.isVoNrEnabledResponse(&resp_ok(serial), en);
        }
        Ok(())
    }

    fn setVoNrEnabled(&self, serial: i32, enable: bool) -> BinderResult<()> {
        self.state.slots[self.slot].lock().unwrap().vonr_enabled = enable;
        if let Some(cb) = self.response() {
            let _ = cb.setVoNrEnabledResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getTtyMode(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getTtyModeResponse(&resp_ok(serial), TtyMode::OFF);
        }
        Ok(())
    }

    fn setTtyMode(&self, serial: i32, _mode: TtyMode) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setTtyModeResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getLastCallFailCause(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getLastCallFailCauseResponse(
                &resp_ok(serial),
                &LastCallFailCauseInfo::default(),
            );
        }
        Ok(())
    }

    fn getClip(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getClipResponse(&resp_ok(serial), ClipStatus::UNKNOWN);
        }
        Ok(())
    }

    fn getClir(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getClirResponse(&resp_ok(serial), 0, 0);
        }
        Ok(())
    }

    fn setClir(&self, serial: i32, _status: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setClirResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getCallForwardStatus(&self, serial: i32, _info: &CallForwardInfo) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getCallForwardStatusResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                &[],
            );
        }
        Ok(())
    }

    fn setCallForward(&self, serial: i32, _info: &CallForwardInfo) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCallForwardResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn getCallWaiting(&self, serial: i32, _sc: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getCallWaitingResponse(&resp_ok(serial), false, 0);
        }
        Ok(())
    }

    fn setCallWaiting(&self, serial: i32, _enable: bool, _sc: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCallWaitingResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getPreferredVoicePrivacy(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getPreferredVoicePrivacyResponse(&resp_ok(serial), false);
        }
        Ok(())
    }

    fn setPreferredVoicePrivacy(&self, serial: i32, _enable: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setPreferredVoicePrivacyResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn sendUssd(&self, serial: i32, _ussd: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.sendUssdResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn cancelPendingUssd(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.cancelPendingUssdResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn explicitCallTransfer(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.explicitCallTransferResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
            );
        }
        Ok(())
    }

    fn exitEmergencyCallbackMode(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.exitEmergencyCallbackModeResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn handleStkCallSetupRequestFromSim(&self, serial: i32, _accept: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.handleStkCallSetupRequestFromSimResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn sendCdmaFeatureCode(&self, serial: i32, _code: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.sendCdmaFeatureCodeResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
            );
        }
        Ok(())
    }

    fn responseAcknowledgement(&self) -> BinderResult<()> {
        Ok(())
    }
}
