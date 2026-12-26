// SPDX-License-Identifier: GPL-2.0-only
//! Starting a user program from the kernel, and waiting for it. Linux
//! counterpart: `call_usermodehelper` (`kernel/umh.c:480`) and
//! `call_usermodehelper_exec_async` (`kernel/umh.c:63-121`): a kernel
//! thread that execs the program and returns into user mode.

use crate::fs::exec::kernel_execve;
use crate::init::main::{ENVP_INIT, console_on_rootfs};
use crate::kernel::exit::{do_exit, kernel_wait};
use crate::kernel::sched::core::current;
use crate::kernel::sched::kernel_thread;
use crate::kernel::task::Pid;
use alloc::collections::BTreeMap;
use foundation::sync::SpinLock;
use klib::process::{WaitFor, exit_status};

/// What a helper thread runs.
struct Request {
    path: &'static [u8],
    argv: &'static [&'static [u8]],
}

/// Requests not yet picked up, by the key their thread gets as its
/// argument (the thread function takes only a `usize`).
struct Pending {
    next: usize,
    requests: BTreeMap<usize, Request>,
}

static PENDING: SpinLock<Pending> = SpinLock::new(Pending { next: 0, requests: BTreeMap::new() });

/// Runs the program at `path` with `argv` (and Linux's `envp_init`) as a
/// child of the running task, waits for it, and returns its PID and wait
/// status. A helper that cannot exec exits with status 127. `-ENOMEM` if
/// no kernel stack is left.
pub fn call_usermodehelper(path: &'static [u8], argv: &'static [&'static [u8]]) -> Result<(Pid, u32), i64> {
    let key = {
        let mut p = PENDING.lock();
        let key = p.next;
        p.next += 1;
        p.requests.insert(key, Request { path, argv });
        key
    };
    let pid = match kernel_thread(call_usermodehelper_exec_async, key, "kworker/umh", current().pid) {
        Ok(pid) => pid,
        Err(e) => {
            PENDING.lock().requests.remove(&key);
            return Err(e);
        }
    };
    kernel_wait(WaitFor::Pid(pid))
}

/// The helper thread: open the console, exec the program, then return, so that
/// `ret_from_fork` leaves through the user frame `start_thread` wrote.
fn call_usermodehelper_exec_async(key: usize) {
    let request = PENDING.lock().requests.remove(&key);
    let Some(Request { path, argv }) = request else {
        panic!("call_usermodehelper: no request {key}");
    };
    console_on_rootfs();
    if kernel_execve(path, argv, &ENVP_INIT).is_err() {
        do_exit(exit_status(127));
    }
}
