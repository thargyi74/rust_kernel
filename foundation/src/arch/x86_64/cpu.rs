// SPDX-License-Identifier: GPL-2.0-only
//! Registers of the CPU, its I/O ports, and the block of data that each CPU
//! finds through `GS`. Linux counterpart: `arch/x86/include/asm/msr.h`,
//! `special_insns.h`, `shared/io.h` and `percpu.h`.

use core::arch::asm;
use core::mem::offset_of;
use core::sync::atomic::AtomicU64;
use klib::arch::x86_64::cpuid::{Features, read_features};
use klib::cpumask::NR_CPUS;

// Model-specific registers (`msr-index.h:10-17`, `:127`).
pub(super) const MSR_EFER: u32 = 0xc000_0080;
pub(super) const MSR_GS_BASE: u32 = 0xc000_0101;
pub(super) const MSR_KERNEL_GS_BASE: u32 = 0xc000_0102;
const MSR_ARCH_CAPABILITIES: u32 = 0x10a;

// Bits of EFER (`msr-index.h`): `syscall`, 64-bit mode on and active, NX.
const EFER_SCE: u64 = 1 << 0;
pub(super) const EFER_LME: u64 = 1 << 8;
const EFER_LMA: u64 = 1 << 10;
pub(super) const EFER_NX: u64 = 1 << 11;

/// `EFER` while the kernel runs.
pub(super) const EFER: u64 = EFER_SCE | EFER_LME | EFER_LMA | EFER_NX;

/// `CR0` while the kernel runs (Linux `CR0_STATE`,
/// `arch/x86/include/uapi/asm/processor-flags.h:179`): PE, MP, NE, WP and PG.
/// Linux also sets AM, which lets a program ask for alignment faults (M8 plan,
/// Decision 13). Bit 4 is always 1.
pub(super) const CR0: u64 = (1 << 0) | (1 << 1) | (1 << 5) | (1 << 16) | (1 << 31);

/// `CR4` while the kernel runs (`processor-flags.h:95-134`): PAE, PGE,
/// OSFXSR, OSXMMEXCPT, UMIP, SMEP and SMAP.
pub(super) const CR4: u64 = (1 << 5) | (1 << 7) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 20) | (1 << 21);

/// `DR7` with every hardware breakpoint off; bit 10 is always 1.
const DR7_OFF: u64 = 0x400;

const _: () = assert!(CR0 == 0x8001_0023 && CR4 == 0x30_0ea0 && EFER == 0xd01);

/// What a CPU finds at its `GS` base while it runs kernel code. The entry code
/// uses the fields by their offsets.
#[repr(C, align(64))]
pub(super) struct CpuLocal {
    /// The CPU's number. The block of CPU 0 is right from the start, when all
    /// of them are 0.
    pub cpu: AtomicU64,
    /// Where the kernel stack of the running task starts.
    pub kernel_sp: AtomicU64,
    /// Where `syscall` keeps the program's stack pointer for a moment.
    pub user_sp: AtomicU64,
}

pub(super) static CPU_LOCAL: [CpuLocal; NR_CPUS] =
    [const { CpuLocal { cpu: AtomicU64::new(0), kernel_sp: AtomicU64::new(0), user_sp: AtomicU64::new(0) } }; NR_CPUS];

/// This CPU's number. User mode cannot change the kernel's `GS` base.
pub(crate) fn this_cpu() -> usize {
    let cpu: usize;
    // SAFETY: in the kernel, `GS` points at this CPU's `CpuLocal`, which
    // lives forever. The asm is not `pure`, so the compiler reads the number
    // again each time: after a task switch the answer may be another one.
    unsafe {
        asm!("mov {}, gs:[{}]", out(reg) cpu, const offset_of!(CpuLocal, cpu), options(nostack, preserves_flags, readonly))
    };
    cpu
}

/// Reads a model-specific register (`__rdmsr`, `msr.h`).
///
/// # Safety
///
/// This CPU has the register `msr`.
pub(super) unsafe fn rdmsr(msr: u32) -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: the caller vouches for the register. Those we read have no side
    // effects.
    unsafe { asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags)) };
    (u64::from(high) << 32) | u64::from(low)
}

/// Writes a model-specific register (`__wrmsrq`, `msr.h`).
///
/// # Safety
///
/// This CPU has the register `msr`, `v` is a good value for it, and the kernel
/// can go on with what it changes.
pub(super) unsafe fn wrmsr(msr: u32, v: u64) {
    // SAFETY: the caller vouches for the register and the value. The asm is a
    // compiler barrier (no `nomem`).
    unsafe { asm!("wrmsr", in("ecx") msr, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nostack, preserves_flags)) };
}

/// Asks the CPU about itself: `eax`, `ebx`, `ecx` and `edx` of this leaf.
pub(super) fn cpuid(leaf: u32, subleaf: u32) -> [u32; 4] {
    let (a, b, c, d): (u32, u64, u32, u32);
    // SAFETY: every 64-bit CPU has `cpuid`, and it changes only these four
    // registers. The compiler keeps `rbx` for itself, so it is put back.
    unsafe {
        asm!(
            "mov {b}, rbx",
            "cpuid",
            "xchg {b}, rbx",
            b = out(reg) b,
            inout("eax") leaf => a,
            inout("ecx") subleaf => c,
            out("edx") d,
            options(nomem, nostack, preserves_flags),
        )
    };
    [a, b as u32, c, d]
}

/// What this CPU can do.
pub(super) fn features() -> Features {
    read_features(cpuid, || {
        // SAFETY: `read_features` calls this only if `cpuid` has said that the
        // register exists.
        unsafe { rdmsr(MSR_ARCH_CAPABILITIES) }
    })
}

/// This CPU's name in the hardware: its APIC ID (Linux
/// `topology_get_logical_id`'s input). Leaf 11 has all 32 bits of it; an older
/// CPU has 8 bits in leaf 1.
pub(crate) fn hw_cpu_id() -> u64 {
    if cpuid(0, 0)[0] >= 11 {
        let [_, threads, _, id] = cpuid(11, 0);
        if threads != 0 {
            return u64::from(id);
        }
    }
    u64::from(cpuid(1, 0)[1] >> 24)
}

/// What kind of CPU this is: family, model and stepping as `cpuid` packs them.
pub(crate) fn cpu_model() -> u64 {
    u64::from(cpuid(1, 0)[0])
}

/// Reads one byte from an I/O port (`inb`, `shared/io.h`).
///
/// # Safety
///
/// A read of `port` has no effect that breaks the kernel.
pub(super) unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    // SAFETY: the caller vouches for the port. A port is not memory.
    unsafe { asm!("in al, dx", in("dx") port, out("al") v, options(nostack, preserves_flags)) };
    v
}

/// Writes one byte to an I/O port (`outb`).
///
/// # Safety
///
/// A write of `v` to `port` has no effect that breaks the kernel. A device that
/// writes to memory must write only where it may.
pub(super) unsafe fn outb(port: u16, v: u8) {
    // SAFETY: the caller vouches for the port and the value.
    unsafe { asm!("out dx, al", in("dx") port, in("al") v, options(nostack, preserves_flags)) };
}

/// Reads two bytes from an I/O port (`inw`).
///
/// # Safety
///
/// As for [`inb`].
pub(super) unsafe fn inw(port: u16) -> u16 {
    let v: u16;
    // SAFETY: the caller vouches for the port.
    unsafe { asm!("in ax, dx", in("dx") port, out("ax") v, options(nostack, preserves_flags)) };
    v
}

/// Writes two bytes to an I/O port (`outw`).
///
/// # Safety
///
/// As for [`outb`].
pub(super) unsafe fn outw(port: u16, v: u16) {
    // SAFETY: the caller vouches for the port and the value.
    unsafe { asm!("out dx, ax", in("dx") port, in("ax") v, options(nostack, preserves_flags)) };
}

/// The address of the last page fault.
pub(super) fn read_cr2() -> u64 {
    let v: u64;
    // SAFETY: reading CR2 has no side effects and touches no memory.
    unsafe { asm!("mov {}, cr2", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// Loads a top-level page table. The CPU forgets all translations that are not
/// global.
///
/// # Safety
///
/// `root` is a complete top-level table. It maps the running code, its stack
/// and everything else the kernel uses, and it stays as long as it is loaded.
pub(super) unsafe fn write_cr3(root: u64) {
    // SAFETY: the caller vouches for the table. The asm is a compiler barrier
    // (no `nomem`), so the writes to the tables come first.
    unsafe { asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)) };
}

/// Forgets this CPU's translation of the page at `va`, global or not.
pub(super) fn invlpg(va: u64) {
    // SAFETY: the next access walks the tables again. No memory changes. The
    // asm is a compiler barrier, so a write to the tables comes first.
    unsafe { asm!("invlpg [{}]", in(reg) va, options(nostack, preserves_flags)) };
}

/// Gives `CR0`, `CR4`, `EFER` and `DR7` the kernel's values, on every CPU
/// (Linux `cpu_init` and `setup_smep`, `setup_smap`, `setup_umip` in
/// `arch/x86/kernel/cpu/common.c`).
///
/// # Safety
///
/// The CPU has every feature that `klib::arch::x86_64::cpuid::missing` asks
/// for. Nothing in use is at a user address or on a page that user mode may
/// use.
pub(super) unsafe fn set_control_registers() {
    // SAFETY: the CPU has NX and `syscall` (caller); 64-bit mode stays on, and
    // no program runs yet that could use `syscall`.
    unsafe { wrmsr(MSR_EFER, EFER) };
    // SAFETY: as the caller says. Paging, PAE and 64-bit mode stay on. The
    // kernel writes to no page that is read-only in its tables. DR7 = 0x400
    // turns hardware breakpoints off.
    unsafe {
        asm!(
            "mov cr0, {cr0}",
            "mov cr4, {cr4}",
            "mov dr7, {dr7}",
            cr0 = in(reg) CR0,
            cr4 = in(reg) CR4,
            dr7 = in(reg) DR7_OFF,
            options(nostack, preserves_flags),
        )
    };
}

/// `CR0`, `CR4` and `EFER` as they are.
pub(super) fn control_registers() -> (u64, u64, u64) {
    let (cr0, cr4): (u64, u64);
    // SAFETY: reading control registers has no side effects.
    unsafe {
        asm!("mov {}, cr0", "mov {}, cr4", out(reg) cr0, out(reg) cr4, options(nomem, nostack, preserves_flags))
    };
    // SAFETY: every 64-bit CPU has EFER.
    (cr0, cr4, unsafe { rdmsr(MSR_EFER) })
}

/// The time-stamp counter (`rdtsc`, `asm/msr.h`).
pub(super) fn rdtsc() -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: reading the counter has no side effects and touches no memory.
    unsafe { asm!("rdtsc", out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags)) };
    (u64::from(high) << 32) | u64::from(low)
}
