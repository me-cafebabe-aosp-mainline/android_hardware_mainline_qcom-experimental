# AGENTS.md - hardware/mainline/qcom-experimental/interfaces/radio/qmi

Read this file before editing the Qualcomm Pure-QMI AIDL v5 Radio HAL.

- This HAL is **100% Pure QMI over QRTR** (`AF_QIPCRTR`) in Rust. Do not add
  AT commands, Cuttlefish shims, ModemManager/D-Bus dependencies, or
  board-specific hardcoding.
- Dynamically discover QMI service `(node, port)` via QRTR `NEW_SERVER` /
  `DEL_SERVER` control messages; auto-detect parent RMNET netdev from sysfs.
- Follow `implementing-generic-hals`, `code-style`, and `git-commit-style`
  skills. Format with `rustfmt`.
- All QMI TLV parsing must use bounds-checked slices (`src/qmi/mod.rs`);
  keep `unsafe` strictly confined to Linux socket/netlink syscalls in
  `src/qrtr.rs` and `src/netlink.rs`.
