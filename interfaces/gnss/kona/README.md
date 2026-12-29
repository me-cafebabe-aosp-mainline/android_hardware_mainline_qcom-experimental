# Mainline Qualcomm GNSS (QMI LOC over QRTR)

QMI LOC helper (`kona-gnss`) and Android GNSS AIDL HAL
(`android.hardware.gnss-service.kona`) talking to Qualcomm modems over QRTR
via `libqmi-glib` and `libqrtr-glib`.

Note that `kona` is the codename of SM8250 SoC.

## Packaging

Vendor APEX `com.android.hardware.gnss.kona` (manifest name
`com.android.hardware.gnss`, `supportsRebootlessUpdate: true`) ships both
binaries. The HAL resolves `kona-gnss` under `/apex/<manifest name>/bin/`
with `AApexInfo_create()`.

Add `com.android.hardware.gnss.kona` to `PRODUCT_PACKAGES`
(with `hardware/mainline/qcom-experimental` in `PRODUCT_SOONG_NAMESPACES`).
