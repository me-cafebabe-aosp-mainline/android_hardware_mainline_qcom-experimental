//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! `android.hardware.radio.messaging.IRadioMessaging` (AIDL v5) — QMI WMS.

use std::sync::{Arc, Mutex};

use android_hardware_radio::aidl::android::hardware::radio::RadioError::RadioError;
use android_hardware_radio_messaging::aidl::android::hardware::radio::messaging::{
    CdmaBroadcastSmsConfigInfo::CdmaBroadcastSmsConfigInfo, CdmaSmsAck::CdmaSmsAck,
    CdmaSmsMessage::CdmaSmsMessage, CdmaSmsWriteArgs::CdmaSmsWriteArgs,
    GsmBroadcastSmsConfigInfo::GsmBroadcastSmsConfigInfo, GsmSmsMessage::GsmSmsMessage,
    ImsSmsMessage::ImsSmsMessage, IRadioMessaging::IRadioMessaging,
    IRadioMessagingIndication::IRadioMessagingIndication,
    IRadioMessagingResponse::IRadioMessagingResponse, SendSmsResult::SendSmsResult,
    SmsAcknowledgeFailCause::SmsAcknowledgeFailCause, SmsWriteArgs::SmsWriteArgs,
};
use binder::{Interface, Result as BinderResult, Strong};

use crate::hal::{qmi_to_radio_err, resp_err, resp_ok};
use crate::qmi::wms;
use crate::state::ModemState;

pub struct RadioMessagingHal {
    slot: usize,
    state: Arc<ModemState>,
    resp: Mutex<Option<Strong<dyn IRadioMessagingResponse>>>,
}

impl RadioMessagingHal {
    pub fn new(slot: usize, state: Arc<ModemState>) -> Self {
        Self {
            slot,
            state,
            resp: Mutex::new(None),
        }
    }

    fn response(&self) -> Option<Strong<dyn IRadioMessagingResponse>> {
        self.resp.lock().unwrap().clone()
    }
}

impl Interface for RadioMessagingHal {}

impl IRadioMessaging for RadioMessagingHal {
    fn setResponseFunctions(
        &self,
        radio_messaging_response: &Strong<dyn IRadioMessagingResponse>,
        radio_messaging_indication: &Strong<dyn IRadioMessagingIndication>,
    ) -> BinderResult<()> {
        *self.resp.lock().unwrap() = Some(radio_messaging_response.clone());
        self.state.slots[self.slot].lock().unwrap().messaging_ind =
            Some(radio_messaging_indication.clone());
        Ok(())
    }

    fn sendSms(&self, serial: i32, message: &GsmSmsMessage) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        match wms::raw_send(&self.state.qrtr, &message.smscPdu, &message.pdu) {
            Ok(msg_ref) => {
                let res = SendSmsResult {
                    messageRef: msg_ref,
                    ackPDU: String::new(),
                    errorCode: -1,
                };
                let _ = cb.sendSmsResponse(&resp_ok(serial), &res);
            }
            Err(e) => {
                let _ = cb.sendSmsResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &SendSmsResult::default(),
                );
            }
        }
        Ok(())
    }

    fn sendSmsExpectMore(&self, serial: i32, message: &GsmSmsMessage) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        match wms::raw_send(&self.state.qrtr, &message.smscPdu, &message.pdu) {
            Ok(msg_ref) => {
                let res = SendSmsResult {
                    messageRef: msg_ref,
                    ackPDU: String::new(),
                    errorCode: -1,
                };
                let _ = cb.sendSmsExpectMoreResponse(&resp_ok(serial), &res);
            }
            Err(e) => {
                let _ = cb.sendSmsExpectMoreResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &SendSmsResult::default(),
                );
            }
        }
        Ok(())
    }

    fn sendImsSms(&self, serial: i32, message: &ImsSmsMessage) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if let Some(gsm) = message.gsmMessage.first() {
            match wms::raw_send(&self.state.qrtr, &gsm.smscPdu, &gsm.pdu) {
                Ok(msg_ref) => {
                    let res = SendSmsResult {
                        messageRef: msg_ref,
                        ackPDU: String::new(),
                        errorCode: -1,
                    };
                    let _ = cb.sendImsSmsResponse(&resp_ok(serial), &res);
                    return Ok(());
                }
                Err(e) => {
                    let _ = cb.sendImsSmsResponse(
                        &resp_err(serial, qmi_to_radio_err(&e)),
                        &SendSmsResult::default(),
                    );
                    return Ok(());
                }
            }
        }
        let _ = cb.sendImsSmsResponse(
            &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
            &SendSmsResult::default(),
        );
        Ok(())
    }

    fn acknowledgeLastIncomingGsmSms(
        &self,
        serial: i32,
        success: bool,
        _cause: SmsAcknowledgeFailCause,
    ) -> BinderResult<()> {
        let txn = self.state.slots[self.slot]
            .lock()
            .unwrap()
            .last_mt_sms_txn
            .take();
        if let Some(tid) = txn {
            let _ = wms::send_ack(&self.state.qrtr, tid, success);
        }
        if let Some(cb) = self.response() {
            let _ = cb.acknowledgeLastIncomingGsmSmsResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn acknowledgeIncomingGsmSmsWithPdu(
        &self,
        serial: i32,
        success: bool,
        _ack_pdu: &str,
    ) -> BinderResult<()> {
        let txn = self.state.slots[self.slot]
            .lock()
            .unwrap()
            .last_mt_sms_txn
            .take();
        if let Some(tid) = txn {
            let _ = wms::send_ack(&self.state.qrtr, tid, success);
        }
        if let Some(cb) = self.response() {
            let _ = cb.acknowledgeIncomingGsmSmsWithPduResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn acknowledgeLastIncomingCdmaSms(&self, serial: i32, _ack: &CdmaSmsAck) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.acknowledgeLastIncomingCdmaSmsResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn deleteSmsOnRuim(&self, serial: i32, _index: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.deleteSmsOnRuimResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn deleteSmsOnSim(&self, serial: i32, _index: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.deleteSmsOnSimResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn getCdmaBroadcastConfig(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getCdmaBroadcastConfigResponse(&resp_ok(serial), &[]);
        }
        Ok(())
    }

    fn getGsmBroadcastConfig(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getGsmBroadcastConfigResponse(&resp_ok(serial), &[]);
        }
        Ok(())
    }

    fn getSmscAddress(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if self.slot != 0 {
            let _ = cb.getSmscAddressResponse(&resp_err(serial, RadioError::SIM_ABSENT), "");
            return Ok(());
        }
        match wms::get_smsc_address(&self.state.qrtr) {
            Ok(smsc) => {
                let _ = cb.getSmscAddressResponse(&resp_ok(serial), &smsc);
            }
            Err(e) => {
                let _ = cb.getSmscAddressResponse(&resp_err(serial, qmi_to_radio_err(&e)), "");
            }
        }
        Ok(())
    }

    fn setSmscAddress(&self, serial: i32, _smsc: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSmscAddressResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn reportSmsMemoryStatus(&self, serial: i32, _available: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.reportSmsMemoryStatusResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn sendCdmaSms(&self, serial: i32, _sms: &CdmaSmsMessage) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.sendCdmaSmsResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                &SendSmsResult::default(),
            );
        }
        Ok(())
    }

    fn sendCdmaSmsExpectMore(&self, serial: i32, _sms: &CdmaSmsMessage) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.sendCdmaSmsExpectMoreResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                &SendSmsResult::default(),
            );
        }
        Ok(())
    }

    fn setCdmaBroadcastActivation(&self, serial: i32, _activate: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCdmaBroadcastActivationResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setCdmaBroadcastConfig(
        &self,
        serial: i32,
        _config: &[CdmaBroadcastSmsConfigInfo],
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCdmaBroadcastConfigResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setGsmBroadcastActivation(&self, serial: i32, _activate: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setGsmBroadcastActivationResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setGsmBroadcastConfig(
        &self,
        serial: i32,
        _config: &[GsmBroadcastSmsConfigInfo],
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setGsmBroadcastConfigResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn writeSmsToRuim(&self, serial: i32, _sms: &CdmaSmsWriteArgs) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.writeSmsToRuimResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                0,
            );
        }
        Ok(())
    }

    fn writeSmsToSim(&self, serial: i32, _sms: &SmsWriteArgs) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.writeSmsToSimResponse(
                &resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED),
                0,
            );
        }
        Ok(())
    }

    fn responseAcknowledgement(&self) -> BinderResult<()> {
        Ok(())
    }
}
