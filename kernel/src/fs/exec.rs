// SPDX-License-Identifier: GPL-2.0-only
//! Replacing the running task's program. Linux counterpart: `fs/exec.c`
//! (`kernel_execve` at `:1968`; `execve` at `:2032` →
//! `do_execveat_common` at `:1897-1965`; `begin_new_exec` at `:1136`,
//! which sets `point_of_no_return` at `:1161`; `exec_mmap` at `:843`,
//! `:884-907`; `do_open_execat` at `:769-806`). The program comes from the
//! root file system.

use crate::fs::binfmt_elf::load_elf_binary;
use crate::fs::file::do_close_on_exec;
use crate::fs::inode::{FileData, Inode, InodeKind};
use crate::fs::namei::{getname, lookup, start_dir};
use crate::fs::ramfs::root;
use crate::kernel::fork::mm_release;
use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::current;
use crate::kernel::sched::gate;
use crate::kernel::task::RestartBlock;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use foundation::sync::SpinLock;
use foundation::task::start_thread;
use foundation::uaccess::{UserPtr, get_user_u64, strncpy_from_user};
use klib::fs::proc::cmdline;
use klib::uapi::errno::{E2BIG, EACCES, EFAULT};
use klib::uapi::fcntl::AT_FDCWD;

/// The longest single argument or environment string, its NUL included
/// (`uapi/linux/binfmts.h:15`).
const MAX_ARG_STRLEN: usize = 32 * 4096;
/// The most bytes of strings (with their NULs) and pointers that `execve`
/// takes in all, and the most that `load_elf_binary` lets the initial stack
/// use (M4 plan; Linux allows a quarter of the stack rlimit,
/// `bprm_stack_limits`).
pub const ARG_MAX: usize = 32 * 1024;
/// How much of a string `copy_string` reads at a time.
const COPY_CHUNK: usize = 256;

/// The last part of `path`, after its last `/` (Linux `kbasename`).
fn kbasename(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// The bytes of the program in `inode` (`do_open_execat`). Only a regular
/// file from the archive with an execute bit can run; anything else is
/// `-EACCES`.
pub fn open_exec(inode: &Arc<Inode>) -> Result<&'static [u8], i64> {
    match inode.kind {
        InodeKind::File(FileData::Archive(data)) if inode.mode & 0o111 != 0 => Ok(data),
        _ => Err(-EACCES),
    }
}

/// Runs the program at `path` in the running task, with `argv` and `envp`,
/// from its next return to user mode. The path walk's error if there is no
/// such file, `-EACCES` if it cannot be run, then [`exec_file`]'s errors.
pub fn kernel_execve(path: &[u8], argv: &[&[u8]], envp: &[&[u8]]) -> Result<(), i64> {
    let file = open_exec(&lookup(&root(), path)?)?;
    exec_file(file, path, argv, envp)
}

/// Runs the program in `file`, which was found at `path`.
///
/// Every step that can fail comes first, while the old program is still
/// whole: an error leaves the task as it was. Then the point of no return
/// (`begin_new_exec`): the new space is loaded and replaces the old one,
/// which is freed; the close-on-exec fds are closed; the task takes the
/// file's name and the arguments; and its user frame is set to start the
/// program (`start_thread`).
fn exec_file(file: &'static [u8], path: &[u8], argv: &[&[u8]], envp: &[&[u8]]) -> Result<(), i64> {
    let (mm, entry, sp) = load_elf_binary(file, path, argv, envp)?;
    let args: Arc<[u8]> = cmdline(argv).into();
    let mm = Arc::new(SpinLock::new(mm));
    let me = current();
    let old = {
        // Under the task's `mm` lock, so the CPU's table and `me.mm` agree for
        // anyone who looks (the lock order is the slot, the space, then the
        // loaded table).
        let mut slot = me.mm.lock();
        mm.lock().activate();
        slot.replace(mm)
    };
    // This CPU has the new table loaded, so the last user's drop only frees
    // the old pages.
    if cfg!(feature = "test-smp-gate") {
        gate::exec_frees_space();
    }
    drop(old);
    if cfg!(feature = "test-smp-gate") {
        gate::exec_freed_space();
    }
    // A `vfork` parent has its memory for itself again. Not earlier: after a
    // failed exec the child still runs in it.
    mm_release(&me);
    // Its parent may not move it to another process group any more. Before
    // the files close, so that a parent which sees that knows it.
    TASKLIST.lock().set_execed(me.pid);
    // The exec cannot fail any more (`exec.c:1201`).
    do_close_on_exec(&me);
    // The handlers' code is gone (`flush_signal_handlers`, `exec.c:1303`).
    me.signal.lock().exec();
    *me.restart.lock() = RestartBlock::Nothing;
    me.set_comm(kbasename(path));
    let old = core::mem::replace(&mut *me.cmdline.lock(), args);
    drop(old);
    drop(me);
    start_thread(entry, sp);
    Ok(())
}

/// `execve(filename, argv, envp)` (`exec.c:2032`): copies the path in from
/// user memory and finds the program, then copies in the argument and
/// environment pointers and their strings, holding no lock, and runs
/// [`exec_file`]. Returns 0 on success; the system-call path writes it into
/// the new program's `x0`, as in Linux. On an error the caller's program goes on:
/// - a path, a pointer or a string that cannot be read: `-EFAULT`;
/// - a path with no NUL within `PATH_MAX` bytes: `-ENAMETOOLONG`;
/// - a path that leads to no program: the walk's error, or `-EACCES`;
/// - a string with no NUL within `MAX_ARG_STRLEN`, or more than `ARG_MAX`
///   bytes of strings and pointers in all: `-E2BIG`;
/// - then `exec_file`'s errors (`-ENOEXEC`, `-ENOMEM`, ...).
///
/// A NULL `argv` or `envp` is an empty list. An empty `argv` gets `""` as
/// `argv[0]`, as Linux adds it (`exec.c:1950-1962`), so a program that
/// starts at `argv[1]` cannot walk into `envp`.
pub fn sys_execve(filename: u64, argv: u64, envp: u64) -> i64 {
    match do_execve(filename, argv, envp) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

fn do_execve(filename: u64, argv: u64, envp: u64) -> Result<(), i64> {
    let path = getname(filename)?;
    // Before the strings, as `alloc_bprm` opens the file before
    // `do_execveat_common` counts and copies them.
    let file = open_exec(&lookup(&start_dir(AT_FDCWD, &path)?, &path)?)?;
    let mut args = Strings::new();
    let argv_ptrs = args.read_pointers(argv)?;
    let envp_ptrs = args.read_pointers(envp)?;
    let mut argv_at: Vec<Range<usize>> = argv_ptrs.iter().map(|&p| args.copy_string(p)).collect::<Result<_, _>>()?;
    let envp_at: Vec<Range<usize>> = envp_ptrs.iter().map(|&p| args.copy_string(p)).collect::<Result<_, _>>()?;
    if argv_at.is_empty() {
        argv_at.push(0..0);
    }
    let argv: Vec<&[u8]> = argv_at.iter().map(|r| &args.bytes[r.clone()]).collect();
    let envp: Vec<&[u8]> = envp_at.iter().map(|r| &args.bytes[r.clone()]).collect();
    exec_file(file, &path, &argv, &envp)
}

/// The argument and environment strings copied in so far, one after the
/// other without their NULs, and what is left of `ARG_MAX`.
struct Strings {
    bytes: Vec<u8>,
    budget: usize,
}

impl Strings {
    fn new() -> Strings {
        Strings { bytes: Vec::new(), budget: ARG_MAX }
    }

    /// Takes `n` bytes from the budget; `-E2BIG` if they are not there.
    fn charge(&mut self, n: usize) -> Result<(), i64> {
        self.budget = self.budget.checked_sub(n).ok_or(-E2BIG)?;
        Ok(())
    }

    /// The pointers of the NULL-ended user array at `at` (Linux `count`
    /// and `get_user_arg_ptr`), each charged 8 bytes. NULL `at` is empty.
    fn read_pointers(&mut self, at: u64) -> Result<Vec<u64>, i64> {
        let mut ptrs = Vec::new();
        if at == 0 {
            return Ok(ptrs);
        }
        loop {
            let slot = at.checked_add(8 * ptrs.len() as u64).ok_or(-EFAULT)?;
            let p = get_user_u64(UserPtr(slot)).map_err(|_| -EFAULT)?;
            if p == 0 {
                return Ok(ptrs);
            }
            self.charge(8)?;
            ptrs.push(p);
        }
    }

    /// Copies the string at user address `p` in, charged with its NUL
    /// (Linux `copy_strings`), and returns where it lies in `bytes`. It goes
    /// through a small buffer, so many short strings cost little.
    fn copy_string(&mut self, p: u64) -> Result<Range<usize>, i64> {
        // Room for the longest string allowed and its NUL: no NUL within
        // that is `-E2BIG`.
        let room = self.budget.min(MAX_ARG_STRLEN);
        let start = self.bytes.len();
        let mut chunk = [0u8; COPY_CHUNK];
        let mut len = 0;
        loop {
            let want = (room - len).min(COPY_CHUNK);
            if want == 0 {
                return Err(-E2BIG);
            }
            let from = p.checked_add(len as u64).ok_or(-EFAULT)?;
            let got = strncpy_from_user(&mut chunk[..want], UserPtr(from)).map_err(|_| -EFAULT)?;
            self.bytes.extend_from_slice(&chunk[..got]);
            len += got;
            // Less than asked for: the NUL was there.
            if got < want {
                break;
            }
        }
        self.charge(len + 1)?;
        Ok(start..start + len)
    }
}
