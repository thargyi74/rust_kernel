// SPDX-License-Identifier: GPL-2.0-only
//! The boot archive, built into the kernel image. Linux counterpart:
//! `usr/initramfs_data.S:27`, which pulls the initramfs in with `.incbin`.
//!
//! `cargo xtask` builds the user programs, writes the archive
//! (`xtask/src/initramfs.rs`) and passes its path in
//! `RUST_KERNEL_INITRAMFS`, so the kernel is built only through
//! `cargo xtask`.

/// One uncompressed `newc` cpio archive with every boot file.
/// `init::initramfs` unpacks it.
pub static INITRAMFS: &[u8] = include_bytes!(env!("RUST_KERNEL_INITRAMFS"));
