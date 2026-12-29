# hardware/mainline/qcom-experimental

Experimental mainline Qualcomm HALs for Android.

## Layout

- `interfaces/gnss/kona`: QMI LOC helper (`kona-gnss`) and GNSS AIDL HAL (`android.hardware.gnss-service.kona`) over QRTR, packaged as vendor APEX `com.android.hardware.gnss.kona`. Note that `kona` is the codename of SM8250 SoC.
- `interfaces/radio/qmi`: Clean-sheet Pure-QMI AIDL v5 Radio HAL (`com.android.hardware.radio.qmi` vendor APEX) in Rust over QRTR.

## Integration

Add `hardware/mainline/qcom-experimental` to `PRODUCT_SOONG_NAMESPACES`, then include the desired packages in `PRODUCT_PACKAGES` (or set `TARGET_RADIO_HAL := qmi` with `device/mainline/qcom-common`).
