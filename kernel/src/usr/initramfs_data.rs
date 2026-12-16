// SPDX-License-Identifier: GPL-2.0-only
//! The user programs, built into the kernel image as ELF files and found
//! by path. Linux counterpart: `usr/initramfs_data.S:27`, which pulls the
//! initramfs in with `.incbin`; `execve` finds programs here (M4 plan,
//! answer 4).
//!
//! `cargo xtask` builds the `user` crate first and passes the directory of
//! its ELF files in `RUST_KERNEL_USER_DIR`, so the kernel is built only
//! through `cargo xtask`.

/// Each program's path and ELF file: `/init`, then the programs in the
/// order `/init` runs them, and `/junk`, a file that is not ELF (for
/// `-ENOEXEC`).
pub static FILES: [(&str, &[u8]); 7] = [
    ("/init", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/init"))),
    ("/hello", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/hello"))),
    ("/fault", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/fault"))),
    ("/undef", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/undef"))),
    ("/forktest", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/forktest"))),
    ("/spin", include_bytes!(concat!(env!("RUST_KERNEL_USER_DIR"), "/spin"))),
    ("/junk", b"#!/bin/not-elf\n"),
];

/// The file at `path`, if there is one.
pub fn find(path: &[u8]) -> Option<&'static [u8]> {
    FILES.iter().find(|(p, _)| p.as_bytes() == path).map(|&(_, file)| file)
}
