// SPDX-License-Identifier: GPL-2.0-only
//! The system calls about CPUs. Linux counterpart:
//! `kernel/sched/syscalls.c` (`sched_setaffinity` at `:1262`,
//! `sched_getaffinity` at `:1307`), and `getcpu` (`kernel/sys.c:2918`).
//!
//! A process can choose CPUs only for itself (M7 plan, Decision 4). Linux
//! also lets it choose for the other processes of its user.

use super::core::{current, set_cpus_allowed_current};
use super::gate;
use crate::kernel::pid::TASKLIST;
use crate::kernel::task::{Pid, Task};
use alloc::sync::Arc;
use foundation::smp::{online, this_cpu};
use foundation::uaccess::{UserPtr, copy_from_user, copy_to_user, put_user_i32};
use klib::cpumask::CpuMask;
use klib::uapi::errno::{EFAULT, EINVAL, EPERM, ESRCH};

/// The CPUs that a user process may ask for (in Linux the cpuset decides,
/// `cpuset_cpus_allowed`). Only CPU 0, until the rules for an address space
/// that two CPUs use are tested (M7 plan, Tasks 11 and 12).
pub const USER_CPUS: CpuMask = CpuMask::of(0);

/// [`USER_CPUS`], or what the scenario `gate` allows its own processes.
fn user_cpus() -> CpuMask {
    let more = if cfg!(feature = "test-smp-gate") { gate::user_cpus() } else { None };
    more.unwrap_or(USER_CPUS)
}

/// The bytes of a CPU mask (Linux `cpumask_size`): one `unsigned long`.
const MASK_SIZE: usize = size_of::<u64>();

/// The process `pid`, or the caller for 0 (`find_get_task`).
fn find_task(pid: i32) -> Option<Arc<Task>> {
    if pid == 0 {
        return Some(current());
    }
    let pid = Pid::try_from(pid).ok()?;
    TASKLIST.lock().get(pid).cloned()
}

/// `sched_setaffinity(pid, len, mask)`: from now on the caller runs only on
/// the CPUs of `mask` that are online and that programs may use. When it
/// returns 0, the caller is on one of them. Bytes that are missing in a short
/// mask are 0. An error changes nothing:
/// - a mask that cannot be read: `-EFAULT`;
/// - no such process: `-ESRCH`; another one than the caller: `-EPERM`;
/// - no usable CPU in the mask: `-EINVAL`.
pub fn sys_sched_setaffinity(pid: i32, len: u32, mask: u64) -> i64 {
    let mut bytes = [0; MASK_SIZE];
    let len = MASK_SIZE.min(len as usize);
    if copy_from_user(&mut bytes[..len], UserPtr(mask)).is_err() {
        return -EFAULT;
    }
    let Some(target) = find_task(pid).map(|t| t.pid) else { return -ESRCH };
    if target != current().pid {
        return -EPERM;
    }
    let mask = CpuMask::from_user(&bytes).and(user_cpus()).and(online());
    if mask.is_empty() {
        return -EINVAL;
    }
    // It checks at the end that this CPU is in the mask. A signal that comes
    // meanwhile waits for the return to user mode.
    set_cpus_allowed_current(mask);
    0
}

/// `sched_getaffinity(pid, len, mask)`: writes the online CPUs on which `pid`
/// may run, and returns how many bytes that is, 8. `-EINVAL` if `len` is less
/// or no multiple of 8, `-ESRCH` if there is no such process, `-EFAULT` if
/// `mask` cannot be written.
pub fn sys_sched_getaffinity(pid: i32, len: u32, mask: u64) -> i64 {
    let len = len as usize;
    if len < MASK_SIZE || !len.is_multiple_of(MASK_SIZE) {
        return -EINVAL;
    }
    let Some(allowed) = find_task(pid).map(|t| t.allowed()) else { return -ESRCH };
    let bytes = allowed.and(online()).bits().to_le_bytes();
    if copy_to_user(UserPtr(mask), &bytes).is_err() {
        return -EFAULT;
    }
    MASK_SIZE as i64
}

/// `getcpu(cpu, node, unused)`: writes the number of the CPU that the caller
/// runs on, and its memory node, which is always 0. A NULL pointer is skipped.
pub fn sys_getcpu(cpu: u64, node: u64) -> i64 {
    let put = |at: u64, v: i32| at == 0 || put_user_i32(UserPtr(at), v).is_ok();
    // Both, also if the first one fails, as in Linux.
    let (cpu_ok, node_ok) = (put(cpu, this_cpu() as i32), put(node, 0));
    if cpu_ok && node_ok { 0 } else { -EFAULT }
}
