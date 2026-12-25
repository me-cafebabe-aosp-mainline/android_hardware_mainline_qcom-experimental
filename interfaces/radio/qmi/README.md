# Mainline Qualcomm Pure-QMI Radio HAL (AIDL v5)

Clean-sheet, configuration-less Qualcomm Radio HAL implemented in Rust,
talking directly to Qualcomm modems over Linux QRTR (`AF_QIPCRTR`) and QMI
with zero AT-port, Cuttlefish, or ModemManager dependencies.

## Features
- **AIDL v5**: `IRadioConfig`, `IRadioModem`, `IRadioNetwork`, `IRadioSim`,
  `IRadioData`, `IRadioMessaging`, `IRadioVoice` (DSDS `slot1` + `slot2`).
- **Dynamic QRTR discovery**: Automatically discovers QMI services (`DMS`,
  `NAS`, `UIM`, `WMS`, `VOICE`, `WDA`, `WDS`, `IMS`) on both internal SoC
  modems (node 0) and external PCIe/MHI modems (node 3+).
- **In-process RMNET/QMAPv5 data plane**: Auto-detects the parent raw-IP
  interface (`mhi_hwip0`, `rmnet_ipa0`, `ipa0`) and configures `rmnet_data0..N`
  via `NETLINK_ROUTE` + QMI `WDA`/`WDS` (including IPv6 P-CSCF for VoLTE/VoNR).
- **Event-driven power efficiency**: Uses QMI indications (`NAS` signal/reg,
  `WMS` MT SMS, `VOICE` call status, `WDS` dormancy) with zero active polling.
- **Vendor APEX**: `com.android.hardware.radio.qmi` (manifest name
  `com.android.hardware.radio`, `supportsRebootlessUpdate: true`).

## Packaging
Select via `TARGET_RADIO_HAL := qmi` in `device/mainline/qcom-common/optional/`
(or add `com.android.hardware.radio.qmi` to `PRODUCT_PACKAGES` with
`hardware/mainline/qcom` in `PRODUCT_SOONG_NAMESPACES`).
