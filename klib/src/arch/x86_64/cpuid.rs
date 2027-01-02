// SPDX-License-Identifier: GPL-2.0-only
//! What the CPU can do, from the answers of the `CPUID` instruction. Linux
//! counterpart: `get_cpu_cap` (`arch/x86/kernel/cpu/common.c:1020-1090`), the
//! bits in `arch/x86/include/asm/cpufeatures.h`, and `arch/x86/lib/cpu.c`.

/// The features that we look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    /// `GenuineIntel`, `AuthenticAMD`, and so on.
    pub vendor: [u8; 12],
    /// Pages that are not executable.
    pub nx: bool,
    /// The kernel cannot run user pages.
    pub smep: bool,
    /// The kernel cannot touch user pages by mistake.
    pub smap: bool,
    /// Programs cannot read where the kernel's tables are.
    pub umip: bool,
    pub x2apic: bool,
    pub fxsr: bool,
    pub sse2: bool,
    /// Global pages.
    pub pge: bool,
    pub syscall: bool,
    /// The CPU says that it does not have Meltdown.
    pub rdcl_no: bool,
    /// The time-stamp counter keeps its speed.
    pub constant_tsc: bool,
}

/// `IA32_ARCH_CAPABILITIES.RDCL_NO` (`msr-index.h:128`).
const ARCH_CAP_RDCL_NO: u64 = 1 << 0;

/// Asks `cpuid(leaf, subleaf)`, which gives `eax`, `ebx`, `ecx` and `edx`, for
/// everything in [`Features`]. `arch_capabilities` reads the register
/// `IA32_ARCH_CAPABILITIES`; it is called only if the CPU has it.
pub fn read_features(cpuid: impl Fn(u32, u32) -> [u32; 4], arch_capabilities: impl FnOnce() -> u64) -> Features {
    let [max_leaf, b, c, d] = cpuid(0, 0);
    let mut vendor = [0; 12];
    // In this order: `ebx`, `edx`, `ecx`.
    for (to, from) in vendor.chunks_exact_mut(4).zip([b, d, c]) {
        to.copy_from_slice(&from.to_le_bytes());
    }
    // A CPU answers a leaf that it does not have with the data of another one.
    let leaf = |n: u32, max: u32| if n <= max { cpuid(n, 0) } else { [0; 4] };
    let [max_extended, ..] = cpuid(0x8000_0000, 0);
    let bit = |word: u32, n: u32| word & (1 << n) != 0;
    let [_, _, c1, d1] = leaf(1, max_leaf);
    let [_, b7, c7, d7] = leaf(7, max_leaf);
    let [_, _, _, extended] = leaf(0x8000_0001, max_extended);
    let [_, _, _, power] = leaf(0x8000_0007, max_extended);
    Features {
        vendor,
        nx: bit(extended, 20),
        smep: bit(b7, 7),
        smap: bit(b7, 20),
        umip: bit(c7, 2),
        x2apic: bit(c1, 21),
        fxsr: bit(d1, 24),
        sse2: bit(d1, 26),
        pge: bit(d1, 13),
        syscall: bit(extended, 11),
        rdcl_no: bit(d7, 29) && arch_capabilities() & ARCH_CAP_RDCL_NO != 0,
        // `early_init_amd` (`cpu/amd.c:632`) and `early_init_intel`
        // (`cpu/intel.c:296`).
        constant_tsc: bit(power, 8),
    }
}

/// The first feature that this kernel needs and the CPU does not have. Its
/// defences between user and kernel are not optional (M8 study note, Q3).
pub fn missing(f: &Features) -> Option<&'static str> {
    let required = [
        (f.nx, "NX"),
        (f.smep, "SMEP"),
        (f.smap, "SMAP"),
        (f.umip, "UMIP"),
        (f.x2apic, "x2APIC"),
        (f.fxsr, "FXSR"),
        (f.sse2, "SSE2"),
        (f.pge, "PGE"),
        (f.syscall, "SYSCALL"),
    ];
    required.iter().find(|(there, _)| !there).map(|&(_, name)| name)
}

/// Whether a program may be able to read kernel memory on this CPU
/// (`cpu_set_bug_bits`, `common.c:1625-1632`). Linux also knows a few old
/// Intel and other CPUs that do not have it.
pub fn maybe_meltdown(f: &Features) -> bool {
    !f.rdcl_no && &f.vendor != b"AuthenticAMD" && &f.vendor != b"HygonGenuine"
}

/// Family, model and stepping, from `eax` of leaf 1 (`arch/x86/lib/cpu.c:8-40`).
pub fn family_model_stepping(eax: u32) -> (u32, u32, u32) {
    let base = (eax >> 8) & 0xf;
    let family = if base == 0xf { base + ((eax >> 20) & 0xff) } else { base };
    let model = (eax >> 4) & 0xf;
    let model = if family >= 6 { model | (((eax >> 16) & 0xf) << 4) } else { model };
    (family, model, eax & 0xf)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Features = Features {
        vendor: *b"GenuineIntel",
        nx: true,
        smep: true,
        smap: true,
        umip: true,
        x2apic: true,
        fxsr: true,
        sse2: true,
        pge: true,
        syscall: true,
        rdcl_no: true,
        constant_tsc: true,
    };

    #[test]
    fn each_required_feature_is_missed() {
        assert_eq!(missing(&ALL), None);
        assert_eq!(missing(&Features { rdcl_no: false, constant_tsc: false, ..ALL }), None, "these two are not needed");
        for (f, name) in [
            (Features { nx: false, ..ALL }, "NX"),
            (Features { smep: false, ..ALL }, "SMEP"),
            (Features { smap: false, ..ALL }, "SMAP"),
            (Features { umip: false, ..ALL }, "UMIP"),
            (Features { x2apic: false, ..ALL }, "x2APIC"),
            (Features { fxsr: false, ..ALL }, "FXSR"),
            (Features { sse2: false, ..ALL }, "SSE2"),
            (Features { pge: false, ..ALL }, "PGE"),
            (Features { syscall: false, ..ALL }, "SYSCALL"),
        ] {
            assert_eq!(missing(&f), Some(name));
        }
    }

    #[test]
    fn meltdown() {
        assert!(!maybe_meltdown(&ALL));
        let f = Features { rdcl_no: false, ..ALL };
        assert!(maybe_meltdown(&f));
        assert!(!maybe_meltdown(&Features { vendor: *b"AuthenticAMD", ..f }));
        assert!(!maybe_meltdown(&Features { vendor: *b"HygonGenuine", ..f }));
    }

    /// A CPU with every feature, whose highest leaves are these two.
    fn cpu(max_leaf: u32, max_extended: u32) -> impl Fn(u32, u32) -> [u32; 4] {
        move |leaf, _| match leaf {
            0 => [max_leaf, 0x756e_6547, 0x6c65_746e, 0x4965_6e69],
            1 => [0, 0, 1 << 21, (1 << 24) | (1 << 26) | (1 << 13)],
            7 => [0, (1 << 7) | (1 << 20), 1 << 2, 1 << 29],
            0x8000_0000 => [max_extended, 0, 0, 0],
            0x8000_0001 => [0, 0, 0, (1 << 20) | (1 << 11)],
            0x8000_0007 => [0, 0, 0, 1 << 8],
            _ => [u32::MAX; 4],
        }
    }

    #[test]
    fn features_from_cpuid() {
        assert_eq!(read_features(cpu(7, 0x8000_0008), || 1), ALL);
        assert_eq!(read_features(cpu(7, 0x8000_0008), || 0), Features { rdcl_no: false, ..ALL });
        // An old CPU must not be asked for leaves that it does not have.
        let old = read_features(cpu(1, 0x8000_0001), || panic!("the register does not exist"));
        let want = Features { smep: false, smap: false, umip: false, rdcl_no: false, constant_tsc: false, ..ALL };
        assert_eq!(old, want);
        let older = read_features(cpu(1, 0), || panic!("the register does not exist"));
        assert_eq!(older, Features { nx: false, syscall: false, ..want });
    }

    #[test]
    fn family_model_and_stepping() {
        assert_eq!(family_model_stepping(0x0009_06ea), (6, 0x9e, 0xa), "a Coffee Lake");
        assert_eq!(family_model_stepping(0x00a2_0f12), (0x19, 0x21, 2), "a Zen 3");
        assert_eq!(family_model_stepping(0x0000_0543), (5, 4, 3), "an old one has no extended model");
    }
}
