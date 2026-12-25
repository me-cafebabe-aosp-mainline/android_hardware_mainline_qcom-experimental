//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! `android.hardware.radio.modem.IRadioModem` (AIDL v5).

use std::sync::{Arc, Mutex};

use android_hardware_radio::aidl::android::hardware::radio::{
    RadioError::RadioError, RadioIndicationType::RadioIndicationType,
};
use android_hardware_radio_modem::aidl::android::hardware::radio::modem::{
    ActivityStatsInfo::ActivityStatsInfo, DeviceStateType::DeviceStateType,
    ImeiInfo::{ImeiInfo, ImeiType::ImeiType}, IRadioModem::IRadioModem,
    IRadioModemIndication::IRadioModemIndication, IRadioModemResponse::IRadioModemResponse,
    NvItem::NvItem, NvWriteItem::NvWriteItem,
    RadioCapability::{self as RadioCapabilityConst, RadioCapability},
    RadioState::RadioState, ResetNvType::ResetNvType,
};
use binder::{Interface, Result as BinderResult, Strong};

use crate::hal::{qmi_to_radio_err, resp_err, resp_ok};
use crate::qmi::{dms, ims, wds};
use crate::state::ModemState;

pub struct RadioModemHal {
    slot: usize,
    state: Arc<ModemState>,
    resp: Mutex<Option<Strong<dyn IRadioModemResponse>>>,
}

impl RadioModemHal {
    pub fn new(slot: usize, state: Arc<ModemState>) -> Self {
        Self {
            slot,
            state,
            resp: Mutex::new(None),
        }
    }

    fn response(&self) -> Option<Strong<dyn IRadioModemResponse>> {
        self.resp.lock().unwrap().clone()
    }
}

impl Interface for RadioModemHal {}

impl IRadioModem for RadioModemHal {
    fn setResponseFunctions(
        &self,
        radio_modem_response: &Strong<dyn IRadioModemResponse>,
        radio_modem_indication: &Strong<dyn IRadioModemIndication>,
    ) -> BinderResult<()> {
        *self.resp.lock().unwrap() = Some(radio_modem_response.clone());
        let cur_state = {
            let mut s = self.state.slots[self.slot].lock().unwrap();
            s.modem_ind = Some(radio_modem_indication.clone());
            s.radio_state
        };
        let _ = radio_modem_indication
            .radioStateChanged(RadioIndicationType::UNSOLICITED, cur_state);
        Ok(())
    }

    fn enableModem(&self, serial: i32, on: bool) -> BinderResult<()> {
        self.state.slots[self.slot].lock().unwrap().modem_enabled = on;
        if let Some(cb) = self.response() {
            let _ = cb.enableModemResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getBasebandVersion(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        match dms::get_baseband_version(&self.state.qrtr) {
            Ok(ver) => {
                let _ = cb.getBasebandVersionResponse(&resp_ok(serial), &ver);
            }
            Err(e) => {
                let _ = cb.getBasebandVersionResponse(&resp_err(serial, qmi_to_radio_err(&e)), "");
            }
        }
        Ok(())
    }

    fn getDeviceIdentity(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        match dms::get_device_ids(&self.state.qrtr) {
            Ok(ids) => {
                let _ = cb.getDeviceIdentityResponse(
                    &resp_ok(serial),
                    &ids.imei,
                    &ids.imeisv,
                    &ids.esn,
                    &ids.meid,
                );
            }
            Err(e) => {
                let _ = cb.getDeviceIdentityResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    "",
                    "",
                    "",
                    "",
                );
            }
        }
        Ok(())
    }

    fn getImei(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        match dms::get_device_ids(&self.state.qrtr) {
            Ok(ids) => {
                let info = ImeiInfo {
                    r#type: if self.slot == 0 {
                        ImeiType::PRIMARY
                    } else {
                        ImeiType::SECONDARY
                    },
                    imei: ids.imei,
                    svn: ids.imeisv,
                };
                let _ = cb.getImeiResponse(&resp_ok(serial), Some(&info));
            }
            Err(e) => {
                let _ = cb.getImeiResponse(&resp_err(serial, qmi_to_radio_err(&e)), None);
            }
        }
        Ok(())
    }

    fn getHardwareConfig(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getHardwareConfigResponse(&resp_ok(serial), &[]);
        }
        Ok(())
    }

    fn getModemActivityInfo(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getModemActivityInfoResponse(&resp_ok(serial), &ActivityStatsInfo::default());
        }
        Ok(())
    }

    fn getModemStackStatus(&self, serial: i32) -> BinderResult<()> {
        let enabled = self.state.slots[self.slot].lock().unwrap().modem_enabled;
        if let Some(cb) = self.response() {
            let _ = cb.getModemStackStatusResponse(&resp_ok(serial), enabled);
        }
        Ok(())
    }

    fn getRadioCapability(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let rc = RadioCapability {
                session: 1,
                phase: RadioCapabilityConst::PHASE_CONFIGURED,
                raf: 0x0011_CE0E,
                logicalModemUuid: format!("modem{}", self.slot),
                status: RadioCapabilityConst::STATUS_SUCCESS,
            };
            let _ = cb.getRadioCapabilityResponse(&resp_ok(serial), &rc);
        }
        Ok(())
    }

    fn setRadioCapability(&self, serial: i32, rc: &RadioCapability) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setRadioCapabilityResponse(&resp_ok(serial), rc);
        }
        Ok(())
    }

    fn setRadioPower(
        &self,
        serial: i32,
        power_on: bool,
        _for_emergency_call: bool,
        _preferred_for_emergency_call: bool,
    ) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if !power_on {
            // Cleanly tear down active WDS sessions for this slot before powering off.
            let sessions: Vec<wds::WdsSession> = {
                let mut s = self.state.slots[self.slot].lock().unwrap();
                s.wds_sessions.drain().map(|(_, v)| v).collect()
            };
            for sess in sessions {
                wds::stop_pdn(&self.state.qrtr, &sess);
                let _ = crate::netlink::delete_link(&sess.ifname);
            }
        }
        let other_on = self.state.slots[1 - self.slot].lock().unwrap().radio_state == RadioState::ON;
        if power_on || !other_on {
            let target = if power_on {
                dms::OPERATING_MODE_ONLINE
            } else {
                dms::OPERATING_MODE_LOW_POWER
            };
            let mut last_err = None;
            let attempts = if power_on { 5 } else { 1 };
            for i in 0..attempts {
                match dms::set_operating_mode(&self.state.qrtr, target) {
                    Ok(()) => {
                        last_err = None;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e);
                        if i + 1 < attempts {
                            std::thread::sleep(std::time::Duration::from_millis(500));
                        }
                    }
                }
            }
            if let Some(e) = last_err {
                let _ = cb.setRadioPowerResponse(&resp_err(serial, qmi_to_radio_err(&e)));
                return Ok(());
            }
            if power_on && self.slot == 0 {
                ims::disable_modem_ims(&self.state.qrtr);
            }
        }
        let new_state = if power_on {
            RadioState::ON
        } else {
            RadioState::OFF
        };
        self.state.set_radio_state(self.slot, new_state);
        self.state.sync_nas_power_policy(self.slot);
        let _ = cb.setRadioPowerResponse(&resp_ok(serial));
        if power_on {
            self.state.notify_sim_status_changed();
        }
        Ok(())
    }

    fn requestShutdown(&self, serial: i32) -> BinderResult<()> {
        if self.slot == 0 {
            let _ = dms::set_operating_mode(&self.state.qrtr, dms::OPERATING_MODE_LOW_POWER);
        }
        self.state.set_radio_state(self.slot, RadioState::UNAVAILABLE);
        if let Some(cb) = self.response() {
            let _ = cb.requestShutdownResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn sendDeviceState(
        &self,
        serial: i32,
        device_state_type: DeviceStateType,
        state: bool,
    ) -> BinderResult<()> {
        {
            let mut s = self.state.slots[self.slot].lock().unwrap();
            match device_state_type {
                DeviceStateType::LOW_DATA_EXPECTED => s.low_data_expected = state,
                DeviceStateType::POWER_SAVE_MODE => s.power_save_mode = state,
                DeviceStateType::CHARGING_STATE => s.charging_state = state,
                _ => {}
            }
        }
        self.state.sync_nas_power_policy(self.slot);
        if let Some(cb) = self.response() {
            let _ = cb.sendDeviceStateResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn responseAcknowledgement(&self) -> BinderResult<()> {
        Ok(())
    }

    fn nvReadItem(&self, serial: i32, _item_id: NvItem) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.nvReadItemResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), "");
        }
        Ok(())
    }

    fn nvResetConfig(&self, serial: i32, _reset_type: ResetNvType) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.nvResetConfigResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn nvWriteCdmaPrl(&self, serial: i32, _prl: &[u8]) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.nvWriteCdmaPrlResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn nvWriteItem(&self, serial: i32, _item: &NvWriteItem) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.nvWriteItemResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }
}
