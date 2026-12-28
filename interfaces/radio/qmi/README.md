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
  via `NETLINK_ROUTE` + QMI `WDA`/`WDS`, with true dual-stack `IPV4V6`
  support, `QMI_WDS_BIND_SUBSCRIPTION` for DSDS slot 2, `QMI_WDS_PACKET_SERVICE_STATUS_IND`
  (`0x0022`) PDN drop / handover recovery, and IPv6 P-CSCF discovery for IMS.
- **Voice, SMS, and IMS**: Full 5G NR SA / 4G LTE registration (`LteVopsInfo`
  VoPS support for VoLTE/VoNR), SMS-over-IMS (`QMI_WMS_GET_SMSC_ADDRESS`),
  and RCS compatibility.
- **Event-driven power efficiency**: Uses QMI indications (`NAS` signal/reg,
  `WMS` MT SMS, `VOICE` call status, `WDS` packet status) and in-process
  `QMI_WDS_GO_DORMANT` (`0x0025`) fast dormancy with zero active polling.
- **Vendor APEX**: `com.android.hardware.radio.qmi` (manifest name
  `com.android.hardware.radio`, `supportsRebootlessUpdate: true`).

## Packaging
Select via `TARGET_RADIO_HAL := qmi` in `device/mainline/qcom-common/optional/`
(or add `com.android.hardware.radio.qmi` to `PRODUCT_PACKAGES` with
`hardware/mainline/qcom-experimental` in `PRODUCT_SOONG_NAMESPACES`).
