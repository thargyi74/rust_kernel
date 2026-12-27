// SPDX-License-Identifier: GPL-2.0-only
//! What the call `sysinfo` tells. Linux counterpart:
//! `include/uapi/linux/sysinfo.h`.

/// A load average in [`SysInfo`] has this many bits after the point
/// (`SI_LOAD_SHIFT`, `sysinfo.h:7`).
pub const SI_LOAD_SHIFT: u32 = 16;

/// The size of `struct sysinfo`. After its last field, at 108, come 4 bytes that
/// make the size a multiple of 8.
pub const SYSINFO_SIZE: usize = 112;

/// The fields of `struct sysinfo` that we fill. All others are 0: we have no
/// shared memory, no buffers, no swap and no high memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SysInfo {
    /// Seconds since the boot, rounded up.
    pub uptime: i64,
    /// The load averages for 1, 5 and 15 minutes, with [`SI_LOAD_SHIFT`].
    pub loads: [u64; 3],
    /// All memory that the page allocator got at the boot, in bytes.
    pub totalram: u64,
    /// The part of it that is free.
    pub freeram: u64,
    /// How many processes there are.
    pub procs: u16,
}

impl SysInfo {
    /// As `struct sysinfo` (`sysinfo.h:8-23`), with memory in units of 1 byte.
    pub fn to_bytes(&self) -> [u8; SYSINFO_SIZE] {
        let mut b = [0; SYSINFO_SIZE];
        let mut put = |at: usize, bytes: &[u8]| b[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &self.uptime.to_le_bytes());
        for (i, load) in self.loads.iter().enumerate() {
            put(8 + 8 * i, &load.to_le_bytes());
        }
        put(32, &self.totalram.to_le_bytes());
        put(40, &self.freeram.to_le_bytes());
        put(80, &self.procs.to_le_bytes());
        // `mem_unit`.
        put(104, &1u32.to_le_bytes());
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysinfo_layout() {
        let info = SysInfo {
            uptime: 0x0102_0304_0506_0708,
            loads: [0x1111, 0x2222, u64::MAX],
            totalram: 0x2000_0000,
            freeram: 0x1234_5678,
            procs: 0xabcd,
        };
        let b = info.to_bytes();
        let word = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        assert_eq!(b.len(), 112);
        assert_eq!(word(0), 0x0102_0304_0506_0708);
        assert_eq!([word(8), word(16), word(24)], info.loads);
        assert_eq!((word(32), word(40)), (0x2000_0000, 0x1234_5678));
        assert_eq!(b[80..82], [0xcd, 0xab]);
        assert_eq!(b[104..108], [1, 0, 0, 0]);
        // Shared memory, buffers and swap; the padding; the high memory; the end.
        for zeros in [48..80, 82..88, 88..104, 108..112] {
            assert!(b[zeros.clone()].iter().all(|&b| b == 0), "{zeros:?}");
        }
    }
}
