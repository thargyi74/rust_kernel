// SPDX-License-Identifier: GPL-2.0-only
//! Passes the user linker script to the linker for bare-metal builds, as
//! `vmlinux/build.rs` does for the kernel, with a 4 KiB maximum page size.
//! Linux counterpart: none; nolibc programs are linked with the
//! toolchain's default script.

use std::env;
use std::path::PathBuf;

fn main() {
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if os == "none" && arch == "aarch64" {
        let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
        let script = manifest.join("user.ld").canonicalize().expect("user/user.ld must exist");
        println!("cargo:rustc-link-arg-bins=-T{}", script.display());
        // Segments aligned to 4 KiB pages, the kernel's page size.
        println!("cargo:rustc-link-arg-bins=-zmax-page-size=4096");
        println!("cargo:rerun-if-changed={}", script.display());
    }
}
