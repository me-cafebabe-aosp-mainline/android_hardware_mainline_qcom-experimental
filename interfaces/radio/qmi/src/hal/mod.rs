//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! AIDL v5 Radio HAL service implementations.

pub mod config;
pub mod data;
pub mod messaging;
pub mod modem;
pub mod network;
pub mod sim;
pub mod voice;

use android_hardware_radio::aidl::android::hardware::radio::{
    RadioError::RadioError, RadioResponseInfo::RadioResponseInfo,
    RadioResponseType::RadioResponseType,
};

use crate::qmi::QmiError;

pub fn resp_ok(serial: i32) -> RadioResponseInfo {
    RadioResponseInfo {
        r#type: RadioResponseType::SOLICITED,
        serial,
        error: RadioError::NONE,
    }
}

pub fn resp_err(serial: i32, error: RadioError) -> RadioResponseInfo {
    RadioResponseInfo {
        r#type: RadioResponseType::SOLICITED,
        serial,
        error,
    }
}

pub fn qmi_to_radio_err(e: &QmiError) -> RadioError {
    match e {
        QmiError::ServiceUnavailable(_) => RadioError::RADIO_NOT_AVAILABLE,
        QmiError::Timeout => RadioError::MODEM_ERR,
        QmiError::QmiStatus(0x0010) => RadioError::REQUEST_NOT_SUPPORTED,
        QmiError::QmiStatus(_) => RadioError::MODEM_ERR,
        QmiError::Transport(_) | QmiError::Malformed(_) => RadioError::INTERNAL_ERR,
    }
}
