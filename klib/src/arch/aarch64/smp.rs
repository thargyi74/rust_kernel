// SPDX-License-Identifier: GPL-2.0-only
//! Which CPUs the machine has, from the device tree. Linux counterpart:
//! `of_parse_and_init_cpus` (`arch/arm64/kernel/smp.c:682-745`).

use crate::cpumask::NR_CPUS;
use crate::fdt::{Fdt, Node};

/// The bits of `MPIDR_EL1` that name a CPU (`MPIDR_HWID_BITMASK`,
/// `asm/cputype.h:12`).
pub const MPIDR_HWID_BITMASK: u64 = 0xff_00ff_ffff;

/// The CPUs that this kernel may start, by CPU number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CpuList {
    /// The hardware's name of each CPU (Linux `cpu_logical_map`). Entry 0
    /// is the boot CPU. Entries from `len` on are 0 and mean nothing.
    pub hwid: [u64; NR_CPUS],
    pub len: usize,
}

/// The boot CPU as number 0, then the other usable CPUs in the order of
/// the tree. A tree that does not list the boot CPU is not to be trusted
/// about the others: then there is only the boot CPU (`smp.c:753-757`).
pub fn possible_cpus(fdt: &Fdt<'_>, boot_mpidr: u64) -> CpuList {
    let boot = boot_mpidr & MPIDR_HWID_BITMASK;
    let mut list = CpuList { hwid: [0; NR_CPUS], len: 1 };
    list.hwid[0] = boot;
    let only_boot = list;

    let mut boot_is_listed = false;
    let cpus = fdt.find_node("/cpus");
    for node in cpus.iter().flat_map(Node::children) {
        let Some(hwid) = hwid(&node) else { continue };
        if hwid == boot {
            // It runs already, so it needs no way to be started.
            boot_is_listed = true;
            continue;
        }
        let known = list.hwid.iter().take(list.len).any(|&h| h == hwid);
        if known || !can_be_started(&node) {
            continue;
        }
        // The boot CPU may still follow, so go on when the list is full.
        if let Some(slot) = list.hwid.get_mut(list.len) {
            *slot = hwid;
            list.len += 1;
        }
    }
    if boot_is_listed { list } else { only_boot }
}

/// The number in a CPU node's `reg`, or `None` if this is not a CPU node
/// or not a CPU's number (`of_get_cpu_hwid`).
fn hwid(node: &Node<'_>) -> Option<u64> {
    if node.property_str("device_type") != Some("cpu") {
        return None;
    }
    let (hwid, _) = node.reg().ok()?.next()?;
    (hwid & !MPIDR_HWID_BITMASK == 0).then_some(hwid)
}

/// Whether the firmware starts this CPU with PSCI, the one method that we
/// have, and the tree does not call it disabled.
fn can_be_started(node: &Node<'_>) -> bool {
    let available =
        node.property("status").is_none() || matches!(node.property_str("status"), Some("okay" | "ok"));
    available && node.property_str("enable-method") == Some("psci")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdt::testing::Builder;

    /// A tree with an open `/cpus` node.
    fn cpus() -> Builder {
        let mut b = Builder::new();
        b.begin("").begin("cpus").prop_u32("#address-cells", &[1]).prop_u32("#size-cells", &[0]);
        b
    }

    /// A CPU node, still open.
    fn begin_cpu<'a>(b: &'a mut Builder, reg: u32, method: &str) -> &'a mut Builder {
        b.begin(&format!("cpu@{reg:x}"))
            .prop_str("device_type", "cpu")
            .prop_u32("reg", &[reg])
            .prop_str("enable-method", method)
    }

    fn list(b: &mut Builder, boot: u64) -> Vec<u64> {
        let blob = b.end().end().finish();
        let list = possible_cpus(&Fdt::new(&blob).unwrap(), boot);
        assert!(list.hwid.iter().skip(list.len).all(|&h| h == 0));
        list.hwid[..list.len].to_vec()
    }

    #[test]
    fn cpus_of_qemu() {
        let mut b = cpus();
        // QEMU puts this node among the CPUs. It is not one.
        b.begin("cpu-map").begin("socket0").end().end();
        for reg in 0..4 {
            begin_cpu(&mut b, reg, "psci").end();
        }
        assert_eq!(list(&mut b, 0x8000_0000), [0, 1, 2, 3], "bit 31 is not part of the number");
    }

    #[test]
    fn qemu_with_one_cpu() {
        // This tree has no `enable-method`: there is nothing to start.
        let blob = include_bytes!("../../../testdata/qemu-virt-512m.dtb");
        let list = possible_cpus(&Fdt::new(blob).unwrap(), 0x8000_0000);
        assert_eq!((list.len, list.hwid[0]), (1, 0));
    }

    #[test]
    fn boot_cpu_is_number_0() {
        let mut b = cpus();
        for reg in 0..4 {
            begin_cpu(&mut b, reg, "psci").end();
        }
        assert_eq!(list(&mut b, 2), [2, 0, 1, 3]);
    }

    #[test]
    fn bad_cpu_nodes() {
        let mut b = cpus();
        begin_cpu(&mut b, 0, "psci").end();
        begin_cpu(&mut b, 1, "psci").end();
        begin_cpu(&mut b, 1, "psci").end();
        begin_cpu(&mut b, 2, "spin-table").end();
        begin_cpu(&mut b, 3, "psci").prop_str("status", "disabled").end();
        begin_cpu(&mut b, 0x100_0000, "psci").end();
        begin_cpu(&mut b, 4, "psci").prop_str("status", "okay").end();
        assert_eq!(list(&mut b, 0), [0, 1, 4]);
    }

    #[test]
    fn at_most_eight_cpus() {
        let mut b = cpus();
        // The boot CPU is the last of ten and still gets its place.
        for reg in 0..10 {
            begin_cpu(&mut b, reg, "psci").end();
        }
        assert_eq!(list(&mut b, 9), [9, 0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn boot_cpu_not_in_the_tree() {
        let mut b = cpus();
        begin_cpu(&mut b, 0, "psci").end();
        begin_cpu(&mut b, 1, "psci").end();
        assert_eq!(list(&mut b, 7), [7]);
    }

    #[test]
    fn no_cpus_node() {
        let mut b = Builder::new();
        let blob = b.begin("").end().finish();
        let list = possible_cpus(&Fdt::new(&blob).unwrap(), 0x8000_0003);
        assert_eq!((list.len, list.hwid[0]), (1, 3));
    }
}
