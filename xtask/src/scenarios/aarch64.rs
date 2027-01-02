// SPDX-License-Identifier: GPL-2.0-only
//! The scenarios of ARM64, and the texts that only ARM64 prints. Linux
//! counterpart: none.

use super::*;

/// Up to the start of PID 1.
const BOOT_START: &[&str] = &[
    "rust_kernel: booting on aarch64",
    "rust_kernel: CurrentEL = EL1",
    "rust_kernel: dtb at 0x",
    "version 17",
    "psci: probing for conduit method from DT.",
    "Early memory node ranges",
    "  node   0: [mem 0x0000000040000000-0x000000005fffffff]",
    "rust_kernel: MMU on",
    "rust_kernel: ID_AA64MMFR1_EL1: PAN=0 HAFDBS=0",
    "rust_kernel: spinlock self-test OK",
    // K/524288K proves the 512 MiB came from the device tree.
    "Memory: ",
    "K/524288K available",
    "rust_kernel: page allocator self-test OK",
    "rust_kernel: heap self-test OK",
    "rust_kernel: kernel stack self-test OK",
    "rust_kernel: user page table self-test OK",
    "rust_kernel: uaccess self-test OK",
    "rust_kernel: irq self-test OK (SGI 15, on the IRQ stack)",
    // The frequency is not pinned: QEMU picks it.
    "arch_timer: cp15 timer running at ",
    "MHz (virt).",
    // From the clock chip (M7 leftovers plan, Task 1). The minutes are not
    // pinned: a slow machine may need some seconds to get here.
    "rust_kernel: setting system clock to 2026-01-02T03:0",
    "rust_kernel: tick self-test OK (HZ=250, 25 jiffies in ",
    "rust_kernel: context switch self-test OK (4 switches, TLS kept)",
    // `rest_init` prints it before idle first runs.
    "rust_kernel: boot stack: ",
];

/// `fault` and `undef`: a user fault kills only that process (Review Focus 5).
const FAULTS: &[&str] = &[
    "fault: reading kernel memory at 0x40080000",
    "]: unhandled exception: DABT (lower EL), ESR 0x",
    "level 3 permission fault",
    "pc : 0000000000400",
    "init: fault[",
    "] killed by signal 11",
    "fault: overflowing the user stack",
    "]: unhandled exception: DABT (lower EL), ESR 0x",
    "translation fault",
    "init: fault[",
    "] killed by signal 11",
    "undef: running an undefined instruction",
    "]: unhandled exception: undefined instruction",
];

/// The scenario `boot`: one CPU.
const BOOT_PARTS: &[&[&str]] = &[
    BOOT_START,
    ONE_CPU,
    PROGRAMS_BEFORE_FAULTS,
    FAULTS,
    PROGRAMS_AFTER_FAULTS,
    SMPTEST_ONE_CPU,
    TIMETEST,
    PROCTEST,
    SPIN_ONE_CPU,
    POWER_DOWN,
];
const BOOT: [&str; total(BOOT_PARTS)] = join(BOOT_PARTS);

/// The scenario `boot-smp`: the same programs on four CPUs.
const BOOT_SMP_PARTS: &[&[&str]] = &[
    BOOT_START,
    FOUR_CPUS,
    PROGRAMS_BEFORE_FAULTS,
    FAULTS,
    PROGRAMS_AFTER_FAULTS,
    SMPTEST,
    TIMETEST,
    PROCTEST,
    SPIN_SMP,
    POWER_DOWN,
];
const BOOT_SMP: [&str; total(BOOT_SMP_PARTS)] = join(BOOT_SMP_PARTS);
const BOOT_SMP_ANYWHERE_PARTS: &[&[&str]] = &[BOOT_ANYWHERE, SPIN_SMP_ANYWHERE];
const BOOT_SMP_ANYWHERE: [&str; total(BOOT_SMP_ANYWHERE_PARTS)] = join(BOOT_SMP_ANYWHERE_PARTS);

/// The scenario `busybox`: `uname -m` prints the machine's name.
const BUSYBOX_PARTS: &[&[Step]] = &[BUSYBOX_TO_UNAME, &[wait("aarch64")], BUSYBOX_AFTER_UNAME];
const BUSYBOX_SCRIPT: [Step; total(BUSYBOX_PARTS)] = join(BUSYBOX_PARTS);

pub(super) const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "boot",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &BOOT,
            must_contain_anywhere: BOOT_ANYWHERE,
            once: &[],
            must_not_contain: BOOT_FORBIDDEN,
            must_not_contain_after: None,
        },
        // The debug boot takes about 36 s on the test PC (2026-12-26): 19 s
        // of it is `memtest`, which fills the memory three times, and 14 s
        // the leak self-test.
        allowed_unknown: None,
        timeout: Duration::from_secs(180),
    },
    Scenario {
        // `boot` again, with every program on any of four CPUs.
        name: "boot-smp",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &BOOT_SMP,
            must_contain_anywhere: &BOOT_SMP_ANYWHERE,
            once: &[],
            must_not_contain: BOOT_FORBIDDEN,
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(300),
    },
    Scenario {
        name: "panic",
        features: &["test-panic"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: booting on aarch64",
                "Kernel panic - not syncing: test-panic feature enabled",
                "---[ end Kernel panic - not syncing: test-panic feature enabled ]---",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        name: "el2",
        features: &[],
        archive: Archive::Default,
        machine: "virt,virtualization=on",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: CurrentEL = EL2",
                "psci: probing for conduit method from DT.",
                "Kernel panic - not syncing: rust_kernel requires EL1, booted at EL2",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        name: "fault",
        features: &["test-fault"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Internal error: Oops - BRK: 00000000f2000123 [#1]",
                // In the kernel's text, which starts at 0x40080000 and is more
                // than 1 MiB long: where the function lies in it may change.
                "pc : 0000000040",
                "Kernel panic - not syncing: Oops - BRK: Fatal exception",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The fault report itself faults (the console points at nothing).
        // A clean power-off, not a timeout, shows the re-entry is bounded.
        name: "nested-fault",
        features: &["test-nested-fault"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["psci: probing for conduit method from DT."],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A read of an address no table maps, right after the MMU is on.
        // EC 0x25 (data abort at the current EL) makes ESR start 0x96. It is
        // a level 0 fault: 0xffff_ff00_0000_0000 uses entry 0x1fe of the
        // TTBR1 level-0 table, and only entry 0 (the linear map) and entry
        // 0x180 (the ioremap area) are filled.
        name: "unmapped",
        features: &["test-unmapped"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: MMU on",
                "Unable to handle kernel paging request at virtual address ffffff0000000000",
                "Mem abort info:",
                "  ESR = 0x0000000096",
                "  EC = 0x25: DABT (current EL), IL = 32 bits",
                "  FSC = 0x04: level 0 translation fault",
                "Internal error: Oops: 0000000096",
                "Kernel panic - not syncing: Oops: Fatal exception",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A SpinLock taken with the MMU off must panic: its read-modify-write
        // atomics are unreliable on Device memory (QEMU runs them anyway).
        name: "early-lock",
        features: &["test-early-lock"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["Kernel panic - not syncing: SpinLock used before the MMU is on"],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["MMU on"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The panic message itself panics. The guard must stop the second
        // panic, not recurse until the stack overflows.
        name: "recursive-panic",
        features: &["test-recursive-panic"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["Kernel panic - not syncing: ", "rust_kernel: recursive panic, powering off"],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // An allocation before the heap exists fails, and Rust's
        // out-of-memory handler panics with its own message.
        name: "oom",
        features: &["test-oom"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["Kernel panic - not syncing: memory allocation of 8 bytes failed"],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // Endless recursion right after the MMU is on runs into the guard
        // page below the boot stack. Linux's THREAD_SHIFT check in the vector
        // slot moves to the overflow stack, which reports it.
        name: "stack-overflow",
        features: &["test-stack-overflow"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: MMU on",
                "Insufficient stack space to handle exception!",
                "Task stack:     [0x",
                "IRQ stack:      [0x",
                "Kernel panic - not syncing: kernel stack overflow",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The same overflow on a kernel thread's vmapped stack: the guard
        // is the unmapped THREAD_SIZE below it, in the kernel-stack area.
        name: "kstack-overflow",
        features: &["test-kstack-overflow"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Insufficient stack space to handle exception!",
                "Task stack:     [0xffff8000",
                "Kernel panic - not syncing: kernel stack overflow",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // `/init` exits (with `argv[1] == "exit"`): PID 1 may not end, and
        // the kernel panics with Linux's message (`exit.c:939-940`).
        name: "init-exit",
        features: &["test-init-exit"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["Kernel panic - not syncing: Attempted to kill init! exitcode=0x00000300"],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        // The whole boot runs first, the leak test included.
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // An interrupt handler (safe code, on the shared IRQ stack) calls
        // `switch_to`. Switching there would leave the stopped thread's
        // frames on the IRQ stack for the next interrupt to overwrite, so
        // `switch_to` panics, as Linux's `__schedule_bug` reports it.
        name: "switch-in-irq",
        features: &["test-switch-in-irq"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: context switch self-test OK",
                "Kernel panic - not syncing: BUG: scheduling while atomic",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A kernel thread calls `schedule()` with a `SpinLock` held. On several
        // CPUs that ends in a deadlock without a word, so it is a panic. The
        // last line of the panic repeats the message, but not at its start.
        name: "sched-locked",
        features: &["test-sched-locked"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["rust_kernel: spinlock self-test OK"],
            must_contain_anywhere: &[],
            once: &["\nKernel panic - not syncing: BUG: scheduling while atomic: 1 spinlock held"],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // PID 1 starts the other CPUs, tests them, and powers off before any
        // user program runs.
        name: "smp",
        features: &["test-smp"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Bringing up secondary CPUs ...",
                "CPU1: Booted secondary processor 0x0000000001 [0x410fd083]",
                "CPU2: Booted secondary processor 0x0000000002 [0x410fd083]",
                "CPU3: Booted secondary processor 0x0000000003 [0x410fd083]",
                "smp: Brought up 1 node, 4 CPUs",
                "rust_kernel: smp self-test OK (4 CPUs answered)",
                "rust_kernel: spinlock contention self-test OK (32 rounds, over the wrap of the tickets)",
                "rust_kernel: wake-up self-test OK (4 pairs, 80000 turns)",
                "rust_kernel: forced wake-up self-test OK (100 during a switch, 100 during a move, 100 with an old CPU number)",
                "rust_kernel: wake-up self-test OK (4 pairs that move, 80000 turns)",
                "rust_kernel: balance self-test OK (8 tasks on 4 CPUs)",
                "rust_kernel: pull self-test OK (from CPU 2, although CPU 1 is fuller)",
                "rust_kernel: mutex self-test OK (4 CPUs, 20000 turns)",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["failed to come online", "Kernel panic"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(60),
    },
    Scenario {
        // As many CPUs as a GICv2 can name.
        name: "smp-8",
        features: &["test-smp"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 8,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Bringing up secondary CPUs ...",
                "CPU1: Booted secondary processor 0x0000000001 [0x410fd083]",
                "CPU2: Booted secondary processor 0x0000000002 [0x410fd083]",
                "CPU3: Booted secondary processor 0x0000000003 [0x410fd083]",
                "CPU4: Booted secondary processor 0x0000000004 [0x410fd083]",
                "CPU5: Booted secondary processor 0x0000000005 [0x410fd083]",
                "CPU6: Booted secondary processor 0x0000000006 [0x410fd083]",
                "CPU7: Booted secondary processor 0x0000000007 [0x410fd083]",
                "smp: Brought up 1 node, 8 CPUs",
                "rust_kernel: smp self-test OK (8 CPUs answered)",
                "rust_kernel: spinlock contention self-test OK (32 rounds, over the wrap of the tickets)",
                "rust_kernel: wake-up self-test OK (4 pairs, 80000 turns)",
                "rust_kernel: forced wake-up self-test OK (100 during a switch, 100 during a move, 100 with an old CPU number)",
                "rust_kernel: wake-up self-test OK (4 pairs that move, 80000 turns)",
                "rust_kernel: balance self-test OK (8 tasks on 8 CPUs)",
                "rust_kernel: pull self-test OK (from CPU 2, although CPU 1 is fuller)",
                "rust_kernel: mutex self-test OK (8 CPUs, 40000 turns)",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["failed to come online", "Kernel panic"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(60),
    },
    Scenario {
        // CPU 2 comes five seconds late. CPU 0 gives it up and does not try
        // CPU 3. When CPU 2 does come, it must see that, and stay out.
        name: "smp-late",
        features: &["test-smp-late"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Bringing up secondary CPUs ...",
                "CPU1: Booted secondary processor 0x0000000001 [0x410fd083]",
                "CPU2: failed to come online",
                "smp: Brought up 1 node, 2 CPUs",
                "rust_kernel: smp self-test OK (2 CPUs answered)",
                "rust_kernel: smp late test OK (CPU 2 parked, online: 0-1)",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["CPU2: Booted", "CPU3", "Kernel panic"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(30),
    },
    Scenario {
        // CPU 2 panics while the others print without a pause. They must stop
        // first, so nothing comes into the report or after it.
        name: "smp-panic",
        features: &["test-smp-panic"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "SMP: stopping secondary CPUs",
                "Kernel panic - not syncing: smp-panic: CPU 2 gives up",
                "---[ end Kernel panic - not syncing: smp-panic: CPU 2 gives up ]---",
            ],
            must_contain_anywhere: &["smp-panic: CPU 0 works", "smp-panic: CPU 1 works", "smp-panic: CPU 3 works"],
            once: &[
                "SMP: stopping secondary CPUs",
                "\nKernel panic - not syncing: ",
                "\n---[ end Kernel panic - not syncing: ",
            ],
            must_not_contain: &["SMP: failed to stop", "reboot: Power down"],
            must_not_contain_after: Some(("Kernel panic - not syncing: ", &["works", "recursive"])),
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(20),
    },
    Scenario {
        // CPUs 1 and 2 panic at the same time. Only one of them may report.
        name: "smp-panic-two",
        features: &["test-smp-panic-two"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "SMP: stopping secondary CPUs",
                "Kernel panic - not syncing: smp-panic-two: CPU ",
                "---[ end Kernel panic - not syncing: smp-panic-two: CPU ",
            ],
            must_contain_anywhere: &["smp-panic: CPU 0 works", "smp-panic: CPU 3 works"],
            once: &[
                "SMP: stopping secondary CPUs",
                "\nKernel panic - not syncing: ",
                "\n---[ end Kernel panic - not syncing: ",
            ],
            must_not_contain: &["SMP: failed to stop", "recursive", "reboot: Power down"],
            must_not_contain_after: Some(("Kernel panic - not syncing: ", &["works"])),
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(20),
    },
    Scenario {
        // CPU 1 is inside a message that never ends when CPU 2 panics. The
        // report must not wait for it, and must start on a new line. The dots
        // of CPU 1 may fall into "SMP: stopping secondary CPUs", so that line
        // is not asked for.
        name: "smp-panic-console",
        features: &["test-smp-panic-console"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "smp-panic: CPU 1 never ends this line .",
                "\nKernel panic - not syncing: smp-panic: CPU 2 gives up\n",
                "\n---[ end Kernel panic - not syncing: smp-panic: CPU 2 gives up ]---\n",
            ],
            must_contain_anywhere: &[],
            once: &["Kernel panic - not syncing: smp-panic: CPU 2 gives up\n"],
            must_not_contain: &["SMP: failed to stop", "recursive", "reboot: Power down"],
            must_not_contain_after: Some(("Kernel panic - not syncing: ", &["works", ".."])),
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(20),
    },
    Scenario {
        // CPU 1 panics while CPU 0 powers the machine off. CPU 0 must not cut
        // the report off. CPU 1 has its interrupts masked, so whether CPU 0
        // still says "SMP: failed to stop" depends on the time.
        name: "smp-panic-off",
        features: &["test-smp-panic-off"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "reboot: Power down",
                "Kernel panic - not syncing: smp-panic-off: CPU 1 gives up",
                "---[ end Kernel panic - not syncing: smp-panic-off: CPU 1 gives up ]---",
            ],
            must_contain_anywhere: &[],
            once: &["\nKernel panic - not syncing: ", "\n---[ end Kernel panic - not syncing: "],
            must_not_contain: &["recursive"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(20),
    },
    Scenario {
        // The gate before user programs run on every CPU: `vforksmp`, as
        // PID 1, uses one address space on two CPUs. The kernel checks the
        // place and the order of every step, and counts only the rounds in
        // which the race was there.
        name: "gate",
        features: &["test-smp-gate"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "rdinit=/vforksmp",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "rust_kernel: leak self-test OK",
                "vforksmp: every case once, not held OK",
                "gate: parent to child: 100 rounds complete (parent on CPU 0, child on CPU 1)",
                "vforksmp: 100 rounds: the parent cannot use a page that the child has unmapped OK",
                "gate: child to parent: 50 rounds complete (child on CPU 1, parent from CPU 0 to CPU 1)",
                "vforksmp: 50 rounds: on the child's CPU, the parent cannot use a page that it has unmapped OK",
                "gate: parent dies first: 20 rounds complete (parent on CPU 0, child on CPU 1)",
                "vforksmp: 20 rounds: the parent is killed, and the child execs OK",
                "gate: leak check OK",
                "vforksmp: all OK",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[
                "gate: parent to child: ",
                "gate: child to parent: ",
                "gate: parent dies first: ",
                "gate: leak check OK",
            ],
            must_not_contain: &["Kernel panic", "BUG:", "vforksmp: FAIL", "still had page P"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // Two programs fork at the same time, on CPUs 0 and 1. There is room
        // for one copy, and the kernel holds both until each has passed the
        // early check. It watches the free pages after each allocation.
        // 37,000 pages are about 30% of the memory that is free then; the
        // kernel checks that one copy fits and two do not.
        name: "reserve-smp",
        features: &["test-smp-reserve"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "rdinit=/memtest -- reserve 37000",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/memtest -- reserve 37000",
                "smp: Brought up 1 node, 4 CPUs",
                "reserve: both early checks passed: ",
                "reserve: 5 rounds complete (two copies at once, at least one refused, never less than ",
                " pages free), leak check OK",
                "memtest: two forks at once cannot take the kernel's reserve OK",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &["reserve: 5 rounds complete "],
            must_not_contain: &["Kernel panic", "BUG:", "memtest: FAIL", "Out of memory"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(300),
    },
    Scenario {
        // A read where nothing answers (4 GiB, with the MMU off) takes a
        // synchronous external abort. Linux's `do_sea` dies with the fault
        // name and prints no "Unable to handle kernel" line.
        name: "sea",
        features: &["test-sea"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "psci: probing for conduit method from DT.",
                "Internal error: synchronous external abort: 00000000",
                "Kernel panic - not syncing: synchronous external abort: Fatal exception",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Unable to handle kernel", "reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The boot command line picks PID 1, its arguments and the memory
        // reserve. `pie` powers the machine off itself.
        name: "rdinit",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "rdinit=/pie user_reserve_pages=8192 nonsense -- one \"two words\"",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/pie user_reserve_pages=8192 nonsense",
                "rust_kernel: user memory reserve: 8192 pages",
                "rust_kernel: ignored boot option: nonsense",
                "pie: loaded at the ET_DYN base OK",
                "pie: args: [one] [two words]",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "pie: FAIL", "Hello from EL0!"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // A machine without a clock chip boots too. `pie` is the shortest
        // program that powers the machine off.
        name: "no-rtc",
        features: &["test-no-rtc"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "rdinit=/pie",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: no clock chip: the time of day starts at 1970-01-01T00:00:00 UTC",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "pie: FAIL", "setting system clock"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // Somebody types: `ttytest`, as PID 1, asks for each answer.
        name: "tty",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "rdinit=/ttytest",
        script: TTY_SCRIPT,
        expect: Expect {
            must_contain: &TTY,
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "ttytest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // The same on four CPUs.
        name: "tty-smp",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "rdinit=/ttytest",
        script: TTY_SCRIPT,
        expect: Expect {
            must_contain: &TTY_SMP,
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "ttytest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // And while six other programs never stop (M7 plan, Task 13).
        name: "tty-load",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "rdinit=/ttytest -- load",
        script: TTY_SCRIPT,
        expect: Expect {
            must_contain: &TTY_LOAD,
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "ttytest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // A read of the terminal waits between its check and the taking of the
        // line, and the reader falls behind in that time.
        name: "tty-race",
        features: &["test-tty-race"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "rdinit=/ttytest -- race",
        script: RACE_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/ttytest -- race",
                "smp: Brought up 1 node, 4 CPUs",
                "ttytest: 20 races, no line for the wrong group OK",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "ttytest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // Eight lanes of test programs at the same time (M7 plan, Task 13).
        // They end in any order.
        name: "load",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "rdinit=/loadtest",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/loadtest",
                "smp: Brought up 1 node, 4 CPUs",
                // No program was skipped.
                "loadtest: 8 lanes OK (200 programs, 0 skipped, ",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[
                "loadtest: lane 1 OK (10 rounds)",
                "loadtest: lane 2 OK (10 rounds)",
                "loadtest: lane 3 OK (10 rounds)",
                "loadtest: lane 4 OK (10 rounds)",
                "loadtest: lane 5 OK (10 rounds)",
                "loadtest: lane 6 OK (10 rounds)",
                "loadtest: lane 7 OK (10 rounds)",
                "loadtest: lane 8 OK (10 rounds)",
            ],
            once: &["loadtest: 8 lanes OK "],
            must_not_contain: &["FAIL", "Kernel panic", "Out of memory", "user panic"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        // `timetest` takes 15 seconds in each round: it waits for real time.
        timeout: Duration::from_secs(600),
    },
    Scenario {
        // Who has the `umask` 707 may not see PID 1 in `/proc`, not even in
        // files that it has opened before.
        name: "proc-hidden",
        features: &["test-proc-hidden"],
        archive: Archive::Default,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "rdinit=/proctest -- hidden",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/proctest -- hidden",
                "proctest: PID 1 is hidden, open files too OK",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "proctest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // The M6 exit test: PID 1 is the shell of a real Linux program.
        name: "busybox",
        features: &[],
        archive: Archive::Busybox,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "rdinit=/bin/sh",
        script: &BUSYBOX_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/bin/sh",
                // As on Linux: `/dev/console` is no controlling terminal.
                "can't access tty; job control turned off",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "Out of memory", "panicked"],
            must_not_contain_after: Some(NO_FAULT_IN_THE_SHELL),
        },
        allowed_unknown: Some(BUSYBOX_UNKNOWN),
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // The same on four CPUs.
        name: "busybox-smp",
        features: &[],
        archive: Archive::Busybox,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "rdinit=/bin/sh",
        script: &BUSYBOX_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/bin/sh",
                "smp: Brought up 1 node, 4 CPUs",
                // As on Linux: `/dev/console` is no controlling terminal.
                "can't access tty; job control turned off",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "Out of memory", "panicked"],
            must_not_contain_after: Some(NO_FAULT_IN_THE_SHELL),
        },
        allowed_unknown: Some(BUSYBOX_UNKNOWN),
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // The shell leads a session that owns the terminal, so Ctrl-C ends
        // the program that runs, and not the shell.
        name: "busybox-ctrl-c",
        features: &[],
        archive: Archive::Busybox,
        machine: "virt",
        cpu: None,
        cpus: 1,
        cmdline: "rdinit=/bin/setsid -- -c /bin/sh",
        script: &CTRL_C_ALL_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/bin/setsid -- -c /bin/sh",
                "half^C",
                "st=130",
                "st=131",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &[
                "job control turned off",
                "Kernel panic",
                "Out of memory",
                "panicked",
            ],
            must_not_contain_after: Some(NO_FAULT_IN_THE_SHELL),
        },
        allowed_unknown: Some(BUSYBOX_UNKNOWN),
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // The same on four CPUs, and before that with a program that never
        // makes a system call. `smptest` proves that a signal reaches another
        // CPU; here it comes from the terminal.
        name: "busybox-ctrl-c-smp",
        features: &[],
        archive: Archive::Busybox,
        machine: "virt",
        cpu: None,
        cpus: 4,
        cmdline: "rdinit=/bin/setsid -- -c /bin/sh",
        script: &CTRL_C_SMP_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/bin/setsid -- -c /bin/sh",
                "smp: Brought up 1 node, 4 CPUs",
                "spin-ready",
                "^C",
                "st=130",
                "half^C",
                "st=130",
                "st=131",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &[
                "job control turned off",
                "Kernel panic",
                "Out of memory",
                "panicked",
            ],
            must_not_contain_after: Some(NO_FAULT_IN_THE_SHELL),
        },
        allowed_unknown: Some(BUSYBOX_UNKNOWN),
        timeout: Duration::from_secs(240),
    },
];
