# AGENTS.md - hardware/mainline/qcom-experimental/interfaces/gnss/kona

Read this file before editing the Qualcomm QMI LOC GNSS HAL.

- `kona-gnss` communicates with QMI LOC/DMS over QRTR (`libqmi-glib` /
  `libqrtr-glib`).
- `android.hardware.gnss-service.kona` spawns `kona-gnss` from the same
  APEX for location streaming and XTRA/time/position assistance injection.
  Resolve that path with `AApexInfo_create()` (`HelperPath()`), not a
  hardcoded `/vendor/bin` or `/apex/...` string.
- Both binaries ship in vendor APEX `com.android.hardware.gnss.kona`
  (manifest name `com.android.hardware.gnss`).
- `kona` is the codename of SM8250 SoC.
- Follow `implementing-generic-hals`, `code-style`, and `git-commit-style`
  skills.
