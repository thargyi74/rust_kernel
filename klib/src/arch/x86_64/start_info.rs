// SPDX-License-Identifier: GPL-2.0-only
//! What the bootloader tells a kernel that it starts with PVH: the command
//! line, the ACPI tables and the memory map. Linux counterpart:
//! `include/xen/interface/hvm/start_info.h` and `init_pvh_bootparams`
//! (`arch/x86/platform/pvh/enlighten.c`).
//!
//! The bytes come from outside, so every length is checked.

use crate::arch::x86_64::layout::LINEAR_SIZE;
use crate::mm::addr::{PAGE_SIZE, PhysAddr, PhysRange};
use crate::mm::memblock::{Memblock, MemblockError};

/// `XEN_HVM_START_MAGIC_VALUE` (`start_info.h:86`).
pub const MAGIC: u32 = 0x336e_c578;
/// The size of `struct hvm_start_info` from version 1 on (`:108-126`).
pub const START_INFO_SIZE: usize = 56;
/// The size of `struct hvm_memmap_table_entry` (`:135-140`).
pub const MEMMAP_ENTRY_SIZE: usize = 24;

/// What an entry of the memory map is (`:94-97`). The numbers are those of an
/// E820 map.
pub const MEMMAP_RAM: u32 = 1;
pub const MEMMAP_RESERVED: u32 = 2;
/// ACPI tables in RAM.
pub const MEMMAP_ACPI: u32 = 3;
/// RAM that the firmware uses while the system sleeps.
pub const MEMMAP_NVS: u32 = 4;

/// Where the things are. All are physical addresses, and not checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartInfo {
    /// A string with a 0 at its end; 0 if there is none.
    pub cmdline: u64,
    /// ACPI's RSDP; 0 if there is none.
    pub rsdp: u64,
    pub memmap: u64,
    pub memmap_entries: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartInfoError {
    /// Something else than PVH has started the kernel.
    BadMagic,
    /// Version 0 has no memory map.
    TooOld,
    /// The structure ends too early.
    Short,
}

/// Reads the structure at the start of `bytes`.
pub fn parse_start_info(bytes: &[u8]) -> Result<StartInfo, StartInfoError> {
    let u32_at = |at| le_bytes(bytes, at).map(u32::from_le_bytes).ok_or(StartInfoError::Short);
    let u64_at = |at| le_bytes(bytes, at).map(u64::from_le_bytes).ok_or(StartInfoError::Short);
    if u32_at(0)? != MAGIC {
        return Err(StartInfoError::BadMagic);
    }
    if u32_at(4)? == 0 {
        return Err(StartInfoError::TooOld);
    }
    if bytes.len() < START_INFO_SIZE {
        return Err(StartInfoError::Short);
    }
    Ok(StartInfo { cmdline: u64_at(24)?, rsdp: u64_at(32)?, memmap: u64_at(40)?, memmap_entries: u32_at(48)? })
}

/// An entry of the memory map: the range and its type. A range that wraps
/// around the end of the address space is no range: it comes back empty.
pub fn memmap_entry(bytes: &[u8; MEMMAP_ENTRY_SIZE]) -> (PhysRange, u32) {
    let [a0, a1, a2, a3, a4, a5, a6, a7, s0, s1, s2, s3, s4, s5, s6, s7, t0, t1, t2, t3, ..] = *bytes;
    let start = PhysAddr::new(u64::from_le_bytes([a0, a1, a2, a3, a4, a5, a6, a7]));
    let size = u64::from_le_bytes([s0, s1, s2, s3, s4, s5, s6, s7]);
    (PhysRange::new(start, size).unwrap_or(PhysRange::EMPTY), u32::from_le_bytes([t0, t1, t2, t3]))
}

impl Memblock {
    /// Fills a memblock from the memory map, then reserves `reserve` and
    /// everything that the map does not call RAM, before anything can be
    /// allocated. So where two entries overlap, RAM loses, as in Linux
    /// (`e820__update_table`, `arch/x86/kernel/e820.c:344`).
    ///
    /// RAM is rounded in to whole pages. RAM past the end of the linear map is
    /// left out: the kernel could not reach it.
    pub fn from_memmap(
        entries: impl Iterator<Item = (PhysRange, u32)>,
        reserve: &[PhysRange],
    ) -> Result<Memblock, MemblockError> {
        let mut mb = Memblock::new();
        for (range, kind) in entries {
            if kind == MEMMAP_RAM {
                let end = range.end().min(PhysAddr::new(LINEAR_SIZE)).align_down(PAGE_SIZE);
                let usable = range.start().align_up(PAGE_SIZE).and_then(|start| PhysRange::from_bounds(start, end));
                mb.add(usable.unwrap_or(PhysRange::EMPTY))?;
            } else {
                mb.reserve(range)?;
            }
        }
        if mb.memory().is_empty() {
            return Err(MemblockError::NoMemory);
        }
        for &r in reserve {
            mb.reserve(r)?;
        }
        Ok(mb)
    }
}

/// The `N` bytes at `at`, if they are there.
fn le_bytes<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(start: u64, end: u64) -> PhysRange {
        PhysRange::from_bounds(PhysAddr::new(start), PhysAddr::new(end)).unwrap()
    }

    fn start_info(magic: u32, version: u32) -> Vec<u8> {
        let mut b = Vec::new();
        for word in [magic, version, 0, 0] {
            b.extend(word.to_le_bytes());
        }
        for address in [0, 0x2_0000, 0xf_52c0, 0x9_1000_u64] {
            b.extend(address.to_le_bytes());
        }
        b.extend(7_u32.to_le_bytes());
        b.extend([0; 4]);
        b
    }

    fn entry(start: u64, size: u64, kind: u32) -> [u8; MEMMAP_ENTRY_SIZE] {
        let mut b = [0xff; MEMMAP_ENTRY_SIZE];
        b[..8].copy_from_slice(&start.to_le_bytes());
        b[8..16].copy_from_slice(&size.to_le_bytes());
        b[16..20].copy_from_slice(&kind.to_le_bytes());
        b
    }

    fn memblock(entries: &[(u64, u64, u32)], reserve: &[PhysRange]) -> Result<Memblock, MemblockError> {
        Memblock::from_memmap(entries.iter().map(|&(start, size, kind)| memmap_entry(&entry(start, size, kind))), reserve)
    }

    #[test]
    fn start_info_fields() {
        let bytes = start_info(MAGIC, 1);
        assert_eq!(bytes.len(), START_INFO_SIZE);
        let want = StartInfo { cmdline: 0x2_0000, rsdp: 0xf_52c0, memmap: 0x9_1000, memmap_entries: 7 };
        assert_eq!(parse_start_info(&bytes), Ok(want));
        assert_eq!(parse_start_info(&start_info(MAGIC, 2)), Ok(want), "later versions only add fields");
    }

    #[test]
    fn bad_start_infos() {
        assert_eq!(parse_start_info(&start_info(0x2bad_b002, 1)), Err(StartInfoError::BadMagic));
        assert_eq!(parse_start_info(&start_info(MAGIC, 0)), Err(StartInfoError::TooOld));
        let bytes = start_info(MAGIC, 1);
        for len in 0..START_INFO_SIZE {
            assert_eq!(parse_start_info(&bytes[..len]), Err(StartInfoError::Short), "{len} bytes");
        }
    }

    #[test]
    fn ram_below_640_kib_and_from_1_mib() {
        let image = r(0x100_0000, 0x200_0000);
        let m = memblock(
            &[
                (0, 0x9_fc00, MEMMAP_RAM),
                (0x9_fc00, 0x400, MEMMAP_RESERVED),
                (0xf_0000, 0x1_0000, MEMMAP_RESERVED),
                (0x10_0000, 0x1fed_f000, MEMMAP_RAM),
                (0x1ffd_f000, 0x2_1000, MEMMAP_RESERVED),
            ],
            &[r(0, 0x10_0000), image],
        )
        .unwrap();
        assert_eq!(m.memory(), &[r(0, 0x9_f000), r(0x10_0000, 0x1ffd_f000)]);
        assert_eq!(
            m.free_ranges().collect::<Vec<_>>(),
            vec![r(0x10_0000, 0x100_0000), r(0x200_0000, 0x1ffd_f000)],
            "nothing below 1 MiB"
        );
    }

    #[test]
    fn overlapping_and_unsorted_ranges() {
        let m = memblock(
            &[
                (0x80_0000, 0x40_0000, MEMMAP_RAM),
                (0x10_0000, 0x80_0000, MEMMAP_RAM),
                // ACPI tables in the middle of what another entry calls RAM:
                // they win, as in Linux (`e820__update_table`, `e820.c:344`).
                (0x40_0800, 0x1000, MEMMAP_ACPI),
            ],
            &[],
        )
        .unwrap();
        assert_eq!(m.memory(), &[r(0x10_0000, 0xc0_0000)]);
        assert_eq!(m.free_ranges().collect::<Vec<_>>(), vec![r(0x10_0000, 0x40_0800), r(0x40_1800, 0xc0_0000)]);
    }

    #[test]
    fn a_range_that_wraps_is_left_out() {
        let wraps = (u64::MAX - 0xfff, 0x2000, MEMMAP_RAM);
        assert_eq!(memmap_entry(&entry(wraps.0, wraps.1, wraps.2)), (PhysRange::EMPTY, MEMMAP_RAM));
        let m = memblock(&[wraps, (0x10_0000, 0x10_0000, MEMMAP_RAM)], &[]).unwrap();
        assert_eq!(m.memory(), &[r(0x10_0000, 0x20_0000)]);
        assert!(matches!(memblock(&[wraps], &[]), Err(MemblockError::NoMemory)));
    }

    #[test]
    fn ram_past_the_linear_map_is_left_out() {
        let m = memblock(&[(0x10_0000, 0x10_0000, MEMMAP_RAM), (LINEAR_SIZE - 0x1000, 0x3000, MEMMAP_RAM)], &[]).unwrap();
        assert_eq!(m.memory(), &[r(0x10_0000, 0x20_0000), r(LINEAR_SIZE - 0x1000, LINEAR_SIZE)]);
        assert!(matches!(memblock(&[(LINEAR_SIZE, 0x1000, MEMMAP_RAM)], &[]), Err(MemblockError::NoMemory)));
    }
}
