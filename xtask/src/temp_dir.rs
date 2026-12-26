// SPDX-License-Identifier: GPL-2.0-only
//! A directory for one test. Linux counterpart: none.

use std::path::PathBuf;

/// A new directory for one test, removed at its end.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(test: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("rust_kernel-{test}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
