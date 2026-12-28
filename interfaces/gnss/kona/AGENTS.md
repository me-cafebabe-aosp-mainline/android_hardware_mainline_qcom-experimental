# AGENTS.md - hardware/mainline/qcom-experimental/interfaces/gnss/kona

Read this file before editing the Qualcomm QMI LOC GNSS HAL.

- `kona-gnss` communicates with QMI LOC/DMS over QRTR (`libqmi-glib` /
  `libqrtr-glib`).
- `android.hardware.gnss-service.kona` spawns `/vendor/bin/kona-gnss` for
  location streaming and XTRA/time/position assistance injection.
- `kona` is the codename of SM8250 SoC.
- Follow `implementing-generic-hals`, `code-style`, and `git-commit-style`
  skills.
