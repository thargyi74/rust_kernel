// SPDX-License-Identifier: GPL-2.0-only
//! The boot archive, built into the kernel image. Linux counterpart:
//! `usr/initramfs_data.S:27`, which pulls the initramfs in with `.incbin`.
//!
//! `cargo xtask` builds the user programs, writes the archive
//! (`xtask/src/initramfs.rs`) and passes its path in
//! `RUST_KERNEL_INITRAMFS`, so the kernel is built only through
//! `cargo xtask`.

use klib::initramfs::entries;

/// One uncompressed `newc` cpio archive with every boot file.
pub static INITRAMFS: &[u8] = include_bytes!(env!("RUST_KERNEL_INITRAMFS"));

/// The regular file at `path`, if there is one. `execve` finds programs
/// here until the archive is unpacked into a tree. Panics if the built-in
/// archive is bad, as Linux does (`init/initramfs.c:723-725`).
pub fn find(path: &[u8]) -> Option<&'static [u8]> {
    let name = path.strip_prefix(b"/")?;
    entries(INITRAMFS)
        .map(|entry| entry.unwrap_or_else(|e| panic!("initramfs: {e}")))
        .find(|entry| entry.name == name && entry.mode & 0o170_000 == 0o100_000)
        .map(|entry| entry.data)
}
