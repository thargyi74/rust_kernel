// SPDX-License-Identifier: GPL-2.0-only
//! The scenarios of x86-64. Linux counterpart: none.
//!
//! When the CPU cannot report a fault, it resets, and QEMU ends with exit code
//! 0, as after a power-off. So every scenario must see its last line, or forbid
//! [`TRIPLE_FAULT`].

use super::{Scenario, TRIPLE_FAULT};
use crate::bootlog::Expect;
use crate::initramfs::Archive;
use std::time::Duration;

/// The last line of a panic with this text.
macro_rules! end_of_panic {
    ($text:literal) => {
        concat!("---[ end Kernel panic - not syncing: ", $text, " ]---")
    };
}

pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        // The first lines, and a power-off through ACPI at the end of a panic.
        name: "panic",
        features: &["test-panic"],
        archive: Archive::Default,
        machine: "q35",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: booting on x86_64",
                "rust_kernel: CPU ",
                "Kernel panic - not syncing: test-panic feature enabled",
                end_of_panic!("test-panic feature enabled"),
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down", "System halted instead"],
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
        machine: "q35",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel panic - not syncing: ",
                "rust_kernel: recursive panic, powering off",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down", "System halted instead"],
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
        machine: "q35",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel panic - not syncing: memory allocation of 8 bytes failed",
                end_of_panic!("memory allocation of 8 bytes failed"),
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down", "System halted instead"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A CPU without SMEP and SMAP. The kernel must say what is missing,
        // and must not go on without it.
        name: "old-cpu",
        features: &[],
        archive: Archive::Default,
        machine: "q35",
        cpu: Some("qemu64"),
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: booting on x86_64",
                "Kernel panic - not syncing: rust_kernel requires ",
                " and this CPU does not have it",
                "---[ end Kernel panic - not syncing: rust_kernel requires ",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["MMU on", "reboot: Power down", "System halted instead"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A breakpoint in the kernel, before it has its own page tables. The
        // saved `rip` must be in the kernel's text, in the top 2 GiB.
        name: "fault",
        features: &["test-fault"],
        archive: Archive::Default,
        machine: "q35",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Oops: int3: 0000 [#1]",
                "RIP: 0010:ffffffff81",
                "Kernel panic - not syncing: Fatal exception",
                end_of_panic!("Fatal exception"),
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down", "System halted instead"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The console is broken, so the report of the breakpoint faults itself.
        // The second entry must power off and print nothing. Without the guard
        // the faults would recurse until the stack ran out. Its last line comes
        // before the faults, so QEMU has to say that there was no reset.
        name: "nested-fault",
        features: &["test-nested-fault"],
        archive: Archive::Default,
        machine: "q35",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: booting on x86_64",
                "rust_kernel: CPU ",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &[TRIPLE_FAULT, "Oops", "Kernel panic", "reboot: Power down", "System halted instead"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A read through the kernel's own tables of an address that they do not
        // map. The control registers must have the plan's values by then; the CPU
        // adds bit 4 to CR0.
        name: "unmapped",
        features: &["test-unmapped"],
        archive: Archive::Default,
        machine: "q35",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: MMU on",
                "rust_kernel: CR0 = 0x80010033, CR4 = 0x300ea0, EFER = 0xd01",
                "BUG: unable to handle page fault for address: ffffff0000000000",
                "#PF: supervisor read access in kernel mode",
                "#PF: error_code(0x0000) - not-present page",
                "Oops: Oops: 0000 [#1]",
                end_of_panic!("Fatal exception"),
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down", "System halted instead"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // Endless recursion runs into the guard page below the boot stack. The
        // page fault finds no stack for its frame, so it becomes a double fault,
        // which has a stack of its own.
        name: "stack-overflow",
        features: &["test-stack-overflow"],
        archive: Archive::Default,
        machine: "q35",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: MMU on",
                "BUG: stack guard page was hit at ffffffff",
                "Task stack:     [0xffffffff",
                "Kernel panic - not syncing: kernel stack overflow",
                end_of_panic!("kernel stack overflow"),
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down", "System halted instead"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // An address between the two halves of the address space. The CPU does
        // not look at the page tables for it.
        name: "noncanonical",
        features: &["test-noncanonical"],
        archive: Archive::Default,
        machine: "q35",
        cpu: None,
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: MMU on",
                "Oops: general protection fault: 0000 [#1]",
                "RIP: 0010:ffffffff81",
                end_of_panic!("Fatal exception"),
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["BUG: unable to handle", "reboot: Power down", "System halted instead"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
];
