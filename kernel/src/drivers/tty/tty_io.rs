// SPDX-License-Identifier: GPL-2.0-only
//! The terminal behind `/dev/console` and `/dev/tty`. Linux counterpart:
//! `drivers/tty/tty_io.c` (`tty_read` at `:903`, `file_tty_write` at
//! `:1037`), with the way of a key from `drivers/tty/tty_buffer.c`.
//!
//! A key's way: the UART's interrupt puts it into `foundation::console`'s
//! ring; the thread `ttyd` takes it out, and gives it to the line discipline
//! (`klib::drivers::tty::n_tty`), which echoes it; `ttyd` wakes the readers
//! when there is something to read. Ctrl-C and its relatives become signals
//! (`tty_jobctrl`).
//!
//! [`TTY`] is a leaf lock: under it there is no user copy, no `schedule()`,
//! no wake-up and no signal. No interrupt handler takes it.

use crate::drivers::tty::tty_ioctl::tty_ioctl;
use crate::drivers::tty::tty_jobctrl::{signal_front_group, with_front};
use crate::fs::file_table::{File, FileOps};
use crate::kernel::sched::core::{cond_resched, current, schedule, set_current_state, wake_up_process};
use crate::kernel::sched::kernel_thread_on;
use crate::kernel::sched::wait::{WaitQueue, sleep_interruptible, wake_all};
use crate::kernel::softirq::{Softirq, raise};
use crate::kernel::task::{Pid, Task, TaskState};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use foundation::console;
use foundation::irq::{enable_irq, request_irq};
use foundation::platform::Platform;
use foundation::mm::MmuOn;
use foundation::sync::SpinLock;
use foundation::uaccess::{Dest, Source};
use klib::cpumask::CpuMask;
use klib::drivers::tty::n_tty::{N_TTY_BUF_SIZE, NTty};
use klib::signal::ERESTARTSYS;
use klib::uapi::errno::{EAGAIN, EFAULT, EIO};
use klib::uapi::poll::{POLLIN, POLLOUT};
use klib::uapi::signal::{SIGTTIN, SIGTTOU};
use klib::uapi::termbits::TOSTOP;

/// How much a write copies from user memory at a time, on the stack.
const CHUNK: usize = 256;

/// How many keys `ttyd` takes at a time.
const KEYS: usize = 256;

/// The one terminal (Linux `struct tty_struct`). `session` and `pgrp` change
/// only with `TASKLIST` and [`TTY`] held, so each of the two locks alone keeps
/// them as they are.
pub struct Tty {
    pub ldisc: NTty,
    /// Readers that wait for a line, or in raw mode for a key.
    read_wait: WaitQueue,
    /// The session whose controlling terminal this is (Linux `ctrl.session`).
    pub session: Option<Pid>,
    /// Its process group in front; 0 without a session (Linux `ctrl.pgrp`).
    pub pgrp: Pid,
}

impl Tty {
    /// If there is something to read: who waits for it, for [`wake_all`]
    /// after the lock.
    pub fn take_readers(&mut self) -> Vec<Weak<Task>> {
        if self.ldisc.readable() { self.read_wait.take() } else { Vec::new() }
    }
}

/// The terminal; `None` before [`tty_init`].
pub static TTY: SpinLock<Option<Tty>> = SpinLock::new(None);

/// The thread that handles the keys, once it runs. A leaf lock.
static TTYD: SpinLock<Option<Arc<Task>>> = SpinLock::new(None);

/// Runs `f` on the terminal, under its lock; `-EIO` if there is none.
pub fn with_tty<R>(f: impl FnOnce(&mut Tty) -> R) -> Result<R, i64> {
    TTY.lock().as_mut().map(f).ok_or(-EIO)
}

/// How many tasks wait for a key.
pub fn nr_tty_waiters() -> usize {
    with_tty(|tty| tty.read_wait.len()).unwrap_or(0)
}

/// Makes the terminal and turns on the UART's input. Needs the heap and the
/// interrupt controller.
///
/// # Panics
///
/// If there is no memory, or the UART's interrupt cannot be set up.
pub fn tty_init(platform: &Platform, mmu: &MmuOn) {
    let ldisc = NTty::new().unwrap_or_else(|e| panic!("tty_init: {e}"));
    *TTY.lock() = Some(Tty { ldisc, read_wait: WaitQueue::new(), session: None, pgrp: 0 });
    let irq = console::init_rx(platform, mmu).unwrap_or_else(|e| panic!("tty_init: {e:?}"));
    request_irq(irq, uart_interrupt).unwrap_or_else(|e| panic!("tty_init: {e:?}"));
    enable_irq(irq).unwrap_or_else(|e| panic!("tty_init: {e:?}"));
}

/// The UART's interrupt handler. Interrupt context: no lock, no allocation,
/// no wake-up.
fn uart_interrupt() {
    if console::rx_interrupt() {
        raise(Softirq::Tty);
    }
}

/// Starts the thread that handles the keys.
///
/// # Panics
///
/// If there is no kernel stack left.
pub fn start_ttyd() {
    // The keyboard interrupts CPU 0, so the ring that the interrupt fills has
    // its writer and its reader on one CPU (M7 plan, Decision 8).
    kernel_thread_on(CpuMask::of(0), ttyd, 0, "ttyd", 0).unwrap_or_else(|e| panic!("start_ttyd: {e}"));
}

/// Wakes `ttyd`, for `kernel::softirq`. Before it has started, nothing is
/// lost: it looks at the ring first.
pub fn wake_ttyd() {
    let ttyd = TTYD.lock().clone();
    if let Some(ttyd) = ttyd {
        wake_up_process(&ttyd);
    }
}

/// The thread `ttyd` (Linux's `flush_to_ldisc`, on a kernel worker,
/// `tty_buffer.c:469-514`): gives every key to the line discipline.
fn ttyd(_: usize) {
    let me = current();
    *TTYD.lock() = Some(me);
    let mut keys = [0; KEYS];
    loop {
        // Before the look at the ring, so that a key after it still wakes us.
        set_current_state(TaskState::Interruptible);
        let n = console::read_bytes(&mut keys);
        if n == 0 {
            schedule();
            continue;
        }
        set_current_state(TaskState::Running);
        for &key in &keys[..n] {
            receive(key);
        }
        cond_resched();
    }
}

/// Handles one key: the echo, the signal if it is a Ctrl-C, and the readers
/// if it finished a line.
fn receive(key: u8) {
    let done = with_tty(|tty| {
        let signal = tty.ldisc.receive(key, &mut console::write_bytes);
        (signal, tty.pgrp, tty.take_readers())
    });
    let Ok((signal, pgrp, readers)) = done else { return };
    if let Some(signo) = signal {
        signal_front_group(pgrp, signo);
    }
    wake_all(readers);
}

/// The terminal as an open file: `/dev/console`, device 5:1, or `/dev/tty`.
pub struct ConsoleFile;

impl FileOps for ConsoleFile {
    /// `tty_read` and `n_tty_read` (`n_tty.c:2184-2313`): in line mode the
    /// next line, or as much of it as fits; in raw mode the keys that are
    /// there. It sleeps until there is something, or gives `-EAGAIN` with
    /// `O_NONBLOCK`; a signal ends the sleep with `-ERESTARTSYS`. One call
    /// gives at most the terminal's whole buffer. Bytes that cannot be copied
    /// out are lost, as in Linux; `-EFAULT` if that is all of them.
    ///
    /// Only the group in front may read ([`with_front`]). Linux does this in
    /// another way. It lets everybody read `/dev/console` (`n_tty.c:2096`); for
    /// us it is a terminal like any other, until Oakar has an init system that
    /// gives the shell a terminal of its own (study note 07-leftovers, question
    /// 3). And Linux looks only once, before the first sleep (`:2094`). We look
    /// after each sleep, in one step with the taking of the line.
    fn read(&self, file: &File, to: &mut Dest<'_>, count: usize) -> Result<usize, i64> {
        if count == 0 {
            return Ok(0);
        }
        let me = current();
        let mut stage = [0; N_TTY_BUF_SIZE];
        let n = loop {
            let ready = with_front(SIGTTIN, |_, tty| {
                if let Some(n) = tty.ldisc.read(&mut stage[..count.min(N_TTY_BUF_SIZE)]) {
                    return Ok(Some(n));
                }
                if file.nonblock() {
                    return Err(-EAGAIN);
                }
                tty.read_wait.add(&me)?;
                // A plain store: `set_current_state` would take the run-queue
                // lock. `TTY` orders it: every waker changes the terminal
                // under it.
                me.set_state(TaskState::Interruptible);
                Ok(None)
            })?;
            if let Some(n) = ready {
                break n;
            }
            let slept = sleep_interruptible();
            // Something else may have woken it.
            with_tty(|tty| tty.read_wait.remove(&me))?;
            slept.map_err(|_| -ERESTARTSYS)?;
        };
        match to.put(0, &stage[..n]) {
            0 if n > 0 => Err(-EFAULT),
            arrived => Ok(arrived),
        }
    }

    /// Copies and prints `CHUNK` bytes at a time. A chunk that faults is
    /// not printed; the call returns the bytes printed before it, or
    /// `-EFAULT` if there are none (`iterate_tty_write`, `tty_io.c:1004-1036`,
    /// M4 plan Decision 16).
    ///
    /// With `TOSTOP`, a write from behind stops the program (`n_tty_write`,
    /// `n_tty.c:2343`). It takes no input, so the check and the output need not
    /// be one step: if the front group changes in between, this one chunk comes
    /// through.
    fn write(&self, _: &File, from: &Source<'_>, count: usize) -> Result<usize, i64> {
        let mut chunk = [0u8; CHUNK];
        let mut done = 0;
        while done < count {
            if with_tty(|tty| tty.ldisc.termios().lflag & TOSTOP != 0)?
                && let Err(e) = with_front(SIGTTOU, |_, _| Ok(()))
            {
                return if done > 0 { Ok(done) } else { Err(e) };
            }
            let n = (count - done).min(CHUNK);
            if from.get(done, &mut chunk[..n]).is_err() {
                return if done > 0 { Ok(done) } else { Err(-EFAULT) };
            }
            console::write_bytes(&chunk[..n]);
            // Where the cursor is now, for erasing a tab.
            with_tty(|tty| tty.ldisc.note_output(&chunk[..n]))?;
            done += n;
        }
        Ok(count)
    }

    /// `n_tty_poll` (`n_tty.c:2433-2458`). A write never sleeps for long.
    fn poll(&self) -> u16 {
        let readable = with_tty(|tty| tty.ldisc.readable()).unwrap_or(false);
        POLLOUT | if readable { POLLIN } else { 0 }
    }

    fn poll_wait(&self, t: &Arc<Task>) -> Result<(), i64> {
        with_tty(|tty| tty.read_wait.add(t))?
    }

    fn poll_unwait(&self, t: &Arc<Task>) {
        let _ = with_tty(|tty| tty.read_wait.remove(t));
    }

    fn ioctl(&self, file: &File, cmd: u32, arg: u64) -> Result<i64, i64> {
        tty_ioctl(file, cmd, arg)
    }
}
