// SPDX-License-Identifier: GPL-2.0-only
//! `/dev/null`. Linux counterpart: `drivers/char/mem.c`, which has the other
//! memory devices too (`/dev/zero`, `/dev/random`).

use crate::fs::file_table::{File, FileOps};
use foundation::uaccess::{Dest, Source};
use klib::fs::seek::Seek;

/// The null device, 1:3. Always at its end, and it takes everything.
pub struct NullFile;

impl FileOps for NullFile {
    /// `read_null` (`mem.c:409-413`).
    fn read(&self, _: &File, _: &mut Dest<'_>, _: usize) -> Result<usize, i64> {
        Ok(0)
    }

    /// `write_null` (`mem.c:415-419`): it never looks at the bytes.
    fn write(&self, _: &File, _: &Source<'_>, count: usize) -> Result<usize, i64> {
        Ok(count)
    }

    /// `null_lseek` (`mem.c:564-567`): always 0.
    fn seek(&self) -> Seek {
        Seek::Null
    }
}
