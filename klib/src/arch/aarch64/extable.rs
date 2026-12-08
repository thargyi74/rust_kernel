// SPDX-License-Identifier: GPL-2.0-only
//! The exception table: for each instruction that may fault on a user
//! address, where to go instead. Linux counterpart: `struct
//! exception_table_entry` (`arch/arm64/include/asm/extable.h:18-22`) and
//! `search_exception_tables` (`kernel/extable.c`, `lib/extable.c`).

/// One entry: two offsets, each relative to its own field, as in Linux
/// (without Linux's `type` and `data`: every fix-up here just jumps).
/// Entry `k` of a table at `table_addr` lies at `table_addr + 8k`; its
/// instruction is at `entry + insn` and its fix-up at `entry + 4 + fixup`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ExEntry {
    pub insn: i32,
    pub fixup: i32,
}

/// The fix-up address for the instruction at `pc`, if `table` (which lies
/// at `table_addr`) has an entry for it. Linux sorts the table and
/// searches it in halves; ours has a few entries, so it looks at each.
pub fn search(table: &[ExEntry], table_addr: u64, pc: u64) -> Option<u64> {
    table.iter().enumerate().find_map(|(k, e)| {
        let entry = table_addr.wrapping_add(8 * k as u64);
        let insn = entry.wrapping_add_signed(i64::from(e.insn));
        (insn == pc).then(|| entry.wrapping_add(4).wrapping_add_signed(i64::from(e.fixup)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Entry 0 at 0x1000: instruction 0x1100, fix-up 0x1204. Entry 1 at
    /// 0x1008: instruction 0x1000, fix-up 0x101c.
    const TABLE: [ExEntry; 2] = [ExEntry { insn: 0x100, fixup: 0x200 }, ExEntry { insn: -8, fixup: 0x10 }];

    #[test]
    fn search_finds_relative_entries() {
        assert_eq!(search(&TABLE, 0x1000, 0x1100), Some(0x1204));
        assert_eq!(search(&TABLE, 0x1000, 0x1000), Some(0x101c));
    }

    #[test]
    fn search_misses_other_pcs() {
        assert_eq!(search(&TABLE, 0x1000, 0x1104), None);
        assert_eq!(search(&TABLE, 0x1000, 0x1204), None, "a fix-up is not an instruction");
        assert_eq!(search(&TABLE, 0x1000, 0), None);
        assert_eq!(search(&[], 0x1000, 0x1100), None);
    }
}
