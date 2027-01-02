// SPDX-License-Identifier: GPL-2.0-only
//! Linux counterpart: `init/main.c`.

use crate::drivers::firmware::psci::psci_dt_init;
use crate::drivers::tty::tty_io::{start_ttyd, tty_init};
use crate::kernel::entry::exit_to_user_mode_loop;
use crate::kernel::irq::irq_selftest;
use crate::kernel::sched::core::{current, finish_switch, sched_init, set_cpus_allowed_current};
use crate::kernel::sched::gate;
use crate::kernel::sched::idle::cpu_startup_entry;
use crate::kernel::sched::kernel_thread;
use crate::kernel::sched::measure;
use crate::kernel::sched::smp_selftest::smp_sched_selftest;
use crate::kernel::sched::syscalls::USER_CPUS;
use crate::fs::exec::kernel_execve;
use crate::fs::open::filp_open;
use crate::fs::selftest::path_walk_selftest;
use crate::init::initramfs::populate_rootfs;
use crate::kernel::sched::selftest::{context_switch_selftest, exit_wait_selftest, leak_selftest, sched_selftest};
use crate::kernel::signal::force_sig_fault;
use crate::kernel::smp::{smp_init, smp_selftest};
use crate::kernel::syscall::invoke_syscall;
use crate::lib::locking_selftest::locking_selftest;
use crate::mm::memblock::memblock_init;
use crate::mm::memory::{handle_mm_fault, init_user_reserve};
use crate::mm::mm_init::{mm_core_init, print_memory_node_ranges};
use crate::mm::selftest::{
    heap_selftest, kstack_selftest, page_alloc_selftest, uaccess_selftest, user_page_table_selftest,
};
use crate::{pr_err, pr_info};
use crate::time::tick_common::{tick_selftest, time_init};
use crate::time::timekeeping::timekeeping_init;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;
use foundation::boot::{BootFdt, BootInfo};
use foundation::mm::{boot_stack_unused, paging_init};
use foundation::smp::{boot_cpu_init, hw_cpu_id, online};
use foundation::sync::SpinLock;
use foundation::user::{KernelHooks, set_kernel_hooks};
use klib::arch::aarch64::smp::possible_cpus;
use klib::cpumask::CpuList;
use klib::fs::open::OpenFlags;
use klib::mm::layout::THREAD_SIZE;
use klib::params::{self, BootParams};
use klib::process::INIT_PID;

/// The environment of `init` and of the programs the kernel starts
/// (Linux `envp_init`, `init/main.c:199`).
pub const ENVP_INIT: [&[u8]; 2] = [b"HOME=/", b"TERM=linux"];

/// The program that PID 1 runs if there is no `rdinit=`
/// (`ramdisk_execute_command`, `init/main.c`).
const DEFAULT_INIT: &[u8] = b"/init";

/// The boot options, from `start_kernel` to `kernel_init`.
static BOOT_PARAMS: SpinLock<Option<BootParams>> = SpinLock::new(None);
/// The machine's CPUs, from `start_kernel` to `kernel_init`.
static POSSIBLE_CPUS: SpinLock<Option<CpuList>> = SpinLock::new(None);
/// How the exception code reaches the kernel (M4 plan, Decision 10).
static KERNEL_HOOKS: KernelHooks = KernelHooks {
    syscall: invoke_syscall,
    page_fault: handle_mm_fault,
    user_fault: force_sig_fault,
    exit_to_user: exit_to_user_mode_loop,
    finish_switch,
};

/// The first generic kernel function, called once by the architecture's boot
/// code (Linux: `start_kernel()`, reached from `__primary_switched`).
pub fn start_kernel(info: BootInfo) -> ! {
    boot_cpu_init();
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
    // Both before `paging_init`, which maps what they find.
    foundation::irq::probe(&fdt).unwrap_or_else(|e| panic!("no interrupt controller in the device tree: {:?}", e));
    foundation::rtc::probe(&fdt);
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
    // Linux: `timekeeping_init` runs before `time_init`, and the clock chip's
    // driver sets the time much later (`rtc_hctosys`).
    timekeeping_init();
    // Linux: `tty_init` and the UART's driver are initcalls, much later. Keys
    // wait in a ring until `kernel_init` starts the terminal's thread.
    tty_init(&fdt, &mmu);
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
    // threads, since all handlers of a CPU share its IRQ stack.
    #[cfg(feature = "test-switch-in-irq")]
    {
        use foundation::irq::{TEST_IRQS, enable_irq, raise_self, request_irq, wait_for_interrupt};
        let irq = TEST_IRQS[1];
        request_irq(irq, || foundation::task::switch_to(foundation::task::current()))
            .unwrap_or_else(|e| panic!("switch-in-irq: {e:?}"));
        enable_irq(irq).unwrap_or_else(|e| panic!("switch-in-irq: {e:?}"));
        raise_self(irq).unwrap_or_else(|e| panic!("switch-in-irq: {e:?}"));
        wait_for_interrupt();
    }
    let params = boot_params(&fdt);
    init_user_reserve(params.user_reserve_pages);
    for word in &params.ignored {
        pr_info!("rust_kernel: ignored boot option: {}", String::from_utf8_lossy(word));
    }
    *BOOT_PARAMS.lock() = Some(params);
    *POSSIBLE_CPUS.lock() = Some(possible_cpus(&fdt, hw_cpu_id()));
    sched_init();
    set_kernel_hooks(&KERNEL_HOOKS);
    rest_init()
}

/// Reads the boot command line from the device tree (`/chosen`, `bootargs`,
/// as `early_init_dt_scan_chosen` does), and prints it. None is an empty
/// one.
///
/// # Panics
///
/// Panics if the command line breaks a rule of `klib::params`.
fn boot_params(fdt: &BootFdt) -> BootParams {
    let bootargs = fdt.find_node("/chosen").and_then(|node| node.property("bootargs")).unwrap_or(&[]);
    let text = bootargs.split(|&b| b == 0).next().unwrap_or(&[]);
    pr_info!("Kernel command line: {}", String::from_utf8_lossy(text));
    params::parse(text).unwrap_or_else(|e| panic!("bad kernel command line: {e:?}"))
}

/// The end of the boot (`rest_init`, `init/main.c:681-732`): start
/// `kernel_init` as PID 1, the first task ever made, then become the idle
/// task. PID 1 inherits idle's CPU mask, so it stays on CPU 0 (Linux pins it
/// there too, `:698-707`), and so does all that it starts, until it becomes
/// the first user program. The boot stack's use is final here: idle needs
/// little more.
pub fn rest_init() -> ! {
    let pid = kernel_thread(kernel_init, 0, "init", 0).unwrap_or_else(|e| panic!("rest_init: kernel_init: {e}"));
    if pid != INIT_PID {
        panic!("rest_init: kernel_init got PID {pid}, not {INIT_PID}");
    }
    let used = THREAD_SIZE - boot_stack_unused();
    pr_info!("rust_kernel: boot stack: {} of {} bytes used", used, THREAD_SIZE);
    cpu_startup_entry()
}

/// PID 1 (`kernel_init`, `init/main.c:1554-1628`): it starts the other CPUs,
/// unpacks the root file system, runs the self-tests that need tasks, then it execs the `rdinit=`
/// program, or `/init` (Linux tries `/sbin/init` and others), and returns,
/// so that `ret_from_fork` drops into it at EL0. `init` runs the user
/// programs, and powers off with `reboot`.
fn kernel_init(_: usize) {
    #[cfg(feature = "test-sched-locked")]
    {
        let lock = SpinLock::new(());
        let _held = lock.lock();
        crate::kernel::sched::core::schedule();
    }
    // Linux: `kernel_init_freeable` → `smp_init`.
    let cpus = POSSIBLE_CPUS.lock().take();
    if let Some(cpus) = cpus {
        smp_init(&cpus);
    }
    if online().count() > 1 {
        smp_selftest();
    }
    if cfg!(feature = "test-smp") {
        smp_sched_selftest();
    }
    #[cfg(feature = "test-smp-late")]
    crate::kernel::smp::late::check();
    #[cfg(any(feature = "test-smp-panic", feature = "test-smp-panic-two", feature = "test-smp-panic-console"))]
    crate::kernel::smp::panics::run();
    #[cfg(feature = "test-smp-panic-off")]
    crate::kernel::smp::panic_off::run();
    if cfg!(any(feature = "test-smp", feature = "test-smp-late")) {
        crate::kernel::reboot::kernel_power_off();
    }
    // Neither starts a task: the exit/wait self-test's children take PIDs
    // 2-5.
    populate_rootfs();
    path_walk_selftest();
    console_on_rootfs();
    exit_wait_selftest();
    start_ttyd();
    leak_selftest();
    // After the leak test, so its two threads are not counted as children
    // of the forktest runs.
    sched_selftest();
    if cfg!(feature = "test-smp-gate") {
        gate::launch();
    }
    let params = BOOT_PARAMS.lock().take().unwrap_or_default();
    let path = params.rdinit.as_deref().unwrap_or(DEFAULT_INIT);
    let mut argv: Vec<&[u8]> = Vec::from([path]);
    argv.extend(params.init_args.iter().map(Vec::as_slice));
    // This scenario's `init` is asked to exit at once.
    if cfg!(feature = "test-init-exit") {
        argv.push(b"exit");
    }
    // Linux: `set_cpus_allowed_ptr(current, housekeeping_cpumask(HK_TYPE_DOMAIN))`
    // at the end of `sched_init_smp`. Here it is the last step, because the
    // self-tests need PID 1 on CPU 0. In the scenario `gate`, `vforksmp` picks
    // its CPUs itself.
    if !cfg!(feature = "test-smp-gate") {
        set_cpus_allowed_current(USER_CPUS.and(online()));
    }
    if cfg!(feature = "measure") {
        measure::start();
    }
    if let Err(e) = kernel_execve(path, &argv, &ENVP_INIT) {
        if params.rdinit.is_some() {
            panic!("Requested init {} failed (error {}).", String::from_utf8_lossy(path), e);
        }
        panic!(
            "No working init found.  Try passing init= option to kernel. \
             See Linux Documentation/admin-guide/init.rst for guidance."
        );
    }
}

/// Opens `/dev/console` read-write on fds 0, 1 and 2 of the running task,
/// whose table is empty (`console_on_rootfs`, `init/main.c:1632-1644`).
/// Without a console it prints Linux's warning, and the task goes on.
pub fn console_on_rootfs() {
    let flags = OpenFlags { read: true, write: true, ..OpenFlags::default() };
    let open = || -> Result<(), i64> {
        let file = filp_open(b"/dev/console", &flags)?;
        for _ in 0..3 {
            current().files.lock().alloc(file.clone(), false)?;
        }
        Ok(())
    };
    if open().is_err() {
        pr_err!("Warning: unable to open an initial console.");
    }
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
