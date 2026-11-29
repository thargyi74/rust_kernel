// SPDX-License-Identifier: GPL-2.0-only
//! Passes the user linker script to the linker for bare-metal builds, as
//! `vmlinux/build.rs` does for the kernel. Linux counterpart: none; nolibc
//! programs are linked with the toolchain's default script.

use std::env;
use std::path::PathBuf;

fn main() {
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if os == "none" && arch == "aarch64" {
        let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
        let script = manifest.join("user.ld").canonicalize().expect("user/user.ld must exist");
        println!("cargo:rustc-link-arg-bins=-T{}", script.display());
        println!("cargo:rerun-if-changed={}", script.display());
    }
}
