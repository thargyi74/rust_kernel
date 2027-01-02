// SPDX-License-Identifier: GPL-2.0-only
//! Passes each user program its linker script for bare-metal builds, as
//! `vmlinux/build.rs` does for the kernel, with a 4 KiB maximum page size:
//! `pie.ld` for `pie`, which is a static PIE, and `user.ld` for all others.
//! Linux counterpart: none; nolibc programs are linked with the
//! toolchain's default script.

use std::env;
use std::fs;
use std::path::PathBuf;

/// The program that is linked as a static PIE.
const PIE: &str = "pie";

fn main() {
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if os != "none" || !["aarch64", "x86_64"].contains(&arch.as_str()) {
        return;
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let script = |name: &str| {
        let path = manifest.join(name).canonicalize().expect("the linker scripts are in user/");
        println!("cargo:rerun-if-changed={}", path.display());
        path
    };
    let (user, pie) = (script("user.ld"), script("pie.ld"));
    // Every program is `src/bin/<name>.rs`.
    let bins = manifest.join("src/bin");
    println!("cargo:rerun-if-changed={}", bins.display());
    for entry in fs::read_dir(&bins).expect("user/src/bin must exist") {
        let path = entry.expect("a readable directory").path();
        let name = path.file_stem().and_then(|s| s.to_str()).expect("a UTF-8 file name");
        let arg = |arg: &str| println!("cargo:rustc-link-arg-bin={name}={arg}");
        if name == PIE {
            arg(&format!("-T{}", pie.display()));
            arg("-pie");
            arg("--no-dynamic-linker");
            arg("-znotext");
        } else {
            arg(&format!("-T{}", user.display()));
        }
        // Segments aligned to 4 KiB pages, the kernel's page size.
        arg("-zmax-page-size=4096");
    }
}
