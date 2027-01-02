// SPDX-License-Identifier: GPL-2.0-only
//! The ELF64 file checks and the list of segments to load. Linux
//! counterpart: `fs/binfmt_elf.c`, `load_elf_binary` (`:829-1376`), with
//! the constants of `include/uapi/linux/elf.h` and `elf-em.h`.

use crate::mm::layout::MMAP_MIN_ADDR;
use crate::mm::vma::Prot;
use crate::uapi::errno::{EINVAL, ENOEXEC};
use alloc::vec::Vec;

/// `e_ident` values (`elf.h:371`, `:375`, `:379`).
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const EV_CURRENT: u8 = 1;
/// `e_type` of an executable at a fixed address (`elf.h:74`).
const ET_EXEC: u16 = 2;
/// `e_type` of a file that runs at any address (`elf.h:75`): a static PIE,
/// or a shared library.
const ET_DYN: u16 = 3;
/// Segment types (`elf.h:29-34`).
pub const PT_LOAD: u32 = 1;
pub const PT_INTERP: u32 = 3;
/// Segment flags (`elf.h:253-255`).
pub const PF_X: u32 = 0x1;
pub const PF_W: u32 = 0x2;
pub const PF_R: u32 = 0x4;
/// `sizeof(struct elf64_hdr)` and `sizeof(struct elf64_phdr)`.
const EHDR_SIZE: usize = 64;
pub const PHDR_SIZE: usize = 56;
/// The largest program-header table Linux reads (`binfmt_elf.c:533-534`).
const MAX_PHDRS_BYTES: usize = 65536;
/// The largest `p_align` of a position-independent file (64 KiB, for arm64's
/// largest page size). The base address is a multiple of it.
const MAX_ALIGN: u64 = 0x1_0000;
const PAGE_MASK: u64 = 0xfff;

/// One `PT_LOAD` segment: `filesz` bytes from `offset` in the file go to
/// `vaddr`, and the rest of `memsz` is zero. The load bias is in `vaddr`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadSegment {
    pub vaddr: u64,
    pub memsz: u64,
    pub offset: u64,
    pub filesz: u64,
    pub prot: Prot,
}

/// What exec needs from a checked file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfImage {
    pub entry: u64,
    /// The user address of the program headers (`AT_PHDR`), or 0.
    pub phdr_addr: u64,
    pub phnum: u16,
    pub segments: Vec<LoadSegment>,
    /// The page-aligned end of the highest segment: the heap starts here.
    pub end: u64,
}

/// Why a file was refused. The checks run in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    BadMagic,
    NotElf64,
    NotLittleEndian,
    BadVersion,
    NotExec,
    WrongMachine,
    BadPhdrs,
    Interpreter,
    BadAlign,
    BadSegment,
    Truncated,
    WriteExec,
    Overlap,
    NoSegments,
}

impl ElfError {
    /// The exec error: Linux gives `-EINVAL` for a segment that leaves the
    /// task size (`binfmt_elf.c:1226-1232`) and `-ENOEXEC` for the rest.
    pub fn errno(self) -> i64 {
        match self {
            ElfError::BadSegment => -EINVAL,
            _ => -ENOEXEC,
        }
    }
}

fn bytes<const N: usize>(f: &[u8], at: usize) -> Option<[u8; N]> {
    f.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u16_at(f: &[u8], at: usize) -> Option<u16> {
    bytes(f, at).map(u16::from_le_bytes)
}

fn u32_at(f: &[u8], at: usize) -> Option<u32> {
    bytes(f, at).map(u32::from_le_bytes)
}

fn u64_at(f: &[u8], at: usize) -> Option<u64> {
    bytes(f, at).map(u64::from_le_bytes)
}

/// Check `file`, a program for `machine` (`e_machine`, `elf-em.h`; the
/// architecture's `ELF_MACHINE`), and list its segments. Every page must lie in
/// `[MMAP_MIN_ADDR, task_size)`. Stricter than Linux (M4 plan, Decision 12):
/// no interpreter, no W+X segment and no two segments on one page.
///
/// An `ET_EXEC` file has fixed addresses. An `ET_DYN` file is moved so that
/// the page of its first segment lies at `dyn_base`, a multiple of 64 KiB
/// (the "load bias", `binfmt_elf.c:1073-1175`). It relocates itself when it
/// starts. The caller checks `entry`.
pub fn parse(file: &[u8], machine: u16, task_size: u64, dyn_base: u64) -> Result<ElfImage, ElfError> {
    use ElfError::*;
    if file.len() < EHDR_SIZE || file[..4] != *b"\x7fELF" {
        return Err(BadMagic);
    }
    if file[4] != ELFCLASS64 {
        return Err(NotElf64);
    }
    if file[5] != ELFDATA2LSB {
        return Err(NotLittleEndian);
    }
    // The header is 64 bytes long, so these reads cannot fail.
    let hdr16 = |at| u16_at(file, at).unwrap_or(0);
    if file[6] != EV_CURRENT || u32_at(file, 20) != Some(u32::from(EV_CURRENT)) {
        return Err(BadVersion);
    }
    let is_dyn = match hdr16(16) {
        ET_EXEC => false,
        ET_DYN => true,
        _ => return Err(NotExec),
    };
    if hdr16(18) != machine {
        return Err(WrongMachine);
    }
    let entry = u64_at(file, 24).unwrap_or(0);
    let phoff = u64_at(file, 32).unwrap_or(0);
    let phnum = hdr16(56);
    let table_len = PHDR_SIZE * usize::from(phnum);
    if usize::from(hdr16(54)) != PHDR_SIZE || table_len == 0 || table_len > MAX_PHDRS_BYTES {
        return Err(BadPhdrs);
    }
    let table = usize::try_from(phoff)
        .ok()
        .and_then(|start| file.get(start..start.checked_add(table_len)?))
        .ok_or(BadPhdrs)?;

    // `table_len` is a multiple of 56, so nothing is left over.
    let phdrs = table.as_chunks::<PHDR_SIZE>().0;
    if phdrs.iter().any(|ph| u32_at(ph, 0) == Some(PT_INTERP)) {
        return Err(Interpreter);
    }

    let mut segments: Vec<LoadSegment> = Vec::new();
    let mut phdr_addr = 0;
    let mut image_end = 0;
    // Where the first segment's page is in the file's own addresses, and
    // where it goes.
    let mut bias = (!is_dyn).then_some((0, 0));
    for ph in phdrs {
        let ph = &ph[..];
        // Each chunk is 56 bytes, so these reads cannot fail.
        let field = |at| u64_at(ph, at).unwrap_or(0);
        let (flags, offset, vaddr, filesz, memsz) = (
            u32_at(ph, 4).unwrap_or(0),
            field(8),
            field(16),
            field(32),
            field(40),
        );
        if u32_at(ph, 0) != Some(PT_LOAD) || memsz == 0 {
            continue;
        }
        if is_dyn && field(48) > MAX_ALIGN {
            return Err(BadAlign);
        }
        let (from, to) = *bias.get_or_insert((vaddr & !PAGE_MASK, dyn_base));
        // No wrap in either direction: a segment may lie below the first.
        let vaddr = if vaddr >= from {
            to.checked_add(vaddr - from)
        } else {
            to.checked_sub(from - vaddr)
        };
        let vaddr = vaddr.filter(|v| v & !PAGE_MASK >= MMAP_MIN_ADDR).ok_or(BadSegment)?;
        let end = vaddr.checked_add(memsz).filter(|&e| e <= task_size);
        let Some(end) = end.filter(|_| filesz <= memsz) else {
            return Err(BadSegment);
        };
        if offset
            .checked_add(filesz)
            .is_none_or(|e| e > file.len() as u64)
        {
            return Err(Truncated);
        }
        let prot = Prot {
            read: flags & PF_R != 0,
            write: flags & PF_W != 0,
            exec: flags & PF_X != 0,
        };
        if prot.write && prot.exec {
            return Err(WriteExec);
        }
        let first = vaddr & !PAGE_MASK;
        // `end <= task_size`, far below `u64::MAX`, so this cannot wrap.
        let last = (end + PAGE_MASK) & !PAGE_MASK;
        let pages = |s: &LoadSegment| {
            (
                s.vaddr & !PAGE_MASK,
                (s.vaddr + s.memsz + PAGE_MASK) & !PAGE_MASK,
            )
        };
        if segments
            .iter()
            .map(pages)
            .any(|(a, b)| first < b && a < last)
        {
            return Err(Overlap);
        }
        // Linux's rule (`binfmt_elf.c:1209-1213`).
        if offset <= phoff && phoff < offset + filesz {
            phdr_addr = phoff - offset + vaddr;
        }
        image_end = image_end.max(last);
        segments.push(LoadSegment {
            vaddr,
            memsz,
            offset,
            filesz,
            prot,
        });
    }
    // There is a bias as soon as there is a segment.
    let Some((from, to)) = bias.filter(|_| !segments.is_empty()) else {
        return Err(NoSegments);
    };
    Ok(ElfImage {
        entry: entry.wrapping_sub(from).wrapping_add(to),
        phdr_addr,
        phnum,
        segments,
        end: image_end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::aarch64::ELF_MACHINE;
    use alloc::vec;
    use alloc::vec::Vec;

    const TASK: u64 = 0x4000_0000;
    const BASE: u64 = 0x1000_0000;
    const FILE_LEN: usize = 0x2000;

    #[derive(Clone, Copy)]
    struct Ph {
        ty: u32,
        flags: u32,
        offset: u64,
        vaddr: u64,
        filesz: u64,
        memsz: u64,
        align: u64,
    }

    /// One RX `PT_LOAD` at 0x40_0000 holding the start of the file.
    const RX: Ph = Ph {
        ty: PT_LOAD,
        flags: PF_R | PF_X,
        offset: 0,
        vaddr: 0x40_0000,
        filesz: 0x200,
        memsz: 0x200,
        align: 0x1000,
    };

    fn put(b: &mut [u8], at: usize, v: &[u8]) {
        b[at..at + v.len()].copy_from_slice(v);
    }

    /// A minimal valid file: the header, then `phdrs` at offset 64, padded
    /// to `FILE_LEN` bytes.
    fn elf(phdrs: &[Ph]) -> Vec<u8> {
        typed(ET_EXEC, 0x40_0078, phdrs)
    }

    /// The same, with another `e_type` and entry point.
    fn typed(e_type: u16, entry: u64, phdrs: &[Ph]) -> Vec<u8> {
        let mut b = vec![0u8; FILE_LEN];
        put(&mut b, 0, b"\x7fELF");
        b[4] = 2; // ELFCLASS64
        b[5] = 1; // ELFDATA2LSB
        b[6] = 1; // EV_CURRENT
        put(&mut b, 16, &e_type.to_le_bytes());
        put(&mut b, 18, &183u16.to_le_bytes()); // EM_AARCH64
        put(&mut b, 20, &1u32.to_le_bytes()); // e_version
        put(&mut b, 24, &entry.to_le_bytes()); // e_entry
        put(&mut b, 32, &64u64.to_le_bytes()); // e_phoff
        put(&mut b, 52, &64u16.to_le_bytes()); // e_ehsize
        put(&mut b, 54, &56u16.to_le_bytes()); // e_phentsize
        put(&mut b, 56, &(phdrs.len() as u16).to_le_bytes()); // e_phnum
        for (i, p) in phdrs.iter().enumerate() {
            let at = 64 + 56 * i;
            put(&mut b, at, &p.ty.to_le_bytes());
            put(&mut b, at + 4, &p.flags.to_le_bytes());
            put(&mut b, at + 8, &p.offset.to_le_bytes());
            put(&mut b, at + 16, &p.vaddr.to_le_bytes());
            put(&mut b, at + 24, &p.vaddr.to_le_bytes());
            put(&mut b, at + 32, &p.filesz.to_le_bytes());
            put(&mut b, at + 40, &p.memsz.to_le_bytes());
            put(&mut b, at + 48, &p.align.to_le_bytes());
        }
        b
    }

    fn err(file: &[u8]) -> ElfError {
        parse(file, ELF_MACHINE, TASK, BASE).unwrap_err()
    }

    fn one(p: Ph) -> ElfError {
        err(&elf(&[p]))
    }

    #[test]
    fn minimal_exec_parses() {
        let img = parse(&elf(&[RX]), ELF_MACHINE, TASK, BASE).unwrap();
        assert_eq!(img.entry, 0x40_0078);
        assert_eq!(img.phnum, 1);
        assert_eq!(img.segments.len(), 1);
        let s = &img.segments[0];
        assert_eq!(
            (s.vaddr, s.memsz, s.offset, s.filesz),
            (0x40_0000, 0x200, 0, 0x200)
        );
        assert_eq!(
            s.prot,
            Prot {
                read: true,
                write: false,
                exec: true
            }
        );
    }

    #[test]
    fn bad_magic() {
        let mut f = elf(&[RX]);
        f[1] = b'X';
        assert_eq!(err(&f), ElfError::BadMagic);
        assert_eq!(err(&f[..63]), ElfError::BadMagic);
    }

    #[test]
    fn class_32() {
        let mut f = elf(&[RX]);
        f[4] = 1;
        assert_eq!(err(&f), ElfError::NotElf64);
    }

    #[test]
    fn big_endian() {
        let mut f = elf(&[RX]);
        f[5] = 2;
        assert_eq!(err(&f), ElfError::NotLittleEndian);
    }

    #[test]
    fn bad_version() {
        let mut f = elf(&[RX]);
        f[6] = 0;
        assert_eq!(err(&f), ElfError::BadVersion);
        let mut f = elf(&[RX]);
        put(&mut f, 20, &2u32.to_le_bytes());
        assert_eq!(err(&f), ElfError::BadVersion);
    }

    #[test]
    fn other_types_are_refused() {
        // ET_NONE, ET_REL, ET_CORE.
        for e_type in [0, 1, 4] {
            assert_eq!(err(&typed(e_type, 0, &[RX])), ElfError::NotExec);
        }
    }

    /// A static PIE as busybox is one: text at 0, data on a later page.
    const PIE_TEXT: Ph = Ph { vaddr: 0, align: 0x1_0000, ..RX };
    const PIE_DATA: Ph = Ph {
        flags: PF_R | PF_W,
        offset: 0x1010,
        vaddr: 0x2_1010,
        filesz: 0x20,
        memsz: 0x1ff1,
        ..PIE_TEXT
    };

    #[test]
    fn et_dyn_at_two_bases() {
        let f = typed(ET_DYN, 0x78, &[PIE_TEXT, PIE_DATA]);
        for base in [0x1000_0000, 0x2000_0000] {
            let img = parse(&f, ELF_MACHINE, TASK, base).unwrap();
            assert_eq!((img.entry, img.phdr_addr, img.phnum), (base + 0x78, base + 0x40, 2));
            // 0x2_1010 + 0x1ff1 = 0x2_3001: one byte on the last page.
            assert_eq!(img.end, base + 0x2_4000);
            let at: Vec<_> = img.segments.iter().map(|s| (s.vaddr, s.memsz, s.offset, s.filesz)).collect();
            assert_eq!(at, [(base, 0x200, 0, 0x200), (base + 0x2_1010, 0x1ff1, 0x1010, 0x20)]);
        }
        // The page of the first segment goes to the base, wherever it was.
        let text = Ph { vaddr: 0x7_0010, ..PIE_TEXT };
        let img = parse(&typed(ET_DYN, 0x7_0078, &[text]), ELF_MACHINE, TASK, BASE).unwrap();
        assert_eq!((img.segments[0].vaddr, img.entry, img.end), (BASE + 0x10, BASE + 0x78, BASE + 0x1000));
        assert_eq!(img.phdr_addr, BASE + 0x50);
        // Without the program headers in memory, there is no address to move.
        let text = Ph { offset: 0x1000, ..PIE_TEXT };
        assert_eq!(parse(&typed(ET_DYN, 0, &[text]), ELF_MACHINE, TASK, BASE).unwrap().phdr_addr, 0);
    }

    #[test]
    fn et_dyn_with_interp_is_refused() {
        let interp = Ph { ty: PT_INTERP, offset: 0x100, vaddr: 0x100, filesz: 0x10, memsz: 0x10, ..PIE_TEXT };
        assert_eq!(err(&typed(ET_DYN, 0x78, &[interp, PIE_TEXT])), ElfError::Interpreter);
    }

    #[test]
    fn et_dyn_past_task_size_is_refused() {
        let room = TASK - BASE;
        let data = |vaddr| Ph { offset: 0, filesz: 0, memsz: 0x1000, vaddr, ..PIE_DATA };
        let file = |vaddr| typed(ET_DYN, 0x78, &[PIE_TEXT, data(vaddr)]);
        assert_eq!(parse(&file(room - 0x1000), ELF_MACHINE, TASK, BASE).unwrap().end, TASK);
        for vaddr in [room - 0xfff, room, TASK, u64::MAX - 0x1000, u64::MAX] {
            assert_eq!(err(&file(vaddr)), ElfError::BadSegment, "{vaddr:#x}");
        }
        assert_eq!(err(&file(0)), ElfError::Overlap);
    }

    /// Page 0 and its neighbors are never mapped, so a null pointer in the
    /// kernel cannot reach a program's memory. The load bias must not help.
    #[test]
    fn low_addresses_are_refused() {
        assert_eq!(one(Ph { vaddr: 0, ..RX }), ElfError::BadSegment);
        assert_eq!(one(Ph { vaddr: 0xffff, filesz: 1, memsz: 1, ..RX }), ElfError::BadSegment);
        assert!(parse(&elf(&[Ph { vaddr: 0x1_0000, ..RX }]), ELF_MACHINE, TASK, BASE).is_ok());
        // The first segment goes to the base, so this one lands on page 0.
        let first = Ph { vaddr: BASE, ..PIE_TEXT };
        assert_eq!(err(&typed(ET_DYN, 0, &[first, Ph { vaddr: 0, ..PIE_DATA }])), ElfError::BadSegment);
    }

    #[test]
    fn et_dyn_alignment() {
        let f = |align| typed(ET_DYN, 0x78, &[PIE_TEXT, Ph { align, ..PIE_DATA }]);
        for align in [0, 1, 0x1000, 0x1_0000] {
            assert!(parse(&f(align), ELF_MACHINE, TASK, BASE).is_ok(), "{align:#x}");
        }
        for align in [0x1_0001, 0x2_0000, 0x20_0000, u64::MAX] {
            assert_eq!(err(&f(align)), ElfError::BadAlign, "{align:#x}");
        }
        // A fixed address is what it is.
        assert!(parse(&elf(&[Ph { align: 0x20_0000, ..RX }]), ELF_MACHINE, TASK, BASE).is_ok());
    }

    #[test]
    fn et_exec_ignores_the_base() {
        let data = Ph { flags: PF_R | PF_W, vaddr: 0x40_1000, memsz: 0x1001, ..RX };
        // The end is the highest one, not the last one in the table.
        for phdrs in [[RX, data], [data, RX]] {
            let img = parse(&elf(&phdrs), ELF_MACHINE, TASK, BASE).unwrap();
            assert_eq!(img, parse(&elf(&phdrs), ELF_MACHINE, TASK, 0x2000_0000).unwrap());
            assert_eq!((img.entry, img.end), (0x40_0078, 0x40_3000));
        }
    }

    #[test]
    fn wrong_machine() {
        let mut f = elf(&[RX]);
        put(&mut f, 18, &62u16.to_le_bytes()); // EM_X86_64
        assert_eq!(parse(&f, 183, TASK, BASE), Err(ElfError::WrongMachine));
        assert!(parse(&f, 62, TASK, BASE).is_ok());
        assert_eq!(parse(&elf(&[RX]), 62, TASK, BASE), Err(ElfError::WrongMachine));
    }

    #[test]
    fn phentsize_not_56() {
        let mut f = elf(&[RX]);
        put(&mut f, 54, &64u16.to_le_bytes());
        assert_eq!(err(&f), ElfError::BadPhdrs);
    }

    #[test]
    fn phnum_0() {
        assert_eq!(err(&elf(&[])), ElfError::BadPhdrs);
    }

    #[test]
    fn phnum_too_big() {
        let mut f = elf(&[RX]);
        put(&mut f, 56, &1171u16.to_le_bytes()); // 56 * 1171 = 65576
        assert_eq!(err(&f), ElfError::BadPhdrs);
    }

    #[test]
    fn phoff_past_end() {
        let mut f = elf(&[RX]);
        put(&mut f, 32, &((FILE_LEN - 55) as u64).to_le_bytes());
        assert_eq!(err(&f), ElfError::BadPhdrs);
    }

    #[test]
    fn phoff_overflow() {
        let mut f = elf(&[RX]);
        put(&mut f, 32, &(u64::MAX - 8).to_le_bytes());
        assert_eq!(err(&f), ElfError::BadPhdrs);
    }

    #[test]
    fn interp_is_refused() {
        let interp = Ph {
            ty: PT_INTERP,
            flags: PF_R,
            offset: 0x100,
            vaddr: 0x40_0100,
            filesz: 0x10,
            memsz: 0x10,
            align: 1,
        };
        assert_eq!(err(&elf(&[RX, interp])), ElfError::Interpreter);
    }

    #[test]
    fn filesz_over_memsz() {
        assert_eq!(
            one(Ph {
                filesz: 0x201,
                ..RX
            }),
            ElfError::BadSegment
        );
    }

    #[test]
    fn vaddr_overflow() {
        assert_eq!(
            one(Ph {
                vaddr: u64::MAX - 10,
                filesz: 0,
                memsz: 100,
                ..RX
            }),
            ElfError::BadSegment
        );
    }

    #[test]
    fn segment_past_task_size() {
        assert_eq!(
            one(Ph {
                vaddr: TASK - 0x1000,
                filesz: 0,
                memsz: 0x2000,
                ..RX
            }),
            ElfError::BadSegment
        );
    }

    #[test]
    fn file_part_past_end() {
        assert_eq!(
            one(Ph {
                offset: 0x1f00,
                filesz: 0x101,
                memsz: 0x200,
                ..RX
            }),
            ElfError::Truncated
        );
        assert_eq!(
            one(Ph {
                offset: u64::MAX,
                filesz: 2,
                memsz: 2,
                ..RX
            }),
            ElfError::Truncated
        );
    }

    #[test]
    fn wx_is_refused() {
        assert_eq!(
            one(Ph {
                flags: PF_R | PF_W | PF_X,
                ..RX
            }),
            ElfError::WriteExec
        );
    }

    #[test]
    fn overlapping_pages_are_refused() {
        // A data segment that starts on the text segment's last page.
        let data = Ph {
            flags: PF_R | PF_W,
            offset: 0x1000,
            vaddr: 0x40_0f00,
            filesz: 0x10,
            memsz: 0x10,
            ..RX
        };
        assert_eq!(err(&elf(&[RX, data])), ElfError::Overlap);
        // On the next page it is fine.
        let data = Ph {
            vaddr: 0x40_1000,
            ..data
        };
        assert_eq!(parse(&elf(&[RX, data]), ELF_MACHINE, TASK, BASE).unwrap().segments.len(), 2);
    }

    #[test]
    fn no_load_is_refused() {
        let note = Ph { ty: 4, ..RX }; // PT_NOTE
        assert_eq!(err(&elf(&[note])), ElfError::NoSegments);
    }

    #[test]
    fn errno_mapping() {
        assert_eq!(ElfError::BadSegment.errno(), -22);
        assert_eq!(ElfError::BadMagic.errno(), -8);
        assert_eq!(ElfError::Interpreter.errno(), -8);
    }

    #[test]
    fn phdr_addr_inside_first_segment() {
        assert_eq!(parse(&elf(&[RX]), ELF_MACHINE, TASK, BASE).unwrap().phdr_addr, 0x40_0040);
    }

    #[test]
    fn phdr_addr_absent_is_0() {
        let text = Ph {
            offset: 0x1000,
            vaddr: 0x40_1000,
            ..RX
        };
        assert_eq!(parse(&elf(&[text]), ELF_MACHINE, TASK, BASE).unwrap().phdr_addr, 0);
    }
}
