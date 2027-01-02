// SPDX-License-Identifier: GPL-2.0-only
//! A set of CPUs. Linux counterpart: `include/linux/cpumask.h`.
//!
//! Linux's mask is as long as its `NR_CPUS`. Ours is one word: a GICv2
//! can name 8 CPUs at most (`NR_GIC_CPU_IF`, `drivers/irqchip/irq-gic.c:118`).

use core::fmt;

/// The most CPUs this kernel runs on.
pub const NR_CPUS: usize = 8;

/// The CPUs that this kernel may start, by CPU number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CpuList {
    /// The hardware's name of each CPU (Linux `cpu_logical_map`). Entry 0
    /// is the boot CPU. Entries from `len` on are 0 and mean nothing.
    pub hwid: [u64; NR_CPUS],
    pub len: usize,
}

/// A set of CPU numbers below [`NR_CPUS`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CpuMask(u64);

impl CpuMask {
    pub const EMPTY: CpuMask = CpuMask(0);
    pub const ALL: CpuMask = CpuMask((1 << NR_CPUS) - 1);

    /// The CPUs whose bits are set. CPUs that this kernel cannot have are
    /// dropped.
    pub const fn from_bits(bits: u64) -> CpuMask {
        CpuMask(bits & CpuMask::ALL.0)
    }

    /// Only `cpu` (`cpumask_of`), or nothing if there is no such number.
    pub const fn of(cpu: usize) -> CpuMask {
        if cpu < NR_CPUS { CpuMask(1 << cpu) } else { CpuMask::EMPTY }
    }

    pub const fn contains(self, cpu: usize) -> bool {
        !self.and(CpuMask::of(cpu)).is_empty()
    }

    pub const fn and(self, o: CpuMask) -> CpuMask {
        CpuMask(self.0 & o.0)
    }

    pub const fn with(self, cpu: usize) -> CpuMask {
        CpuMask(self.0 | CpuMask::of(cpu).0)
    }

    pub const fn without(self, cpu: usize) -> CpuMask {
        CpuMask(self.0 & !CpuMask::of(cpu).0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn count(self) -> usize {
        self.0.count_ones() as usize
    }

    /// The CPUs of the set, from the lowest number up.
    pub fn iter(self) -> impl Iterator<Item = usize> {
        (0..NR_CPUS).filter(move |&cpu| self.contains(cpu))
    }

    /// The mask in the bytes that a program gave, the lowest CPU in bit 0
    /// of the first byte (`get_user_cpu_mask`,
    /// `kernel/sched/syscalls.c`). Missing bytes are 0. CPUs that this
    /// kernel cannot have are dropped.
    pub fn from_user(bytes: &[u8]) -> CpuMask {
        CpuMask::from_bits(bytes.iter().take(8).rev().fold(0u64, |bits, &b| (bits << 8) | u64::from(b)))
    }

    pub const fn bits(self) -> u64 {
        self.0
    }
}

/// As Linux's `%*pbl` prints a mask: `0,2-3` (`bitmap_list_string`,
/// `lib/vsprintf.c`).
impl fmt::Display for CpuMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut comma = "";
        for first in self.iter().filter(|&cpu| cpu == 0 || !self.contains(cpu - 1)) {
            let last = (first..NR_CPUS).take_while(|&cpu| self.contains(cpu)).last().unwrap_or(first);
            if first == last {
                write!(f, "{comma}{first}")?;
            } else {
                write!(f, "{comma}{first}-{last}")?;
            }
            comma = ",";
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(cpus: &[usize]) -> CpuMask {
        cpus.iter().fold(CpuMask::EMPTY, |m, &cpu| m.with(cpu))
    }

    #[test]
    fn mask_from_user() {
        assert_eq!(CpuMask::from_user(&[0b101]), mask(&[0, 2]));
        assert_eq!(CpuMask::from_user(&[0, 1]), CpuMask::EMPTY, "CPU 8 does not exist");
        assert_eq!(CpuMask::from_user(&[0xff; 16]), CpuMask::ALL);
        assert_eq!(CpuMask::from_user(&[]), CpuMask::EMPTY);
    }

    #[test]
    fn mask_prints_like_linux() {
        assert_eq!(mask(&[0]).to_string(), "0");
        assert_eq!(mask(&[1, 2, 3]).to_string(), "1-3");
        assert_eq!(mask(&[0, 2, 3]).to_string(), "0,2-3");
        assert_eq!(mask(&[0, 1, 7]).to_string(), "0-1,7");
        assert_eq!(CpuMask::ALL.to_string(), "0-7");
        assert_eq!(CpuMask::EMPTY.to_string(), "");
    }

    #[test]
    fn numbers_outside_the_mask_are_nothing() {
        assert_eq!(CpuMask::of(NR_CPUS), CpuMask::EMPTY);
        assert!(!CpuMask::ALL.contains(NR_CPUS));
        assert!(!CpuMask::ALL.contains(64), "no shift by 64");
        assert_eq!(CpuMask::ALL.with(200), CpuMask::ALL);
        assert_eq!(CpuMask::ALL.without(200), CpuMask::ALL);
    }

    #[test]
    fn with_without_and_count() {
        let m = mask(&[1, 3, 4]);
        assert_eq!((m.count(), m.bits()), (3, 0b1_1010));
        assert_eq!(CpuMask::from_bits(m.bits()), m);
        assert_eq!(CpuMask::from_bits(!0xff), CpuMask::EMPTY);
        assert_eq!(m.without(3), mask(&[1, 4]));
        assert_eq!(m.and(mask(&[0, 3])), CpuMask::of(3));
        assert_eq!(m.iter().collect::<Vec<_>>(), [1, 3, 4]);
    }
}
