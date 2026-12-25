//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! `android.hardware.radio.config.IRadioConfig` (AIDL v5).

use std::sync::{Arc, Mutex};

use android_hardware_radio::aidl::android::hardware::radio::RadioError::RadioError;
use android_hardware_radio_config::aidl::android::hardware::radio::config::{
    IRadioConfig::IRadioConfig, IRadioConfigIndication::IRadioConfigIndication,
    IRadioConfigResponse::IRadioConfigResponse,
    PhoneCapability::{self as PhoneCapabilityConst, PhoneCapability},
    SimPortInfo::SimPortInfo, SimSlotStatus::SimSlotStatus, SimType::SimType,
    SimTypeInfo::SimTypeInfo, SlotPortMapping::SlotPortMapping,
};
use android_hardware_radio_sim::aidl::android::hardware::radio::sim::CardStatus as CardStatusConst;
use binder::{Interface, Result as BinderResult, Strong};

use crate::hal::{qmi_to_radio_err, resp_err, resp_ok};
use crate::qmi::uim;
use crate::state::ModemState;

pub struct RadioConfigHal {
    state: Arc<ModemState>,
    resp: Mutex<Option<Strong<dyn IRadioConfigResponse>>>,
}

impl RadioConfigHal {
    pub fn new(state: Arc<ModemState>) -> Self {
        Self {
            state,
            resp: Mutex::new(None),
        }
    }

    fn response(&self) -> Option<Strong<dyn IRadioConfigResponse>> {
        self.resp.lock().unwrap().clone()
    }
}

impl Interface for RadioConfigHal {}

impl IRadioConfig for RadioConfigHal {
    fn setResponseFunctions(
        &self,
        radio_config_response: &Strong<dyn IRadioConfigResponse>,
        radio_config_indication: &Strong<dyn IRadioConfigIndication>,
    ) -> BinderResult<()> {
        *self.resp.lock().unwrap() = Some(radio_config_response.clone());
        *self.state.config_ind.lock().unwrap() = Some(radio_config_indication.clone());
        Ok(())
    }

    fn getHalDeviceCapabilities(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getHalDeviceCapabilitiesResponse(&resp_ok(serial), false);
        }
        Ok(())
    }

    fn getNumOfLiveModems(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getNumOfLiveModemsResponse(&resp_ok(serial), 2);
        }
        Ok(())
    }

    fn getPhoneCapability(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let cap = PhoneCapability {
                maxActiveData: 1,
                maxActiveInternetData: 1,
                isInternetLingeringSupported: false,
                logicalModemIds: vec![0, 1],
                maxActiveVoice: PhoneCapabilityConst::UNKNOWN,
            };
            let _ = cb.getPhoneCapabilityResponse(&resp_ok(serial), &cap);
        }
        Ok(())
    }

    fn getSimSlotsStatus(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        match uim::get_slots_status(&self.state.qrtr) {
            Ok(slots) => {
                let status: Vec<SimSlotStatus> = slots
                    .into_iter()
                    .map(|s| SimSlotStatus {
                        cardState: if s.card_present {
                            CardStatusConst::STATE_PRESENT
                        } else {
                            CardStatusConst::STATE_ABSENT
                        },
                        atr: String::new(),
                        eid: String::new(),
                        portInfo: vec![SimPortInfo {
                            iccId: s.iccid,
                            logicalSlotId: s.logical_slot as i32,
                            portActive: s.slot_active,
                        }],
                        supportedMepMode: Default::default(),
                    })
                    .collect();
                let _ = cb.getSimSlotsStatusResponse(&resp_ok(serial), &status);
            }
            Err(e) => {
                let _ = cb.getSimSlotsStatusResponse(&resp_err(serial, qmi_to_radio_err(&e)), &[]);
            }
        }
        Ok(())
    }

    fn setNumOfLiveModems(&self, serial: i32, _num_of_live_modems: i8) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setNumOfLiveModemsResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setPreferredDataModem(&self, serial: i32, _modem_id: i8) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setPreferredDataModemResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setSimSlotsMapping(
        &self,
        serial: i32,
        _slot_map: &[SlotPortMapping],
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSimSlotsMappingResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getSimultaneousCallingSupport(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getSimultaneousCallingSupportResponse(&resp_ok(serial), &[]);
        }
        Ok(())
    }

    fn getSimTypeInfo(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = vec![
                SimTypeInfo {
                    currentSimType: SimType::PHYSICAL,
                    supportedSimTypes: SimType::PHYSICAL.0,
                },
                SimTypeInfo {
                    currentSimType: SimType::PHYSICAL,
                    supportedSimTypes: SimType::PHYSICAL.0,
                },
            ];
            let _ = cb.getSimTypeInfoResponse(&resp_ok(serial), &info);
        }
        Ok(())
    }

    fn setSimType(&self, serial: i32, _sim_types: &[SimType]) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSimTypeResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn rebootModem(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.rebootModemResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }
}
