// SPDX-License-Identifier: GPL-2.0-only
//! A system call's number and registers, unpacked into a typed call.
//! Linux counterpart: the `SYSCALL_DEFINEx` wrappers
//! (`arch/arm64/include/asm/syscall_wrapper.h:49-70`), which cast each
//! 64-bit register to the C type of its argument, and the table lookup in
//! `invoke_syscall` (`arch/arm64/kernel/syscall.c:38-55`).

use crate::uapi::unistd::{NR_EXIT, NR_EXIT_GROUP, NR_WRITE};

/// A system call, with each argument in its C type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syscall {
    /// `write(unsigned int fd, const char __user *buf, size_t count)`
    /// (`fs/read_write.c:747`).
    Write { fd: u32, buf: u64, count: u64 },
    /// `exit(int error_code)` (`kernel/exit.c:1094`).
    Exit { code: i32 },
    /// `exit_group(int error_code)` (`kernel/exit.c:1136`).
    ExitGroup { code: i32 },
    /// A number with no system call in M3 (`sys_ni_syscall`).
    Unknown { nr: u64 },
}

/// The call that `nr` (from `x8`) names, with its arguments (from
/// `x0`–`x5`) cast as `SYSCALL_DEFINEx` casts them: `unsigned int` → `u32`
/// and `int` → `i32` keep the low 32 bits, `size_t` and pointers stay 64-bit.
pub fn decode(nr: u64, args: [u64; 6]) -> Syscall {
    match nr {
        NR_WRITE => Syscall::Write { fd: args[0] as u32, buf: args[1], count: args[2] },
        NR_EXIT => Syscall::Exit { code: args[0] as i32 },
        NR_EXIT_GROUP => Syscall::ExitGroup { code: args[0] as i32 },
        nr => Syscall::Unknown { nr },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_unknown_numbers() {
        assert_eq!(decode(u64::MAX, [0; 6]), Syscall::Unknown { nr: u64::MAX });
        assert_eq!(decode(63, [0; 6]), Syscall::Unknown { nr: 63 }); // read: not in M3
    }

    #[test]
    fn decode_unpacks_like_c() {
        assert_eq!(decode(64, [1, 0x40_0100, 5, 0, 0, 0]), Syscall::Write { fd: 1, buf: 0x40_0100, count: 5 });
        assert_eq!(decode(64, [0x1_0000_0001, 0, 0, 0, 0, 0]), Syscall::Write { fd: 1, buf: 0, count: 0 });
        assert_eq!(decode(93, [0x12a, 0, 0, 0, 0, 0]), Syscall::Exit { code: 0x12a });
        assert_eq!(decode(93, [u64::MAX, 0, 0, 0, 0, 0]), Syscall::Exit { code: -1 });
        assert_eq!(decode(94, [3, 0, 0, 0, 0, 0]), Syscall::ExitGroup { code: 3 });
    }
}
