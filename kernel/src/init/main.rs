// SPDX-License-Identifier: GPL-2.0-only
//! Linux counterpart: `init/main.c`.

use crate::drivers::firmware::psci::psci_dt_init;
use crate::kernel::irq::irq_selftest;
use crate::kernel::pid::alloc_pid;
use crate::kernel::sched::core::sched_init;
use crate::kernel::sched::idle::cpu_startup_entry;
use crate::kernel::sched::kernel_thread;
use crate::kernel::sched::selftest::{context_switch_selftest, exit_wait_selftest, sched_selftest};
use crate::kernel::syscall::invoke_syscall;
use crate::kernel::umh::call_usermodehelper;
use crate::lib::locking_selftest::locking_selftest;
use crate::mm::memblock::memblock_init;
use crate::mm::mm_init::{mm_core_init, print_memory_node_ranges};
use crate::mm::selftest::{
    heap_selftest, kstack_selftest, page_alloc_selftest, uaccess_selftest, user_page_table_selftest,
};
use crate::pr_info;
use crate::time::tick_common::{tick_selftest, time_init};
use crate::usr::initramfs_data::find;
use core::ops::Range;
use foundation::boot::BootInfo;
use foundation::mm::{boot_stack_unused, paging_init};
use foundation::user::{UserExit, run_user, set_syscall_handler};
use klib::mm::layout::THREAD_SIZE;
use klib::process::INIT_PID;
use klib::uapi::signal::signal_name;

/// The first generic kernel function, called once by the architecture's boot
/// code (Linux: `start_kernel()`, reached from `__primary_switched`).
pub fn start_kernel(info: BootInfo) -> ! {
    // Like Linux's `setup_machine_fdt`, a bad device tree stops the boot.
    // There is no console yet, so these two panics are silent halts.
    let fdt = info
        .device_tree()
        .unwrap_or_else(|e| panic!("no valid device tree at {:#x}: {:?}", info.dtb_addr, e));
    foundation::console::init(&fdt).unwrap_or_else(|e| panic!("no console in the device tree: {:?}", e));

    pr_info!("rust_kernel: booting on {}", foundation::arch::NAME);
    pr_info!("rust_kernel: CurrentEL = EL{}", info.current_el);
    let header = fdt.header();
    pr_info!(
        "rust_kernel: dtb at {:#x}, totalsize {} bytes, version {}",
        info.dtb_addr,
        header.totalsize,
        header.version
    );
    psci_dt_init(&fdt);
    // Before the heap exists, so the allocation fails.
    #[cfg(feature = "test-oom")]
    core::hint::black_box(alloc::boxed::Box::new(7u64));
    // After PSCI, so the guard's power-off works.
    if cfg!(feature = "test-recursive-panic") {
        panic!("{}", PanicsWhenShown);
    }
    #[cfg(feature = "test-fault")]
    foundation::testing::breakpoint();
    #[cfg(feature = "test-sea")]
    core::hint::black_box(foundation::testing::read_bus_error());
    #[cfg(feature = "test-nested-fault")]
    {
        foundation::testing::break_console();
        foundation::testing::breakpoint();
    }

    // Linux drops from EL2 to EL1 in `init_kernel_el` (head.S); we do not yet.
    if info.current_el != 1 {
        panic!("rust_kernel requires EL1, booted at EL{}", info.current_el);
    }
    check_dtb_placement(&info);

    // `cfg!` (not `#[cfg]`) keeps the code after it reachable, so the
    // test-panic build has no "unreachable statement" warning.
    if cfg!(feature = "test-panic") {
        panic!("test-panic feature enabled");
    }

    let mut memblock = memblock_init(&fdt);
    print_memory_node_ranges(&memblock);
    // Before `paging_init`, which maps the GIC it finds.
    foundation::irq::probe(&fdt).unwrap_or_else(|e| panic!("no interrupt controller in the device tree: {:?}", e));
    #[cfg(feature = "test-early-lock")]
    drop(foundation::sync::SpinLock::new(()).lock());
    // Linux calls `paging_init` from `setup_arch`.
    let mmu = paging_init(&mut memblock).unwrap_or_else(|e| panic!("paging_init: {:?}", e));
    pr_info!("rust_kernel: MMU on");
    // ARMv8.1's PAN and hardware dirty flags: our cortex-a72 has neither
    // (M4 study note, "Facts about our machine").
    let mmfr1 = foundation::arch::read_id_aa64mmfr1();
    pr_info!("rust_kernel: ID_AA64MMFR1_EL1: PAN={} HAFDBS={}", (mmfr1 >> 20) & 0xf, mmfr1 & 0xf);
    // With the MMU on, the guard page below the boot stack is enforced.
    #[cfg(feature = "test-stack-overflow")]
    core::hint::black_box(recurse(0));
    #[cfg(feature = "test-unmapped")]
    foundation::testing::read_unmapped();
    locking_selftest();
    // Linux: `mm_core_init`, called from `start_kernel`.
    mm_core_init(memblock, &mmu);
    page_alloc_selftest();
    heap_selftest();
    kstack_selftest();
    user_page_table_selftest();
    uaccess_selftest();
    // Linux: `init_IRQ`, after `mm_core_init` (`init/main.c:1049`, `:1094`).
    foundation::irq::init(&mmu).unwrap_or_else(|e| panic!("init_IRQ: {:?}", e));
    irq_selftest();
    time_init(&fdt);
    // As in Linux (`init/main.c:1117-1118`), interrupts stay on from here.
    foundation::irq::local_irq_enable();
    tick_selftest();
    // Linux: `init_idle(current, ...)` from `sched_init`: the boot code
    // becomes a thread, on the boot stack.
    foundation::task::init_idle();
    context_switch_selftest();
    #[cfg(feature = "test-kstack-overflow")]
    {
        let t = foundation::task::kernel_thread(|_| { core::hint::black_box(recurse(0)); }, 0)
            .unwrap_or_else(|| panic!("kstack-overflow: no kernel stack"));
        foundation::irq::local_irq_disable();
        foundation::task::switch_to(t);
    }
    // An interrupt handler is safe code: it must not be able to switch
    // threads, since all handlers share the one IRQ stack.
    #[cfg(feature = "test-switch-in-irq")]
    {
        use foundation::irq::{enable_irq, raise_sgi_self, request_irq, wait_for_interrupt};
        request_irq(14, || foundation::task::switch_to(foundation::task::current()))
            .unwrap_or_else(|e| panic!("switch-in-irq: {e:?}"));
        enable_irq(14).unwrap_or_else(|e| panic!("switch-in-irq: {e:?}"));
        raise_sgi_self(14).unwrap_or_else(|e| panic!("switch-in-irq: {e:?}"));
        wait_for_interrupt();
    }
    sched_init();
    #[cfg(not(feature = "test-nested-run"))]
    set_syscall_handler(invoke_syscall);
    #[cfg(feature = "test-nested-run")]
    set_syscall_handler(nested_run_syscall);
    rest_init()
}

/// The end of the boot (`rest_init`, `init/main.c:681-732`): start
/// `kernel_init` as PID 1, the first task ever made, then become the idle
/// task. The boot stack's use is final here: idle needs little more.
pub fn rest_init() -> ! {
    let pid = kernel_thread(kernel_init, 0, "init").unwrap_or_else(|e| panic!("rest_init: kernel_init: {e}"));
    if pid != INIT_PID {
        panic!("rest_init: kernel_init got PID {pid}, not {INIT_PID}");
    }
    let used = THREAD_SIZE - boot_stack_unused();
    pr_info!("rust_kernel: boot stack: {} of {} bytes used", used, THREAD_SIZE);
    cpu_startup_entry()
}

/// PID 1 (`kernel_init`, `init/main.c:1554`): the self-tests that need
/// tasks, then the user programs, one after the other (Linux runs
/// `/sbin/init` here). A fault kills only its program.
fn kernel_init(_: usize) {
    exit_wait_selftest();
    pr_info!("rust_kernel: running /hello as a process");
    let (pid, status) =
        call_usermodehelper(b"/hello", &[b"hello"]).unwrap_or_else(|e| panic!("kernel_init: /hello: {e}"));
    report_exit("hello", pid, status);
    let n = foundation::irq::irqs_from_user();
    if n == 0 {
        panic!("no timer interrupt arrived while hello ran at EL0");
    }
    pr_info!("rust_kernel: timer interrupts taken from EL0: {}", n);
    run_init_process("fault", alloc_pid());
    run_init_process("undef", alloc_pid());
    // Last, so that its two threads do not shift the PIDs above.
    sched_selftest();
    pr_info!("rust_kernel: boot OK, powering off");
    foundation::power::power_off()
}

/// Prints how process `name[pid]` ended, from its wait status: an exit
/// code in bits 8-15, or the killing signal in bits 0-6 (`exit.c:1096`).
fn report_exit(name: &str, pid: u32, status: u32) {
    let signal = (status & 0x7f) as u8;
    if signal == 0 {
        pr_info!("rust_kernel: {}[{}] exited with code {}", name, pid, (status >> 8) & 0xff);
    } else {
        pr_info!("rust_kernel: {}[{}] killed by signal {} ({})", name, pid, signal, signal_name(signal));
    }
}

/// Runs the user program `/<name>`, with `argv = [name]` (Linux
/// `run_init_process`, `init/main.c:1472-1485`), and reports how it ended.
/// `pid` is only for the messages: the program runs inside PID 1 until
/// Task 13.
///
/// A kill is reported as Linux's `arm64_show_signal` does
/// (`traps.c:252-258`, with `__show_regs` cut down to pc, lr and sp). Linux
/// prints it only with `debug.exception-trace=1` (`traps.c:150`); we always
/// do (M3 study note).
fn run_init_process(name: &str, pid: u32) {
    let path = alloc::format!("/{name}");
    let Some(file) = find(path.as_bytes()) else {
        panic!("run_init_process: no file {}", path);
    };
    match run_user(file, &[name.as_bytes()]) {
        Ok(UserExit::Exited(code)) => pr_info!("rust_kernel: {}[{}] exited with code {}", name, pid, code),
        Ok(UserExit::Killed(fault)) => {
            pr_info!("{}[{}]: unhandled exception: {}", name, pid, fault);
            pr_info!("pc : {:016x}", fault.pc);
            pr_info!("lr : {:016x}", fault.lr);
            pr_info!("sp : {:016x}", fault.sp);
            pr_info!(
                "rust_kernel: {}[{}] killed by signal {} ({})",
                name,
                pid,
                fault.signal,
                signal_name(fault.signal)
            );
        }
        Err(e) => panic!("run_init_process {}: {:?}", name, e),
    }
}

/// The system-call handler of the `nested-run` scenario: on the first call,
/// it tries to start a second program while the first one runs, which
/// `run_user` must refuse; then it handles the call as usual.
#[cfg(feature = "test-nested-run")]
fn nested_run_syscall(nr: u64, args: [u64; 6]) -> foundation::user::SyscallAction {
    use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static TRIED: AtomicBool = AtomicBool::new(false);
    if !TRIED.load(Relaxed) {
        TRIED.store(true, Relaxed);
        let hello = find(b"/hello").expect("nested-run: no /hello");
        let nested = run_user(hello, &[b"hello"]).map(|_| ());
        pr_info!("rust_kernel: run_user inside a system call: {:?}", nested);
    }
    invoke_syscall(nr, args)
}

/// Zeroing .bss or growing the stack would corrupt a device tree that lies
/// inside the kernel image, so refuse to continue if they overlap. An empty
/// `dtb` still has its address checked.
fn check_dtb_placement(info: &BootInfo) {
    let dtb: Range<usize> = info.dtb_addr..info.dtb_addr.saturating_add(info.dtb().len().max(1));
    if dtb.start < info.image.end && info.image.start < dtb.end {
        panic!(
            "device tree at {:#x} overlaps kernel image {:#x}..{:#x}",
            info.dtb_addr, info.image.start, info.image.end
        );
    }
}

/// A value whose `Display` panics, for the `recursive-panic` scenario.
struct PanicsWhenShown;

impl core::fmt::Display for PanicsWhenShown {
    fn fmt(&self, _: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        panic!("Display of PanicsWhenShown")
    }
}

/// Recurses until the stack runs into its guard page, for the
/// `stack-overflow` (boot stack) and `kstack-overflow` (a kernel thread's
/// stack) scenarios. The `u64::MAX` exit is never taken, but the compiler
/// cannot prove that, so it does not warn about endless recursion.
#[cfg(any(feature = "test-stack-overflow", feature = "test-kstack-overflow"))]
fn recurse(depth: u64) -> u64 {
    let mut buf = [depth; 64];
    core::hint::black_box(&mut buf);
    if buf[0] == u64::MAX {
        return 0;
    }
    recurse(depth.wrapping_add(1)).wrapping_add(buf[1])
}
