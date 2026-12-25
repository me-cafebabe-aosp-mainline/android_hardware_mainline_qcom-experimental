//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! `android.hardware.radio.network.IRadioNetwork` (AIDL v5) — QMI NAS.

use std::sync::{Arc, Mutex};

use android_hardware_radio::aidl::android::hardware::radio::{
    AccessNetwork::AccessNetwork, RadioAccessFamily::RadioAccessFamily, RadioConst,
    RadioError::RadioError, RadioIndicationType::RadioIndicationType,
    RadioTechnology::RadioTechnology,
};
use android_hardware_radio_modem::aidl::android::hardware::radio::modem::RadioState::RadioState;
use android_hardware_radio_network::aidl::android::hardware::radio::network::{
    AccessTechnologySpecificInfo::AccessTechnologySpecificInfo,
    CdmaRoamingType::CdmaRoamingType, CdmaSignalStrength::CdmaSignalStrength,
    CellIdentity::CellIdentity, CellIdentityGsm::CellIdentityGsm,
    CellIdentityLte::CellIdentityLte, CellIdentityNr::CellIdentityNr,
    CellIdentityWcdma::CellIdentityWcdma, EmergencyMode::EmergencyMode,
    EmergencyNetworkScanTrigger::EmergencyNetworkScanTrigger,
    EutranRegistrationInfo::EutranRegistrationInfo, EvdoSignalStrength::EvdoSignalStrength,
    GsmSignalStrength::GsmSignalStrength, IRadioNetwork::IRadioNetwork,
    IRadioNetworkIndication::IRadioNetworkIndication,
    IRadioNetworkResponse::IRadioNetworkResponse, LteSignalStrength::LteSignalStrength,
    LteVopsInfo::LteVopsInfo, NetworkScanRequest::NetworkScanRequest, NrDualConnectivityState::NrDualConnectivityState,
    NrIndicators::NrIndicators, NrSignalStrength::NrSignalStrength,
    NrVopsInfo::{self as NrVopsInfoConst, NrVopsInfo},
    PrioritizedNetworkScanRequest::PrioritizedNetworkScanRequest,
    RadioAccessSpecifier::RadioAccessSpecifier, RadioBandMode::RadioBandMode,
    RegState::RegState, RegStateResult::RegStateResult,
    SatelliteNetworkInfo::SatelliteNetworkInfo, SignalStrength::SignalStrength,
    SignalThresholdInfo::SignalThresholdInfo, TdscdmaSignalStrength::TdscdmaSignalStrength,
    UsageSetting::UsageSetting, WcdmaSignalStrength::WcdmaSignalStrength,
};
use binder::{Interface, Result as BinderResult, Strong};

use crate::hal::{qmi_to_radio_err, resp_err, resp_ok};
use crate::qmi::nas::{self, Rat, RegInfo, SignalInfo};
use crate::state::ModemState;

pub struct RadioNetworkHal {
    slot: usize,
    state: Arc<ModemState>,
    resp: Mutex<Option<Strong<dyn IRadioNetworkResponse>>>,
}

impl RadioNetworkHal {
    pub fn new(slot: usize, state: Arc<ModemState>) -> Self {
        Self {
            slot,
            state,
            resp: Mutex::new(None),
        }
    }

    fn response(&self) -> Option<Strong<dyn IRadioNetworkResponse>> {
        self.resp.lock().unwrap().clone()
    }

    fn to_reg_state_result(info: &RegInfo) -> RegStateResult {
        let reg_state = match info.reg_state {
            1 => RegState::REG_HOME,
            2 => RegState::NOT_REG_MT_SEARCHING_OP,
            3 => RegState::REG_DENIED,
            5 => RegState::REG_ROAMING,
            _ => RegState::NOT_REG_MT_NOT_SEARCHING_OP,
        };
        let rat = match info.rat {
            Rat::Nr5g => RadioTechnology::NR,
            Rat::Lte => RadioTechnology::LTE,
            Rat::Umts => RadioTechnology::UMTS,
            Rat::Gsm => RadioTechnology::GSM,
            Rat::Unknown => RadioTechnology::UNKNOWN,
        };
        let cell_identity = match info.rat {
            Rat::Nr5g => CellIdentity::Nr(CellIdentityNr {
                mcc: info.mcc.clone(),
                mnc: info.mnc.clone(),
                nci: info.cell_id.map(|c| c as i64).unwrap_or(i64::MAX),
                pci: i32::MAX,
                tac: info.lac_tac.map(|t| t as i32).unwrap_or(i32::MAX),
                nrarfcn: i32::MAX,
                ..Default::default()
            }),
            Rat::Lte => CellIdentity::Lte(CellIdentityLte {
                mcc: info.mcc.clone(),
                mnc: info.mnc.clone(),
                ci: info.cell_id.map(|c| c as i32).unwrap_or(i32::MAX),
                pci: i32::MAX,
                tac: info.lac_tac.map(|t| t as i32).unwrap_or(i32::MAX),
                earfcn: i32::MAX,
                ..Default::default()
            }),
            Rat::Umts => CellIdentity::Wcdma(CellIdentityWcdma {
                mcc: info.mcc.clone(),
                mnc: info.mnc.clone(),
                lac: info.lac_tac.map(|t| t as i32).unwrap_or(i32::MAX),
                cid: info.cell_id.map(|c| c as i32).unwrap_or(i32::MAX),
                psc: i32::MAX,
                uarfcn: i32::MAX,
                ..Default::default()
            }),
            Rat::Gsm => CellIdentity::Gsm(CellIdentityGsm {
                mcc: info.mcc.clone(),
                mnc: info.mnc.clone(),
                lac: info.lac_tac.map(|t| t as i32).unwrap_or(i32::MAX),
                cid: info.cell_id.map(|c| c as i32).unwrap_or(i32::MAX),
                arfcn: i32::MAX,
                bsic: 0xFFu8 as i8,
                ..Default::default()
            }),
            Rat::Unknown => CellIdentity::Noinit(true),
        };
        let access_info = match info.rat {
            Rat::Nr5g => AccessTechnologySpecificInfo::NgranNrVopsInfo(NrVopsInfo {
                vopsSupported: NrVopsInfoConst::VOPS_INDICATOR_VOPS_OVER_3GPP,
                emcSupported: NrVopsInfoConst::EMC_INDICATOR_NR_CONNECTED_TO_5GCN,
                emfSupported: NrVopsInfoConst::EMF_INDICATOR_NR_CONNECTED_TO_5GCN,
            }),
            Rat::Lte => AccessTechnologySpecificInfo::EutranInfo(EutranRegistrationInfo {
                lteVopsInfo: LteVopsInfo {
                    isVopsSupported: true,
                    isEmcBearerSupported: true,
                },
                nrIndicators: NrIndicators {
                    isEndcAvailable: info.endc_available,
                    isDcNrRestricted: false,
                    isNrAvailable: info.endc_available,
                },
                ..Default::default()
            }),
            _ => AccessTechnologySpecificInfo::Noinit(true),
        };

        RegStateResult {
            regState: reg_state,
            rat,
            reasonForDenial: Default::default(),
            cellIdentity: cell_identity,
            registeredPlmn: format!("{}{}", info.mcc, info.mnc),
            accessTechnologySpecificInfo: access_info,
        }
    }
}

pub fn empty_signal_strength() -> SignalStrength {
    let unavail = RadioConst::VALUE_UNAVAILABLE;
    SignalStrength {
        gsm: GsmSignalStrength {
            signalStrength: 99,
            bitErrorRate: 99,
            timingAdvance: unavail,
        },
        cdma: CdmaSignalStrength {
            dbm: unavail,
            ecio: unavail,
        },
        evdo: EvdoSignalStrength {
            dbm: unavail,
            ecio: unavail,
            signalNoiseRatio: unavail,
        },
        lte: LteSignalStrength {
            signalStrength: 99,
            rsrp: unavail,
            rsrq: unavail,
            rssnr: unavail,
            cqi: unavail,
            timingAdvance: unavail,
            cqiTableIndex: unavail,
        },
        tdscdma: TdscdmaSignalStrength {
            signalStrength: 99,
            bitErrorRate: 99,
            rscp: unavail,
        },
        wcdma: WcdmaSignalStrength {
            signalStrength: 99,
            bitErrorRate: 99,
            rscp: unavail,
            ecno: unavail,
        },
        nr: NrSignalStrength {
            ssRsrp: unavail,
            ssRsrq: unavail,
            ssSinr: unavail,
            csiRsrp: unavail,
            csiRsrq: unavail,
            csiSinr: unavail,
            csiCqiTableIndex: unavail,
            csiCqiReport: vec![],
            timingAdvance: unavail,
        },
    }
}

pub fn to_aidl_signal_strength(s: &SignalInfo) -> SignalStrength {
    let unavail = RadioConst::VALUE_UNAVAILABLE;
    let mut ss = empty_signal_strength();
    if let Some(rssi) = s.gsm_rssi {
        let asu = ((rssi as i32 + 113) / 2).clamp(0, 31);
        ss.gsm.signalStrength = asu;
    }
    if let Some(rssi) = s.wcdma_rssi {
        let asu = ((rssi as i32 + 113) / 2).clamp(0, 31);
        ss.wcdma.signalStrength = asu;
    }
    if let Some(rsrp) = s.lte_rsrp.filter(|&v| v > i16::MIN && v < 0) {
        ss.lte.signalStrength = s
            .lte_rssi
            .filter(|&r| r > i8::MIN && r < 0)
            .map(|r| ((r as i32 + 113) / 2).clamp(0, 31))
            .unwrap_or(99);
        ss.lte.rsrp = (-(rsrp as i32)).clamp(44, 140);
        ss.lte.rsrq = s
            .lte_rsrq
            .filter(|&q| q > i8::MIN && q < 0)
            .map(|q| (-(q as i32)).clamp(3, 20))
            .unwrap_or(unavail);
        ss.lte.rssnr = s
            .lte_snr
            .filter(|&sn| sn > i16::MIN)
            .map(i32::from)
            .unwrap_or(unavail);
    }
    if let Some(rsrp) = s.nr_rsrp.filter(|&v| v > i16::MIN && v < 0) {
        ss.nr.ssRsrp = (-(rsrp as i32)).clamp(44, 140);
        ss.nr.ssRsrq = s
            .nr_rsrq
            .filter(|&q| q > i16::MIN && q < 0)
            .map(|q| (-(q as i32)).clamp(3, 20))
            .unwrap_or(unavail);
        ss.nr.ssSinr = s
            .nr_snr
            .filter(|&sn| sn > i16::MIN)
            .map(|sn| (sn as i32) / 10)
            .unwrap_or(unavail);
    }
    ss
}

impl Interface for RadioNetworkHal {}

impl IRadioNetwork for RadioNetworkHal {
    fn setResponseFunctions(
        &self,
        radio_network_response: &Strong<dyn IRadioNetworkResponse>,
        radio_network_indication: &Strong<dyn IRadioNetworkIndication>,
    ) -> BinderResult<()> {
        *self.resp.lock().unwrap() = Some(radio_network_response.clone());
        let is_on = {
            let mut s = self.state.slots[self.slot].lock().unwrap();
            s.network_ind = Some(radio_network_indication.clone());
            s.radio_state == RadioState::ON
        };
        if is_on && self.slot == 0 {
            let _ = radio_network_indication.networkStateChanged(RadioIndicationType::UNSOLICITED);
        }
        Ok(())
    }

    fn getVoiceRegistrationState(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if self.slot != 0 {
            let _ = cb.getVoiceRegistrationStateResponse(
                &resp_ok(serial),
                &Self::to_reg_state_result(&RegInfo::default()),
            );
            return Ok(());
        }
        match nas::get_registration_info(&self.state.qrtr) {
            Ok(info) => {
                let _ = cb.getVoiceRegistrationStateResponse(
                    &resp_ok(serial),
                    &Self::to_reg_state_result(&info),
                );
            }
            Err(e) => {
                let _ = cb.getVoiceRegistrationStateResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &RegStateResult::default(),
                );
            }
        }
        Ok(())
    }

    fn getDataRegistrationState(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if self.slot != 0 {
            let _ = cb.getDataRegistrationStateResponse(
                &resp_ok(serial),
                &Self::to_reg_state_result(&RegInfo::default()),
            );
            return Ok(());
        }
        match nas::get_registration_info(&self.state.qrtr) {
            Ok(info) => {
                let _ = cb.getDataRegistrationStateResponse(
                    &resp_ok(serial),
                    &Self::to_reg_state_result(&info),
                );
            }
            Err(e) => {
                let _ = cb.getDataRegistrationStateResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &RegStateResult::default(),
                );
            }
        }
        Ok(())
    }

    fn getOperator(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if self.slot != 0 {
            let _ = cb.getOperatorResponse(&resp_ok(serial), "", "", "");
            return Ok(());
        }
        match nas::get_operator(&self.state.qrtr) {
            Ok(Some(op)) => {
                let _ = cb.getOperatorResponse(
                    &resp_ok(serial),
                    &op.long_name,
                    &op.short_name,
                    &op.numeric,
                );
            }
            Ok(None) => {
                let _ = cb.getOperatorResponse(&resp_ok(serial), "", "", "");
            }
            Err(e) => {
                let _ = cb.getOperatorResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    "",
                    "",
                    "",
                );
            }
        }
        Ok(())
    }

    fn getSignalStrength(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if self.slot != 0 {
            let _ = cb.getSignalStrengthResponse(&resp_ok(serial), &empty_signal_strength());
            return Ok(());
        }
        match nas::get_signal_info(&self.state.qrtr) {
            Ok(sig) => {
                let _ = cb.getSignalStrengthResponse(
                    &resp_ok(serial),
                    &to_aidl_signal_strength(&sig),
                );
            }
            Err(e) => {
                let _ = cb.getSignalStrengthResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    &empty_signal_strength(),
                );
            }
        }
        Ok(())
    }

    fn getNetworkSelectionMode(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        if self.slot != 0 {
            let _ = cb.getNetworkSelectionModeResponse(&resp_ok(serial), false);
            return Ok(());
        }
        match nas::get_network_selection_mode(&self.state.qrtr) {
            Ok(manual) => {
                let _ = cb.getNetworkSelectionModeResponse(&resp_ok(serial), manual);
            }
            Err(e) => {
                let _ = cb.getNetworkSelectionModeResponse(
                    &resp_err(serial, qmi_to_radio_err(&e)),
                    false,
                );
            }
        }
        Ok(())
    }

    fn setNetworkSelectionModeAutomatic(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let info = match nas::initiate_network_register(&self.state.qrtr, None) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.setNetworkSelectionModeAutomaticResponse(&info);
        }
        Ok(())
    }

    fn setNetworkSelectionModeManual(
        &self,
        serial: i32,
        operator_numeric: &str,
        ran: AccessNetwork,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let radio_if = match ran {
                AccessNetwork::GERAN => 0x04,
                AccessNetwork::UTRAN => 0x05,
                AccessNetwork::EUTRAN => 0x08,
                AccessNetwork::NGRAN => 0x0C,
                _ => 0x08,
            };
            let info = match nas::initiate_network_register(
                &self.state.qrtr,
                Some((operator_numeric, radio_if)),
            ) {
                Ok(()) => resp_ok(serial),
                Err(e) => resp_err(serial, qmi_to_radio_err(&e)),
            };
            let _ = cb.setNetworkSelectionModeManualResponse(&info);
        }
        Ok(())
    }

    fn getAllowedNetworkTypesBitmap(&self, serial: i32) -> BinderResult<()> {
        let bm = self.state.slots[self.slot]
            .lock()
            .unwrap()
            .allowed_network_types;
        if let Some(cb) = self.response() {
            let _ = cb.getAllowedNetworkTypesBitmapResponse(&resp_ok(serial), bm);
        }
        Ok(())
    }

    fn setAllowedNetworkTypesBitmap(&self, serial: i32, bitmap: i32) -> BinderResult<()> {
        self.state.slots[self.slot]
            .lock()
            .unwrap()
            .allowed_network_types = bitmap;
        if self.slot == 0 {
            let gsm_mask = RadioAccessFamily::GPRS.0
                | RadioAccessFamily::EDGE.0
                | RadioAccessFamily::GSM.0;
            let umts_mask = RadioAccessFamily::UMTS.0
                | RadioAccessFamily::HSDPA.0
                | RadioAccessFamily::HSUPA.0
                | RadioAccessFamily::HSPA.0
                | RadioAccessFamily::HSPAP.0;
            let lte_mask = RadioAccessFamily::LTE.0 | RadioAccessFamily::LTE_CA.0;
            let nr_mask = RadioAccessFamily::NR.0;

            let mut mode_pref = 0u16;
            if bitmap & gsm_mask != 0 {
                mode_pref |= 0x0004; // GSM
            }
            if bitmap & umts_mask != 0 {
                mode_pref |= 0x0008; // UMTS
            }
            if bitmap & lte_mask != 0 {
                mode_pref |= 0x0010; // LTE
            }
            if bitmap & nr_mask != 0 {
                mode_pref |= 0x0040; // NR5G
            }
            if mode_pref == 0 {
                mode_pref = 0x005C;
            }
            let _ = nas::set_system_selection_preference(&self.state.qrtr, mode_pref);
        }
        if let Some(cb) = self.response() {
            let _ = cb.setAllowedNetworkTypesBitmapResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setIndicationFilter(&self, serial: i32, filter: i32) -> BinderResult<()> {
        self.state.slots[self.slot].lock().unwrap().indication_filter = filter;
        if self.slot == 0 {
            self.state.sync_nas_power_policy(0);
        }
        if let Some(cb) = self.response() {
            let _ = cb.setIndicationFilterResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setLocationUpdates(&self, serial: i32, enable: bool) -> BinderResult<()> {
        self.state.slots[self.slot].lock().unwrap().location_updates = enable;
        if self.slot == 0 {
            self.state.sync_nas_power_policy(0);
        }
        if let Some(cb) = self.response() {
            let _ = cb.setLocationUpdatesResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getVoiceRadioTechnology(&self, serial: i32) -> BinderResult<()> {
        let Some(cb) = self.response() else {
            return Ok(());
        };
        let rat = nas::get_registration_info(&self.state.qrtr)
            .map(|r| match r.rat {
                Rat::Nr5g => RadioTechnology::NR,
                Rat::Lte => RadioTechnology::LTE,
                Rat::Umts => RadioTechnology::UMTS,
                Rat::Gsm => RadioTechnology::GSM,
                Rat::Unknown => RadioTechnology::UNKNOWN,
            })
            .unwrap_or(RadioTechnology::UNKNOWN);
        let _ = cb.getVoiceRadioTechnologyResponse(&resp_ok(serial), rat);
        Ok(())
    }

    fn getImsRegistrationState(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getImsRegistrationStateResponse(
                &resp_ok(serial),
                false,
                Default::default(),
            );
        }
        Ok(())
    }

    fn getCellInfoList(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getCellInfoListResponse(&resp_ok(serial), &[]);
        }
        Ok(())
    }

    fn getAvailableBandModes(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getAvailableBandModesResponse(&resp_ok(serial), &[RadioBandMode::BAND_MODE_UNSPECIFIED]);
        }
        Ok(())
    }

    fn getAvailableNetworks(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getAvailableNetworksResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), &[]);
        }
        Ok(())
    }

    fn getBarringInfo(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getBarringInfoResponse(&resp_ok(serial), &CellIdentity::Noinit(true), &[]);
        }
        Ok(())
    }

    fn getCdmaRoamingPreference(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getCdmaRoamingPreferenceResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), CdmaRoamingType::HOME_NETWORK);
        }
        Ok(())
    }

    fn setCdmaRoamingPreference(&self, serial: i32, _t: CdmaRoamingType) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCdmaRoamingPreferenceResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn getSystemSelectionChannels(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getSystemSelectionChannelsResponse(&resp_ok(serial), &[]);
        }
        Ok(())
    }

    fn setSystemSelectionChannels(&self, serial: i32, _s: bool, _sp: &[RadioAccessSpecifier]) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSystemSelectionChannelsResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn isNrDualConnectivityEnabled(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.isNrDualConnectivityEnabledResponse(&resp_ok(serial), true);
        }
        Ok(())
    }

    fn setNrDualConnectivityState(&self, serial: i32, _st: NrDualConnectivityState) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setNrDualConnectivityStateResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setBandMode(&self, serial: i32, _mode: RadioBandMode) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setBandModeResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setBarringPassword(&self, serial: i32, _f: &str, _o: &str, _n: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setBarringPasswordResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn setCellInfoListRate(&self, serial: i32, _rate: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCellInfoListRateResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setLinkCapacityReportingCriteria(
        &self, serial: i32, _h: i32, _dl: i32, _ul: i32, _tdl: &[i32], _tul: &[i32], _an: AccessNetwork,
    ) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setLinkCapacityReportingCriteriaResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setSignalStrengthReportingCriteria(&self, serial: i32, _i: &[SignalThresholdInfo]) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSignalStrengthReportingCriteriaResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setSuppServiceNotifications(&self, serial: i32, _en: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSuppServiceNotificationsResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn startNetworkScan(&self, serial: i32, _req: &NetworkScanRequest) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.startNetworkScanResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn stopNetworkScan(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.stopNetworkScanResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn supplyNetworkDepersonalization(&self, serial: i32, _pin: &str) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.supplyNetworkDepersonalizationResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), -1);
        }
        Ok(())
    }

    fn setUsageSetting(&self, serial: i32, _u: UsageSetting) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setUsageSettingResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn getUsageSetting(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getUsageSettingResponse(&resp_ok(serial), UsageSetting::VOICE_CENTRIC);
        }
        Ok(())
    }

    fn setEmergencyMode(&self, serial: i32, _m: EmergencyMode) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setEmergencyModeResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), &Default::default());
        }
        Ok(())
    }

    fn triggerEmergencyNetworkScan(&self, serial: i32, _r: &EmergencyNetworkScanTrigger) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.triggerEmergencyNetworkScanResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn cancelEmergencyNetworkScan(&self, serial: i32, _r: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.cancelEmergencyNetworkScanResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn exitEmergencyMode(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.exitEmergencyModeResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn setNullCipherAndIntegrityEnabled(&self, serial: i32, _e: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setNullCipherAndIntegrityEnabledResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn isNullCipherAndIntegrityEnabled(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.isNullCipherAndIntegrityEnabledResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), false);
        }
        Ok(())
    }

    fn isN1ModeEnabled(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.isN1ModeEnabledResponse(&resp_ok(serial), true);
        }
        Ok(())
    }

    fn setN1ModeEnabled(&self, serial: i32, _e: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setN1ModeEnabledResponse(&resp_ok(serial));
        }
        Ok(())
    }

    fn isCellularIdentifierTransparencyEnabled(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.isCellularIdentifierTransparencyEnabledResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), false);
        }
        Ok(())
    }

    fn setCellularIdentifierTransparencyEnabled(&self, serial: i32, _e: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setCellularIdentifierTransparencyEnabledResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn setSecurityAlgorithmsUpdatedEnabled(&self, serial: i32, _e: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSecurityAlgorithmsUpdatedEnabledResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn isSecurityAlgorithmsUpdatedEnabled(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.isSecurityAlgorithmsUpdatedEnabledResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), false);
        }
        Ok(())
    }

    fn setSatellitePlmn(&self, serial: i32, _c: &[String], _a: &[String]) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSatellitePlmnResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn setSatelliteEnabledForCarrier(&self, serial: i32, _e: bool) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSatelliteEnabledForCarrierResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn isSatelliteEnabledForCarrier(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.isSatelliteEnabledForCarrierResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), false);
        }
        Ok(())
    }

    fn setSatelliteNetworkInfo(&self, serial: i32, _i: &SatelliteNetworkInfo) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.setSatelliteNetworkInfoResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn enablePrioritizedNetworkScan(&self, serial: i32, _r: &PrioritizedNetworkScanRequest) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.enablePrioritizedNetworkScanResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn disablePrioritizedNetworkScan(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.disablePrioritizedNetworkScanResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED));
        }
        Ok(())
    }

    fn getSupportedNetworkAlertCategories(&self, serial: i32) -> BinderResult<()> {
        if let Some(cb) = self.response() {
            let _ = cb.getSupportedNetworkAlertCategoriesResponse(&resp_err(serial, RadioError::REQUEST_NOT_SUPPORTED), &[]);
        }
        Ok(())
    }

    fn responseAcknowledgement(&self) -> BinderResult<()> {
        Ok(())
    }
}
