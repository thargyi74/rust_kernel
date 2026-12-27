// SPDX-License-Identifier: GPL-2.0-only
//! The one file system: a tree in memory. Linux counterpart:
//! `fs/ramfs/inode.c` and `fs/libfs.c`. Linux keeps the names in the dentry
//! cache; here each directory has a map of its entries.
//!
//! Files come from the archive and never change, or programs create them in
//! a writable directory (`/tmp`): scratch files, whose number and size are
//! bounded.

use crate::fs::file_table::{File, FileOps};
use crate::fs::inode::{FileData, Inode, InodeKind};
use crate::kernel::locking::mutex::Mutex;
use alloc::collections::BTreeMap;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use foundation::sync::SpinLock;
use foundation::uaccess::{Dest, Source};
use klib::fs::path::Tree;
use klib::fs::seek::Seek;
use klib::uapi::errno::{EACCES, EEXIST, EFAULT, EFBIG, EINVAL, EISDIR, ENOENT, ENOMEM, ENOSPC, ENOTDIR};
use klib::uapi::stat::{DIRENT_MAX, S_IFREG, dirent_type, dirent64};

/// One entry of a directory (Linux `struct dentry`): the file, and a number
/// that no other entry of the directory ever has. `getdents64` lists the
/// entries by that number, so a file that is removed while a program lists
/// the directory never moves another one (M6 plan, Decision 18).
struct Dentry {
    seq: u64,
    inode: Arc<Inode>,
}

/// The entries by name, and the next entry's number.
struct Children {
    map: BTreeMap<Vec<u8>, Dentry>,
    next_seq: u64,
}

impl Children {
    /// Adds the entry `name`; gives back the one it replaces.
    fn insert(&mut self, name: &[u8], inode: Arc<Inode>) -> Option<Dentry> {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.map.insert(name.to_vec(), Dentry { seq, inode })
    }
}

/// A directory's entries. The links down are strong and the link up is
/// weak, so the tree has no reference cycle.
pub struct Directory {
    /// Dangling in the root, which is its own parent.
    parent: Weak<Inode>,
    /// A leaf lock: no `Arc<Inode>` is dropped under it.
    children: SpinLock<Children>,
    /// Whether user programs may create and remove files here.
    pub writable: bool,
}

impl Directory {
    /// An empty directory in `parent`.
    pub(crate) fn new(parent: Weak<Inode>, writable: bool) -> Directory {
        let children = Children { map: BTreeMap::new(), next_seq: 0 };
        Directory { parent, children: SpinLock::new(children), writable }
    }

    /// The entry `name`.
    pub fn lookup(&self, name: &[u8]) -> Option<Arc<Inode>> {
        self.children.lock().map.get(name).map(|d| d.inode.clone())
    }

    /// The name of the entry that is `inode` itself, for `getcwd`.
    pub fn name_of(&self, inode: &Arc<Inode>) -> Option<Vec<u8>> {
        let children = self.children.lock();
        children.map.iter().find(|(_, d)| Arc::ptr_eq(&d.inode, inode)).map(|(name, _)| name.clone())
    }

    /// How many of the entries are directories.
    pub fn subdirectories(&self) -> u32 {
        self.children.lock().map.values().filter(|d| d.inode.is_dir()).count() as u32
    }

    /// Puts the `getdents64` record of the first entry whose number is at
    /// least `seq` into `out`. Its `d_off` is its number plus `bias` plus 1.
    /// Returns the record's length and that `d_off`; `None` after the last
    /// entry.
    pub fn record_from(&self, seq: u64, bias: u64, out: &mut [u8; DIRENT_MAX]) -> Option<(usize, u64)> {
        let children = self.children.lock();
        let (name, d) = children.map.iter().filter(|(_, d)| d.seq >= seq).min_by_key(|(_, d)| d.seq)?;
        let next = d.seq + bias + 1;
        Some((dirent64(d.inode.ino, next as i64, dirent_type(d.inode.mode), name, out), next))
    }

    /// The directory that holds this one; `None` at the root.
    pub fn parent(&self) -> Option<Arc<Inode>> {
        self.parent.upgrade()
    }

    /// Adds the entry `name` while the boot archive is unpacked.
    ///
    /// # Panics
    ///
    /// If there is one already: `klib::initramfs::validate` refuses that.
    pub(crate) fn add(&self, name: &[u8], inode: Arc<Inode>) {
        let old = self.children.lock().insert(name, inode);
        assert!(old.is_none(), "ramfs: two entries with one name");
    }
}

/// The root directory, once `populate_rootfs` has built the tree.
static ROOT: SpinLock<Option<Arc<Inode>>> = SpinLock::new(None);

/// The root directory.
///
/// # Panics
///
/// Before `populate_rootfs`.
pub fn root() -> Arc<Inode> {
    let root = ROOT.lock().clone();
    root.unwrap_or_else(|| panic!("ramfs: no root file system yet"))
}

/// Makes `root` the root directory, once and for all.
///
/// # Panics
///
/// On a second call.
pub(crate) fn set_root(root: Arc<Inode>) {
    let old = ROOT.lock().replace(root);
    assert!(old.is_none(), "ramfs: a second root file system");
}

/// The tree as `klib`'s path walk sees it.
pub struct Ramfs;

impl Tree for Ramfs {
    type Node = Arc<Inode>;

    fn is_dir(&self, n: &Arc<Inode>) -> bool {
        n.is_dir()
    }

    fn lookup(&self, dir: &Arc<Inode>, name: &[u8]) -> Option<Arc<Inode>> {
        match &dir.kind {
            InodeKind::Dir(d) => d.lookup(name),
            _ => None,
        }
    }

    fn parent(&self, dir: &Arc<Inode>) -> Option<Arc<Inode>> {
        match &dir.kind {
            InodeKind::Dir(d) => d.parent(),
            _ => None,
        }
    }
}

/// The most scratch files that exist at once.
pub const SCRATCH_MAX_FILES: usize = 16;
/// The most bytes one scratch file holds.
pub const SCRATCH_MAX_FILE: usize = 64 * 1024;
/// The most bytes all scratch files hold together.
pub const SCRATCH_MAX_BYTES: usize = 256 * 1024;

/// What the live scratch files use.
struct ScratchUsage {
    inodes: usize,
    bytes: usize,
}

/// The innermost fs lock: it may be taken under a directory's `children` or
/// a scratch file's data.
static SCRATCH: SpinLock<ScratchUsage> = SpinLock::new(ScratchUsage { inodes: 0, bytes: 0 });

/// How many scratch files exist, unlinked but open ones included, and how
/// many bytes they hold.
pub fn scratch_usage() -> (usize, usize) {
    let usage = SCRATCH.lock();
    (usage.inodes, usage.bytes)
}

/// A file that a program created.
pub struct ScratchFile {
    /// Held for the whole of a `write`, a `writev`, one step of `sendfile` or a
    /// truncation (Linux
    /// `inode_lock`, in `generic_file_write_iter`, `mm/filemap.c:4514`, and
    /// `do_truncate`). A write goes in by pieces; so two programs that append
    /// to one file, each through an `open` of its own, never mix their pieces.
    /// It comes after a position's lock and before every `SpinLock`.
    pub write_turn: Mutex,
    /// A leaf lock, never held across a user copy.
    pub data: SpinLock<ScratchData>,
}

/// What a scratch file holds. It is charged to `SCRATCH` until the file's
/// last owner drops it: a directory entry, or an open file.
pub struct ScratchData {
    bytes: Vec<u8>,
}

impl ScratchData {
    /// An empty file; `-ENOSPC` if there are `SCRATCH_MAX_FILES` already.
    fn new() -> Result<ScratchData, i64> {
        let mut usage = SCRATCH.lock();
        if usage.inodes >= SCRATCH_MAX_FILES {
            return Err(-ENOSPC);
        }
        usage.inodes += 1;
        Ok(ScratchData { bytes: Vec::new() })
    }

    /// How many bytes the file holds.
    pub fn size(&self) -> usize {
        self.bytes.len()
    }

    /// Copies the bytes from `pos` on to `out`, and returns how many.
    fn read_at(&self, pos: u64, out: &mut [u8]) -> usize {
        let rest = self.bytes.get(pos as usize..).unwrap_or(&[]);
        let n = rest.len().min(out.len());
        out[..n].copy_from_slice(&rest[..n]);
        n
    }

    /// Writes the front part of `piece` that the limits allow at `pos`, and
    /// returns its length. A gap before `pos` reads as zeros. `-EFBIG` at or
    /// past the end of the largest file (`generic_write_checks`), `-ENOSPC`
    /// if the file cannot grow at all, `-ENOMEM` if there is no memory.
    fn write_at(&mut self, pos: u64, piece: &[u8]) -> Result<usize, i64> {
        if pos >= SCRATCH_MAX_FILE as u64 {
            return Err(-EFBIG);
        }
        let pos = pos as usize;
        let len = self.bytes.len();
        let mut usage = SCRATCH.lock();
        // Only growth counts: old bytes can always be written again.
        let longest = SCRATCH_MAX_FILE.min(len + (SCRATCH_MAX_BYTES - usage.bytes));
        let end = (pos + piece.len()).min(longest);
        if end <= pos {
            return Err(-ENOSPC);
        }
        if end > len {
            self.bytes.try_reserve(end - len).map_err(|_| -ENOMEM)?;
            self.bytes.resize(end, 0);
            usage.bytes += end - len;
        }
        self.bytes[pos..end].copy_from_slice(&piece[..end - pos]);
        Ok(end - pos)
    }

    /// Makes the file empty, and gives its memory back.
    fn truncate(&mut self) {
        let old = core::mem::take(&mut self.bytes);
        SCRATCH.lock().bytes -= old.len();
    }
}

impl Drop for ScratchData {
    fn drop(&mut self) {
        let mut usage = SCRATCH.lock();
        usage.inodes -= 1;
        usage.bytes -= self.bytes.len();
    }
}

/// The directory in `dir`; `-ENOTDIR` for any other file.
fn directory(dir: &Inode) -> Result<&Directory, i64> {
    match &dir.kind {
        InodeKind::Dir(d) => Ok(d),
        _ => Err(-ENOTDIR),
    }
}

/// The file `name` in `dir`, made if it is missing, for an `open` with
/// `O_CREAT` (`lookup_open` and `ramfs_create`); the `bool` says whether it
/// is new. With `excl` (`O_EXCL`) an existing name gives `-EEXIST`, and
/// without it a directory gives `-EISDIR` (`namei.c:4805-4809`). To make a
/// file: `-EACCES` in a directory that is not writable, and `-ENOSPC` with
/// `SCRATCH_MAX_FILES` already there. Of `perm` only the read and write bits
/// count, so a scratch file can never be executed.
pub fn create(dir: &Arc<Inode>, name: &[u8], perm: u32, excl: bool) -> Result<(Arc<Inode>, bool), i64> {
    let d = directory(dir)?;
    let mut children = d.children.lock();
    if let Some(d) = children.map.get(name) {
        return match &d.inode {
            _ if excl => Err(-EEXIST),
            inode if inode.is_dir() => Err(-EISDIR),
            inode => Ok((inode.clone(), false)),
        };
    }
    if !d.writable {
        return Err(-EACCES);
    }
    let file = ScratchFile { write_turn: Mutex::new(), data: SpinLock::new(ScratchData::new()?) };
    let inode = Arc::new(Inode::new(S_IFREG | (perm & 0o666), InodeKind::File(FileData::Scratch(file))));
    children.insert(name, inode.clone());
    Ok((inode, true))
}

/// Removes the file `name` from `dir` (`vfs_unlink` and `simple_unlink`).
/// The file itself lives on while it is open. `-ENOENT` for a missing name,
/// `-EACCES` in a directory that is not writable, `-EISDIR` for a directory.
pub fn unlink(dir: &Arc<Inode>, name: &[u8]) -> Result<(), i64> {
    let d = directory(dir)?;
    let removed = {
        let mut children = d.children.lock();
        let is_dir = children.map.get(name).ok_or(-ENOENT)?.inode.is_dir();
        if !d.writable {
            return Err(-EACCES);
        }
        if is_dir {
            return Err(-EISDIR);
        }
        children.map.remove(name)
    };
    if let Some(d) = &removed {
        d.inode.drop_nlink();
    }
    // After the guard.
    drop(removed);
    Ok(())
}

/// Removes the entry `name` of `dir` again, which [`create`] has just made for
/// `inode`. A program on another CPU may have removed it by now, or even used
/// the name for another file; then there is nothing to do.
pub fn uncreate(dir: &Inode, name: &[u8], inode: &Arc<Inode>) {
    let Ok(d) = directory(dir) else { return };
    let removed = {
        let mut children = d.children.lock();
        let ours = children.map.get(name).is_some_and(|d| Arc::ptr_eq(&d.inode, inode));
        if ours { children.map.remove(name) } else { None }
    };
    if let Some(d) = &removed {
        d.inode.drop_nlink();
    }
    // After the guard.
    drop(removed);
}

/// Empties a scratch file, for `O_TRUNC` (`do_truncate`). Nothing else can
/// be opened with it, but a device, where it means nothing.
pub fn truncate(inode: &Inode) {
    if let InodeKind::File(FileData::Scratch(file)) = &inode.kind {
        let _turn = file.write_turn.lock();
        file.data.lock().truncate();
    }
}

/// How much a read or write copies from or to user memory at a time (M5
/// plan, Decision 11).
const CHUNK: usize = 256;

/// An open regular file.
pub struct RegularFile {
    pub inode: Arc<Inode>,
}

impl RegularFile {
    /// Copies the bytes from `pos` on to `to`. A piece that faults does not
    /// count: the call returns the bytes before it, or `-EFAULT` if there are
    /// none.
    fn copy_out(&self, start: u64, to: &mut Dest<'_>, count: usize) -> Result<usize, i64> {
        let InodeKind::File(data) = &self.inode.kind else { return Err(-EINVAL) };
        let mut buf_piece = [0; CHUNK];
        let mut done = 0;
        while done < count {
            // It stays below the file's size, once a byte was read.
            let pos = start + done as u64;
            let want = (count - done).min(CHUNK);
            let piece = match data {
                FileData::Archive(bytes) => {
                    let rest = bytes.get(pos as usize..).unwrap_or(&[]);
                    &rest[..rest.len().min(want)]
                }
                FileData::Scratch(file) => {
                    let n = file.data.lock().read_at(pos, &mut buf_piece[..want]);
                    &buf_piece[..n]
                }
            };
            if piece.is_empty() {
                break;
            }
            let arrived = to.put(done, piece);
            done += arrived;
            if arrived < piece.len() {
                return if done > 0 { Ok(done) } else { Err(-EFAULT) };
            }
        }
        Ok(done)
    }
}

impl FileOps for RegularFile {
    /// Copies from the file's position on, and moves it past the bytes that
    /// were copied. The caller has the position's lock.
    fn read(&self, file: &File, to: &mut Dest<'_>, count: usize) -> Result<usize, i64> {
        let pos = file.pos();
        let n = self.copy_out(pos, to, count)?;
        file.set_pos(pos + n as u64);
        Ok(n)
    }

    fn read_at(&self, pos: u64, to: &mut Dest<'_>, count: usize) -> Option<Result<usize, i64>> {
        Some(self.copy_out(pos, to, count))
    }

    fn seek(&self) -> Seek {
        Seek::Bytes { size: self.inode.size() }
    }

    /// Writes at the file's position, or at the end of the file with
    /// `O_APPEND`, and moves the position past each piece that was written.
    /// The call returns the bytes written before the first error, or
    /// that error if there are none. The caller has the file's
    /// [`write_turn`](ScratchFile::write_turn).
    fn write(&self, file: &File, from: &Source<'_>, count: usize) -> Result<usize, i64> {
        // `vfs_open` opens no archive file for writing.
        let InodeKind::File(FileData::Scratch(scratch)) = &self.inode.kind else { return Err(-EINVAL) };
        let mut buf_piece = [0; CHUNK];
        let mut done = 0;
        while done < count {
            let piece = &mut buf_piece[..(count - done).min(CHUNK)];
            let copied = from.get(done, piece).map_err(|_| -EFAULT);
            let written = copied.and_then(|()| {
                let mut data = scratch.data.lock();
                // `generic_write_checks`.
                let pos = if file.append() { data.size() as u64 } else { file.pos() };
                data.write_at(pos, piece).map(|n| (n, pos + n as u64))
            });
            match written {
                Ok((n, pos)) => {
                    file.set_pos(pos);
                    done += n;
                }
                Err(e) => return if done > 0 { Ok(done) } else { Err(e) },
            }
        }
        Ok(done)
    }
}

/// An open directory. It can be the `dfd` of `openat`, and `getdents64` lists
/// it, but it cannot be read (`generic_read_dir`, `libfs.c:223-227`).
pub struct DirFile;

impl FileOps for DirFile {
    fn read(&self, _: &File, _: &mut Dest<'_>, _: usize) -> Result<usize, i64> {
        Err(-EISDIR)
    }

    fn write(&self, _: &File, _: &Source<'_>, _: usize) -> Result<usize, i64> {
        Err(-EISDIR)
    }

    /// `dcache_dir_lseek` (`libfs.c:145-175`): a place in the list is one that
    /// `getdents64` has given, or 0 for the start.
    fn seek(&self) -> Seek {
        Seek::Listing
    }
}
