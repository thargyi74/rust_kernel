// SPDX-License-Identifier: GPL-2.0-only
//! The user programs, built into the kernel image. Linux counterpart:
//! `usr/initramfs_data.S:27`, which pulls the initramfs in with `.incbin`.
//!
//! `cargo xtask` builds the `user` crate first and passes the directory of
//! its flat binaries in `RUST_KERNEL_USER_DIR`, so the kernel is built only
//! through `cargo xtask`.

/// Each program's name and flat binary, in the order `start_kernel` runs
/// them.
pub static PROGRAMS: [(&str, &[u8]); 3] = [
    ("hello", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/hello.bin"))),
    ("fault", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/fault.bin"))),
    ("undef", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/undef.bin"))),
];
