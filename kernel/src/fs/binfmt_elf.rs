// SPDX-License-Identifier: GPL-2.0-only
//! Loading an ELF program into a new address space. Linux counterpart:
//! `load_elf_binary` (`fs/binfmt_elf.c:829`), with `elf_load` for each
//! segment and `create_elf_tables` for the stack (`klib::exec`).

use crate::fs::exec::ARG_MAX;
use crate::mm::mmap::AddressSpace;
use klib::arch::native::ELF_MACHINE;
use klib::elf::{ElfError, parse};
use klib::exec::{AuxInfo, StackError, build_initial_stack};
use klib::mm::addr::PAGE_SIZE;
use klib::mm::layout::{ELF_ET_DYN_BASE, STACK_SIZE, STACK_TOP, TASK_SIZE};
use klib::mm::vma::{Prot, Vma};
use klib::prandom::XorShift64;
use klib::uapi::errno::EINVAL;

/// The user stack's rights.
const STACK_PROT: Prot = Prot { read: true, write: true, exec: false };

/// Builds the address space of the program in `file`: an area for each
/// segment, with its file bytes written in; the stack area
/// `[STACK_TOP - STACK_SIZE, STACK_TOP)`; and the initial stack with `argv`,
/// `envp` and `filename` (`AT_EXECFN`), in at most `ARG_MAX` bytes. Only the
/// pages those writes touch are mapped: the rest (`.bss`, the stack below
/// the initial one) are demand-zero, mapped by the first fault on them
/// (`kernel::mm::memory`). Returns the space, the entry point and the new
/// `sp`. Nothing of the running task changes: the caller decides whether
/// to switch to it (the point of no return is in `exec_file`).
pub fn load_elf_binary(
    file: &[u8],
    filename: &[u8],
    argv: &[&[u8]],
    envp: &[&[u8]],
) -> Result<(AddressSpace, u64, u64), i64> {
    let elf = parse(file, ELF_MACHINE, TASK_SIZE, ELF_ET_DYN_BASE).map_err(ElfError::errno)?;
    // `BAD_ADDR(elf_entry)` (`binfmt_elf.c:1280-1283`): `parse` does not
    // check the entry point.
    if elf.entry >= TASK_SIZE {
        return Err(-EINVAL);
    }
    let mut mm = AddressSpace::new()?;
    for seg in &elf.segments {
        // `parse` checked that `vaddr + memsz` stays below `TASK_SIZE` and
        // that `offset + filesz` stays inside the file.
        let start = seg.vaddr & !(PAGE_SIZE - 1);
        let end = (seg.vaddr + seg.memsz).next_multiple_of(PAGE_SIZE);
        mm.add_vma(Vma { start, end, prot: seg.prot })?;
        mm.write(seg.vaddr, &file[seg.offset as usize..(seg.offset + seg.filesz) as usize])?;
    }
    // The heap starts right after the program (`binfmt_elf.c:1330`).
    mm.init_brk(elf.end);
    let stack_bottom = STACK_TOP - STACK_SIZE;
    mm.add_vma(Vma { start: stack_bottom, end: STACK_TOP, prot: STACK_PROT })?;

    // `AT_RANDOM`'s bytes. Nothing depends on them yet; the counter makes
    // them differ from run to run.
    let mut rng = XorShift64::new(foundation::time::read_counter() | 1);
    let mut random = [0u8; 16];
    random[..8].copy_from_slice(&rng.next_u64().to_le_bytes());
    random[8..].copy_from_slice(&rng.next_u64().to_le_bytes());
    let aux = AuxInfo { phdr: elf.phdr_addr, phnum: u64::from(elf.phnum), entry: elf.entry };
    let stack = build_initial_stack(STACK_TOP, ARG_MAX as u64, filename, argv, envp, &aux, &random)
        .map_err(StackError::errno)?;
    mm.write(stack.sp, &stack.bytes)?;
    Ok((mm, elf.entry, stack.sp))
}
