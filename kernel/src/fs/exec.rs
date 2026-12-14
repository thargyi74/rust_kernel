// SPDX-License-Identifier: GPL-2.0-only
//! Replacing the running task's program. Linux counterpart: `fs/exec.c`
//! (`kernel_execve` at `:1968`; `begin_new_exec` at `:1136`, which sets
//! `point_of_no_return` at `:1161`; `exec_mmap` at `:843`, `:884-907`), with the program found in the files built into the
//! kernel (M4 plan, answer 4).

use crate::fs::binfmt_elf::load_elf_binary;
use crate::kernel::sched::core::current;
use crate::usr::initramfs_data::find;
use foundation::task::start_thread;
use klib::uapi::errno::ENOENT;

/// The last part of `path`, after its last `/` (Linux `kbasename`).
fn kbasename(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// Runs the program at `path` in the running task, with `argv` and `envp`,
/// from its next return to user mode. `-ENOENT` if there is no such file.
///
/// Every step that can fail comes first, while the old program is still
/// whole: an error leaves the task as it was. Then the point of no return
/// (`begin_new_exec`): the new space is loaded and replaces the old one,
/// which is freed; the task takes the file's name; and its user frame is
/// set to start the program (`start_thread`).
pub fn kernel_execve(path: &[u8], argv: &[&[u8]], envp: &[&[u8]]) -> Result<(), i64> {
    let file = find(path).ok_or(-ENOENT)?;
    let (mm, entry, sp) = load_elf_binary(file, path, argv, envp)?;
    let me = current();
    let old = {
        // Under the task's `mm` lock, so `TTBR0` and `me.mm` agree for
        // anyone who looks (the lock order is `mm`, then the loaded table).
        let mut slot = me.mm.lock();
        mm.activate();
        slot.replace(mm)
    };
    // Not loaded any more, so it only frees its pages.
    drop(old);
    me.set_comm(kbasename(path));
    drop(me);
    start_thread(entry, sp);
    Ok(())
}
