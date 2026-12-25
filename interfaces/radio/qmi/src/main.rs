//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! Entry point for `android.hardware.radio-service.qmi` (Pure-QMI AIDL v5 Radio HAL).

mod hal;
mod netlink;
mod qmi;
mod qrtr;
mod state;

use android_hardware_radio_config::aidl::android::hardware::radio::config::IRadioConfig::BnRadioConfig;
use android_hardware_radio_data::aidl::android::hardware::radio::data::IRadioData::BnRadioData;
use android_hardware_radio_messaging::aidl::android::hardware::radio::messaging::IRadioMessaging::BnRadioMessaging;
use android_hardware_radio_modem::aidl::android::hardware::radio::modem::IRadioModem::BnRadioModem;
use android_hardware_radio_network::aidl::android::hardware::radio::network::IRadioNetwork::BnRadioNetwork;
use android_hardware_radio_sim::aidl::android::hardware::radio::sim::IRadioSim::BnRadioSim;
use android_hardware_radio_voice::aidl::android::hardware::radio::voice::IRadioVoice::BnRadioVoice;
use binder::{add_service, BinderFeatures, ProcessState};
use log::{error, info};

use crate::hal::{
    config::RadioConfigHal, data::RadioDataHal, messaging::RadioMessagingHal,
    modem::RadioModemHal, network::RadioNetworkHal, sim::RadioSimHal, voice::RadioVoiceHal,
};
use crate::qrtr::QrtrTransport;
use crate::state::ModemState;

fn register(name: &str, service: binder::SpIBinder) {
    if let Err(e) = add_service(name, service) {
        error!("Failed to register {name}: {e:?}");
    } else {
        info!("Registered {name}");
    }
}

fn main() {
    logger::init(
        logger::Config::default()
            .with_tag_on_device("QmiRadio")
            .with_max_level(log::LevelFilter::Info),
    );
    info!("Starting Qualcomm Pure-QMI AIDL v5 Radio HAL");

    ProcessState::start_thread_pool();

    let qrtr = QrtrTransport::start().expect("failed to initialize AF_QIPCRTR transport");
    let state = ModemState::new(qrtr);

    let cfg = BnRadioConfig::new_binder(RadioConfigHal::new(state.clone()), BinderFeatures::default());
    register(
        "android.hardware.radio.config.IRadioConfig/default",
        cfg.as_binder(),
    );

    for (slot, suffix) in [(0usize, "slot1"), (1usize, "slot2")] {
        let modem = BnRadioModem::new_binder(
            RadioModemHal::new(slot, state.clone()),
            BinderFeatures::default(),
        );
        register(
            &format!("android.hardware.radio.modem.IRadioModem/{suffix}"),
            modem.as_binder(),
        );

        let network = BnRadioNetwork::new_binder(
            RadioNetworkHal::new(slot, state.clone()),
            BinderFeatures::default(),
        );
        register(
            &format!("android.hardware.radio.network.IRadioNetwork/{suffix}"),
            network.as_binder(),
        );

        let sim = BnRadioSim::new_binder(
            RadioSimHal::new(slot, state.clone()),
            BinderFeatures::default(),
        );
        register(
            &format!("android.hardware.radio.sim.IRadioSim/{suffix}"),
            sim.as_binder(),
        );

        let data = BnRadioData::new_binder(
            RadioDataHal::new(slot, state.clone()),
            BinderFeatures::default(),
        );
        register(
            &format!("android.hardware.radio.data.IRadioData/{suffix}"),
            data.as_binder(),
        );

        let msg = BnRadioMessaging::new_binder(
            RadioMessagingHal::new(slot, state.clone()),
            BinderFeatures::default(),
        );
        register(
            &format!("android.hardware.radio.messaging.IRadioMessaging/{suffix}"),
            msg.as_binder(),
        );

        let voice = BnRadioVoice::new_binder(
            RadioVoiceHal::new(slot, state.clone()),
            BinderFeatures::default(),
        );
        register(
            &format!("android.hardware.radio.voice.IRadioVoice/{suffix}"),
            voice.as_binder(),
        );
    }

    info!("All Pure-QMI AIDL v5 Radio services registered; joining thread pool");
    ProcessState::join_thread_pool();
}
