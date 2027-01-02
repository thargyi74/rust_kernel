// SPDX-License-Identifier: GPL-2.0-only
//! The tables that tell the CPU about segments, stacks and exception
//! handlers: GDT, TSS and IDT. Linux counterpart: `cpu_init`
//! (`arch/x86/kernel/cpu/common.c`), `arch/x86/kernel/idt.c` and
//! `struct x86_hw_tss` (`arch/x86/include/asm/processor.h:326-344`).

use super::entry::exception_entry;
use super::paging::boot_stack_top;
use core::arch::asm;
use core::cell::UnsafeCell;
use core::mem::{offset_of, size_of};
use klib::arch::x86_64::desc::{
    GDT_ENTRIES, KERNEL_CS, KERNEL_DS, TSS_SELECTOR, USER_CS, USER_DS, code_segment, data_segment, gate, tss_segment,
};
use klib::arch::x86_64::fault::{BREAKPOINT, DEBUG, DOUBLE_FAULT, MACHINE_CHECK, NMI, NR_EXCEPTIONS, OVERFLOW};

/// The task-state segment: only the stacks in it are used.
#[repr(C, packed(4))]
struct Tss {
    reserved1: u32,
    /// The stack for an exception in user mode.
    rsp0: u64,
    rsp1: u64,
    rsp2: u64,
    reserved2: u64,
    /// The stacks that an IDT entry can ask for by number, from 1 on.
    ist: [u64; 7],
    reserved3: u64,
    reserved4: u16,
    /// Where the map of allowed I/O ports starts.
    io_map: u16,
}

const _: () = assert!(size_of::<Tss>() == 104 && offset_of!(Tss, ist) == 36 && offset_of!(Tss, io_map) == 102);

/// The size of an exception stack (Linux `EXCEPTION_STKSZ`,
/// `page_64_types.h`).
const IST_STACK_SIZE: usize = 16 << 10;

// The exceptions with a stack of their own, as in Linux (`idt.c:84-115`). They
// can come at a moment when the normal stack cannot be trusted.
const IST_DOUBLE_FAULT: u8 = 1;
const IST_NMI: u8 = 2;
const IST_DEBUG: u8 = 3;
const IST_MACHINE_CHECK: u8 = 4;
const IST_STACKS: usize = 4;

#[repr(C, align(4096))]
struct IstStacks([[u8; IST_STACK_SIZE]; IST_STACKS]);

/// What one CPU has for itself.
#[repr(C, align(64))]
struct CpuTables {
    gdt: [u64; GDT_ENTRIES],
    tss: Tss,
}

impl CpuTables {
    const EMPTY: CpuTables = CpuTables {
        gdt: [0; GDT_ENTRIES],
        tss: Tss {
            reserved1: 0,
            rsp0: 0,
            rsp1: 0,
            rsp2: 0,
            reserved2: 0,
            ist: [0; 7],
            reserved3: 0,
            reserved4: 0,
            io_map: 0,
        },
    };
}

/// Memory that the CPU itself uses. Rust code writes it once, before the CPU
/// is told about it.
struct ForCpu<T>(UnsafeCell<T>);

// SAFETY: `init_boot_cpu` is the only code that touches the content, once, on
// the boot CPU and before any other CPU runs. After that only the CPUs use it.
unsafe impl<T> Sync for ForCpu<T> {}

static BOOT_TABLES: ForCpu<CpuTables> = ForCpu(UnsafeCell::new(CpuTables::EMPTY));
static BOOT_IST: ForCpu<IstStacks> = ForCpu(UnsafeCell::new(IstStacks([[0; IST_STACK_SIZE]; IST_STACKS])));

#[repr(C, align(4096))]
struct Idt([[u64; 2]; 256]);

/// All CPUs use the same one. An entry that is 0 is no entry: its vector gives
/// a general protection fault.
static IDT: ForCpu<Idt> = ForCpu(UnsafeCell::new(Idt([[0; 2]; 256])));

/// What `lgdt` and `lidt` read.
#[repr(C, packed)]
struct TablePointer {
    /// The offset of the last byte.
    limit: u16,
    base: u64,
}

/// Gives the boot CPU its GDT, TSS and IDT. Called once, before all other Rust
/// code.
pub(super) fn init_boot_cpu() {
    fill_idt();
    let ist = BOOT_IST.0.get() as u64;
    // SAFETY: only this CPU runs, and it has no TSS yet. The tables and the
    // stacks live forever and belong to it alone.
    unsafe { load_tables(BOOT_TABLES.0.get(), ist, boot_stack_top()) };
}

/// Writes the gates of the CPU's own exceptions.
fn fill_idt() {
    let idt: *mut [[u64; 2]; 256] = IDT.0.get().cast();
    for vector in 0..NR_EXCEPTIONS as u8 {
        let ist = match vector {
            DOUBLE_FAULT => IST_DOUBLE_FAULT,
            NMI => IST_NMI,
            DEBUG => IST_DEBUG,
            MACHINE_CHECK => IST_MACHINE_CHECK,
            _ => 0,
        };
        // A program may raise only these two with `int3` and `int 4`.
        let user = matches!(vector, BREAKPOINT | OVERFLOW);
        let entry = gate(exception_entry(vector), ist, user);
        // SAFETY: the index is below 256. No CPU uses the table yet, so this
        // is the only access.
        unsafe { (&raw mut (*idt)[usize::from(vector)]).write(entry) };
    }
}

/// Fills `tables`, and makes this CPU use them and the IDT.
///
/// # Safety
///
/// - This CPU has loaded no TSS yet, and its `CS` and `SS` are the kernel's
///   selectors.
/// - `tables` and the [`IST_STACKS`] stacks from `ist` up are mapped, live
///   forever, and no other CPU uses them.
unsafe fn load_tables(tables: *mut CpuTables, ist: u64, rsp0: u64) {
    let tss_at = tables as u64 + offset_of!(CpuTables, tss) as u64;
    let mut new = CpuTables::EMPTY;
    new.gdt[usize::from(KERNEL_CS) / 8] = code_segment(false);
    new.gdt[usize::from(KERNEL_DS) / 8] = data_segment(false);
    new.gdt[usize::from(USER_DS) / 8] = data_segment(true);
    new.gdt[usize::from(USER_CS) / 8] = code_segment(true);
    let [low, high] = tss_segment(tss_at, size_of::<Tss>() as u32 - 1);
    new.gdt[usize::from(TSS_SELECTOR) / 8] = low;
    new.gdt[usize::from(TSS_SELECTOR) / 8 + 1] = high;
    let mut tops = [0; 7];
    for (i, top) in tops.iter_mut().take(IST_STACKS).enumerate() {
        // Stacks grow down, so the top is the end.
        *top = ist + ((i + 1) * IST_STACK_SIZE) as u64;
    }
    new.tss.rsp0 = rsp0;
    new.tss.ist = tops;
    // Past the end of the segment: no program may use any I/O port.
    new.tss.io_map = size_of::<Tss>() as u16;
    // SAFETY: the caller gives the memory to this CPU alone.
    unsafe { tables.write(new) };

    let gdt = TablePointer { limit: (GDT_ENTRIES * 8 - 1) as u16, base: tables as u64 };
    let idt = TablePointer { limit: (size_of::<Idt>() - 1) as u16, base: IDT.0.get() as u64 };
    // SAFETY: both pointers describe complete tables that live forever. The
    // kernel's two segments are the same in the old and the new GDT, so `CS`
    // and `SS` stay right. `ltr` marks the TSS as used in the new GDT, which is
    // writable. Every gate leads to an entry in `entry.rs`.
    unsafe {
        asm!(
            "lgdt [{gdt}]",
            "lidt [{idt}]",
            "ltr {tss:x}",
            gdt = in(reg) &raw const gdt,
            idt = in(reg) &raw const idt,
            tss = in(reg) TSS_SELECTOR,
            options(nostack, preserves_flags),
        )
    };
}
