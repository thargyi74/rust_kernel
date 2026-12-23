# 05 — Files on ARM64

**Linux reference** v7.3 (`c03c1a14507d`), in `reference/linux`. All line numbers below refer to that tree. Links into our Rust code refer to the end of M4.

**What M5 should show.** A user program opens a file from the boot archive. It sends the contents through a pipe to another process. The receiver checks the bytes and sees end of file (EOF). The cpio parser also runs in host tests.

**Who owns the last reference?** A name lets you find a file. An open file holds a position. A file descriptor (fd) is a number in one process that refers to an open file. After `fork`, two processes can use the same open file. That explains both why their reads advance one position and why a pipe can stay open after the writer exits.

## Files read

The [M5 roadmap](../superpowers/plans/2026-11-25-rust-kernel.md#roadmap) lists these eleven files. The call flows also cite the headers and callers that connect them.

| Linux source | What to look for |
|---|---|
| `include/linux/fs.h:762-858`, `include/linux/fs.h:1255-1296`, `include/linux/fs.h:1919-1936`, `include/linux/fs.h:1996-2028` | Inode, open file and the two main operations tables |
| `fs/namei.c:2578-2782`, `fs/namei.c:4733-4848`, `fs/namei.c:4979-5035` | Walk to the parent, handle the last name, finish the open |
| `fs/open.c:934-1012`, `fs/open.c:1408-1440`, `fs/open.c:1545-1565` | Connect an open file to its operations, install or close an fd |
| `fs/read_write.c:554-583`, `fs/read_write.c:667-751` | Check access, dispatch I/O, update the position |
| `fs/file.c:383-528`, `fs/file.c:544-641`, `fs/file.c:679-731` | Copy, release, reserve and fill fd slots |
| `fs/file_table.c:179-231`, `fs/file_table.c:243-283`, `fs/file_table.c:486-527` | Allocate an open file and release its last reference |
| `fs/dcache.c:2475-2549`, `fs/dcache.c:2672-2713`, `fs/dcache.c:2977-2993` | Find a name, remove it or keep it alive |
| `fs/inode.c:223-288`, `fs/inode.c:1166-1175`, `fs/inode.c:1970-2065` | Initialize an inode and decide when to evict it |
| `fs/ramfs/inode.c:57-134`, `fs/ramfs/inode.c:189-200`, `fs/ramfs/inode.c:260-284` | Store a tree entirely in memory |
| `fs/pipe.c:305-480`, `fs/pipe.c:497-676`, `fs/pipe.c:792-829`, `fs/pipe.c:969-1140` | Reads, writes, wake-ups, last close and creation |
| `init/initramfs.c:197-319`, `init/initramfs.c:370-443`, `init/initramfs.c:520-581`, `init/initramfs.c:720-798` | Decode the archive, create files and wait for unpacking |

## How Linux does it

### 1. From the kernel image to PID 1

1. The build can generate a cpio archive or take one as input. Compression is optional. Assembly includes the bytes and records their length (`usr/Makefile:21-51`, `usr/Makefile:75-81`, `usr/initramfs_data.S:25-36`).
2. `start_kernel` calls `vfs_caches_init` → `mnt_init` → `init_rootfs` and `init_mount_tree` (`init/main.c:1172`, `fs/dcache.c:3521-3531`, `fs/namespace.c:6497-6499`). In v7.3 the writable rootfs sits on top of nullfs. Linux can choose tmpfs when configured. We follow the ramfs branch (`fs/namespace.c:6397-6434`, `init/do_mounts.c:498-520`).
3. `ramfs_fill_super` makes a directory inode for `/`. `d_make_root` attaches it to a root directory entry (dentry). The superblock stores that entry in `s_root` (`fs/ramfs/inode.c:260-284`, `fs/dcache.c:2219-2232`).
4. `rest_init` starts PID 1. `kernel_init` calls `init_userspace_fs` to set its root and working directory to the top mount. Kernel threads start in a separate nullfs (`init/main.c:681-697`, `init/main.c:1554-1565`, `fs/fs_struct.c:231-252`, `fs/namespace.c:6403-6415`).
5. During initcalls, `populate_rootfs` schedules `do_populate_rootfs`. The worker temporarily borrows PID 1's filesystem context. `unpack_initramfs` unpacks the built-in archive first. A bad built-in archive is fatal. An external initrd can follow (`init/main.c:1453-1461`, `init/initramfs.c:789-798`, `init/initramfs.c:720-750`, `include/linux/fs_struct.h:54-80`).
6. PID 1 calls `wait_for_initramfs` before `console_on_rootfs`. It checks whether the early init program, normally `/init`, is accessible. If so, `run_init_process` calls `kernel_execve`. Otherwise Linux prepares another root and has fallback names for init (`init/main.c:1675-1694`, `init/main.c:168`, `init/main.c:1590-1627`, `init/main.c:1472-1485`).

### 2. How a cpio entry becomes a ramfs file

**Initramfs** supplies an archive at boot. **Ramfs** holds the live tree. The virtual filesystem (VFS) gives unpacking, exec and user programs one way to reach that tree.

`unpack_to_rootfs` handles raw data, zero padding and decompressors. `write_buffer` runs a state machine. `read_into` can use a complete field in place or collect it across input chunks (`init/initramfs.c:520-581`, `init/initramfs.c:463-482`, `init/initramfs.c:251-284`).

A `newc` header is 110 bytes. Six bytes give the magic (`070701`). Thirteen fields of eight ASCII hex digits follow. The `070702` variant adds a byte sum in the check field. Linux accepts both (`init/initramfs_internal.h:6`, `init/initramfs.c:197-221`, `init/initramfs.c:287-319`, `Documentation/driver-api/early-userspace/buffer-format.rst:56-101`).

| Offset from header start | Meaning |
|---|---|
| 14 | Mode, including file type |
| 38 | Link count |
| 54 | Body length in bytes |
| 78, 86 | Device major and minor for a device node |
| 94 | Name length, including its final NUL |
| 102 | Check field, zero for `070701` |
| 110 | First byte of the name |

For a header at byte `h`, the body starts at `align4(h + 110 + namesize)`. The next header starts at `align4(body_start + filesize)`. Round **the sum** up to a multiple of four. The header alone ends two bytes before a four-byte boundary (`init/initramfs.c:77`, `init/initramfs.c:302-303`, `Documentation/driver-api/early-userspace/buffer-format.rst:41-54`).

1. `do_name` checks the NUL. `TRAILER!!!` clears the hard-link table. Linux allows a missing trailer and multiple archives. A hard link can reuse a name remembered by device, inode number and type (`init/initramfs.c:94-121`, `init/initramfs.c:355-386`, `init/initramfs.c:576-580`).
2. For a directory it calls `init_mkdir`. For a device it calls `init_mknod`. For an ordinary new file it opens with create and truncate, sets metadata and enters `CopyFile`. `do_copy` uses `xwrite` → `kernel_write`, drops the open file and checks the sum when present (`init/initramfs.c:387-443`, `init/initramfs.c:34-63`).
3. In ramfs, `ramfs_create` calls `ramfs_mknod` → `ramfs_get_inode` → `new_inode`. The inode gets operations for its type and an unevictable mapping. `d_make_persistent` attaches it to the name and takes an extra dentry reference (`fs/ramfs/inode.c:57-134`, `fs/inode.c:1166-1175`, `fs/inode.c:332-357`, `fs/dcache.c:2977-2993`).
4. The name stays in the dentry cache. The bytes stay in the page cache. Ramfs uses generic reads and writes with `ram_aops`. There is no disk writeback. `simple_write_begin` and `simple_write_end` zero uncovered regions of a new page, including after a short copy (`fs/ramfs/file-mmu.c:41-50`, `fs/libfs.c:943-964`, `fs/libfs.c:989-1029`).

### 3. Opening a name and assigning an fd

Consider `openat(AT_FDCWD, "/etc/message", O_RDONLY, 0)`.

1. `openat` → `do_sys_open` → `do_sys_openat2` builds the flags and copies the name into kernel memory. An empty ordinary path gives `-ENOENT`. No NUL within `PATH_MAX` gives `-ENAMETOOLONG` (`fs/open.c:1408-1440`, `include/linux/fs.h:2587-2590`, `fs/namei.c:161-231`).
2. `FD_ADD` reserves a free number **before** evaluating `do_file_open`. `alloc_fd` looks for the lowest available slot, records close-on-exec there and respects the process limit. The slot has no file yet. Linux strips `O_CLOEXEC` from the open file flags (`fs/open.c:1201-1222`). A failed open releases the reservation (`include/linux/file.h:162-204`, `include/linux/file.h:224-253`, `fs/file.c:544-641`).
3. `do_file_open` → `path_openat` allocates a fresh `struct file`. It first tries a read-copy-update (RCU) walk, which avoids taking a reference at every step. On `-ECHILD` it retries with references. On `-ESTALE` it requests revalidation (`fs/namei.c:4979-5035`, `fs/file_table.c:243-283`).
4. `path_init` starts at the root for an absolute path, ignoring the dirfd. A relative path starts at the working directory for `AT_FDCWD` or the directory named by the fd. An unknown fd gives `-EBADF`, a non-directory `-ENOTDIR` (`fs/namei.c:2718-2769`).
5. `link_path_walk` checks search permission, skips repeated slashes and walks `etc`. `walk_component` handles `.` and `..` specially. Otherwise `lookup_fast` checks the cache. A miss can reach `lookup_slow` and the parent's `i_op->lookup`. Ramfs already keeps every existing name, so `simple_lookup` can report absence with a negative dentry (`fs/namei.c:2578-2674`, `fs/namei.c:2265-2289`, `fs/namei.c:1843-1939`, `fs/libfs.c:69-83`).
6. `open_last_lookups` handles `message` separately. On a miss `lookup_open` locks the parent, rechecks the name and can call `i_op->create` for `O_CREAT`. The parent lock is exclusive for creation. A competing exclusive create must see the winner (`fs/namei.c:4733-4783`, `fs/namei.c:4457-4489`, `fs/namei.c:4527-4569`, `fs/namei.c:4805-4809`).
7. `do_open` checks the type and calls `may_open` → permission checks, then `vfs_open` → `do_dentry_open`. The file holds the path, obtains the inode's file operations and calls the optional `open` method. Truncation of an existing regular file comes after a successful open (`fs/namei.c:4819-4848`, `fs/namei.c:4231-4271`, `fs/open.c:1096-1111`, `fs/open.c:934-1012`).
8. `fd_publish` transfers the file reference to the reserved slot through `fd_install` (`include/linux/file.h:224-233`, `fs/file.c:676-701`). Kernel callers can use `filp_open` → `file_open_name` → `do_file_open` and keep the file directly (`fs/open.c:1368-1394`).

**The first three fds.** The default archive lists `/dev/console` as a character device, major 5, minor 1 (`usr/default_cpio_list:4-5`, `include/uapi/linux/major.h:19`). `init_special_inode` sets `def_chr_fops`. `chrdev_open` looks up the device number and switches to the driver's operations (`fs/inode.c:2678-2685`, `fs/char_dev.c:449-452`, `fs/char_dev.c:370-416`, `drivers/tty/tty_io.c:3653-3659`, `drivers/tty/tty_io.c:473-484`). PID 1 opens the console **once** for reading and writing. Three `init_dup` calls install references to that file in slots 0, 1 and 2. PID 1 then drops the temporary reference (`init/main.c:1631-1644`, `fs/init.c:209-218`).

### 4. Reading, writing and sharing the position

1. `read` and `write` enter `ksys_read` and `ksys_write`. The `fd_pos` guard gets the file. A missing fd gives `-EBADF`. For a shared regular file, `fdget_pos` takes a mutex. Leaving scope releases it (`fs/read_write.c:699-751`, `include/linux/file.h:76-85`, `fs/file.c:1217-1267`).
2. `file_ppos` supplies a position for a regular file and returns `NULL` for a stream. The syscall works on a local position and saves it back on a nonnegative return. `stream_open` also removes seeking and positional I/O (`fs/read_write.c:699-742`, `fs/open.c:1627-1634`).
3. `vfs_read` or `vfs_write` checks access mode, operation support and the user range. `rw_verify_area` checks the count, position and permissions. The VFS caps the count at `MAX_RW_COUNT` and calls the method, using `new_sync_read` or `new_sync_write` for iterator operations (`fs/read_write.c:554-583`, `fs/read_write.c:667-697`, `fs/read_write.c:453-498`, `fs/read_write.c:585-600`, `include/linux/fs.h:2447`).
4. For ramfs, `generic_file_read_iter` reaches `filemap_read`. It stops at file size, copies from cached pages and advances by the bytes copied. Earlier progress wins over a later error. `generic_file_write_iter` locks the inode, checks the write and reaches `generic_perform_write` for buffered data (`mm/filemap.c:2975-3017`, `mm/filemap.c:2821-2839`, `mm/filemap.c:2875-2899`, `mm/filemap.c:4508-4523`, `mm/filemap.c:4491`, `mm/filemap.c:4374-4396`).

**Example.** Open a file containing `ABCDE`. Read `AB` and fork. If the child reads one byte and then exits, the parent's next read starts at `D`. A second `openat` of the same path starts at `A`. A fresh open initializes another `f_pos` to zero (`fs/file_table.c:219-231`).

Here is the state just after the child reads `C`, before it exits, if the parent has also opened the file again.

```text
parent fd 3 ─┐
             ├── open file A (position 3) ─┐
child  fd 3 ─┘                             ├── inode holding ABCDE
parent fd 4 ──── open file B (position 0) ─┘
```

### 5. What changes on fork, exec, close and exit

| Operation | Linux behavior and reason |
|---|---|
| `fork` | `copy_files` → `dup_fd` copies the table and flags. Each populated slot gets another reference to the same file. A reserved but unfilled slot becomes free in the child. `CLONE_FILES` instead shares the table itself (`kernel/fork.c:2307`, `kernel/fork.c:1669-1696`, `fs/file.c:436-472`). |
| `dup3` | Check the source, target and flags. Replace the target under the table lock, then close the displaced file outside the lock. The new slot gets its own close-on-exec bit (`fs/file.c:1423-1460`, `fs/file.c:1325-1343`). |
| `execve` | `alloc_bprm` opens with `MAY_EXEC` before counting argument pointers. The file must be regular and Linux requests write exclusion (`fs/exec.c:1918-1929`, `fs/exec.c:1581-1582`, `fs/exec.c:1510-1526`, `fs/exec.c:769-806`). After the point of no return, Linux unshares the table and closes marked fds before `exec_mmap` (`fs/exec.c:1161-1201`, `fs/exec.c:1221`, `fs/file.c:890-924`). |
| `close` | `file_close_fd` clears the slot under lock. The number can be reused immediately. The syscall then flushes and calls `fput_close_sync`. The final reference runs `__fput`, including `release`, `dput`, `mntput` and freeing the file. Other `fput` paths can defer this work (`fs/open.c:1545-1565`, `fs/file.c:878-888`, `fs/file.c:714-731`, `fs/file_table.c:615-619`, `fs/file_table.c:486-527`, `fs/file_table.c:563-592`). |
| `unlinkat` | `filename_unlinkat` → `vfs_unlink` → ramfs `simple_unlink` drops a link and the persistent dentry reference. `d_delete_notify` calls `d_delete`. A still-used dentry leaves the lookup hash, so an existing open file can keep using the old inode (`fs/namei.c:5739-5748`, `fs/namei.c:5713-5722`, `fs/namei.c:5648-5664`, `fs/libfs.c:787-811`, `fs/dcache.c:1046-1054`, `include/linux/fsnotify.h:374-382`, `fs/dcache.c:2693-2713`). |
| `exit` | `do_exit` calls `exit_files` before `exit_notify`. It detaches the table. Its last owner closes all populated slots. A parent need not reap a child to release the child's pipe ends (`kernel/exit.c:981-998`, `fs/file.c:474-528`). |

### 6. An anonymous pipe between two processes

1. `pipe2` → `do_pipe2` → `__do_pipe_flags` validates flags. `create_pipe_files` makes a private pipe inode, one reader and one writer. Both files point at the same pipe. Each is a stream. Slot 0 in the result array is the read end (`fs/pipe.c:1115-1140`, `fs/pipe.c:1065-1098`, `fs/pipe.c:969-1063`, `fs/file_table.c:415-440`, `fs/file_table.c:471-482`).
2. Linux reserves both numbers and copies two `int` values to user memory **before** installing either file. Failure to reserve the second number releases the first. A copy fault releases both numbers and files and returns `-EFAULT` (`fs/pipe.c:1077-1098`, `fs/pipe.c:1121-1134`).
3. `pipeanon_fops` selects `anon_pipe_read`, `anon_pipe_write` and `pipe_release` (`fs/pipe.c:1340-1349`). The pipe starts with up to 16 buffer slots by default, subject to limits. Slots describe ranges in pages. A writer can merge data into the last page or add a page. A reader advances the offset and releases an exhausted buffer (`include/linux/pipe_fs_i.h:5`, `fs/pipe.c:877-915`, `fs/pipe.c:551-623`, `fs/pipe.c:396-442`).

For ordinary pipes and nonzero requests, the first decision depends on both data and live ends.

| Condition | Result |
|---|---|
| Data available, even after the last writer closes | Read the available bytes up to the requested count. A short read can succeed. |
| Empty, writers remain | Wait on `rd_wait`, or return `-EAGAIN` for nonblocking I/O. |
| Empty, no writers | Return 0 (EOF). |
| No readers | Send `SIGPIPE` for an ordinary write. Return `-EPIPE` if nothing was written. |
| No room for the write, readers remain | Wait on `wr_wait` or report `-EAGAIN` if nonblocking with no progress. A large write can return a partial count. |

4. A zero-length request succeeds at the pipe methods. For blocking requests the code drops the mutex before waiting, then locks and checks again. The wait macro registers the task and sets its state **before** rechecking the condition and calling `schedule`. This closes the gap where a wake-up could be lost (`fs/pipe.c:344-357`, `fs/pipe.c:445-479`, `fs/pipe.c:530-541`, `fs/pipe.c:576-583`, `fs/pipe.c:626-675`, `include/linux/wait.h:622-633`, `include/linux/wait.h:302-327`, `kernel/sched/wait.c:290-320`).
5. `fork` creates more references to the two files. The pipe still has one reader file and one writer file. Only the last release of each file decrements its side's count. Losing the last peer wakes sleepers. The last file releases the pipe and remaining buffers (`fs/pipe.c:792-829`, `fs/pipe.c:926-950`).

**A common hang.** After `fork`, the parent must close its own write end if it wants to read to EOF. Even when the child exits, the parent's copy would keep the writer alive. Conversely, keeping the read end open in a writer can leave it asleep forever on a full pipe.

## Key data structures

| Object | What it holds and what keeps it alive |
|---|---|
| `super_block`, `path` | A filesystem instance holds its root dentry. A path pairs a mount with a dentry. An open file takes a reference to its path and drops it on release (`include/linux/fs/super_types.h:135-153`, `include/linux/path.h:8-11`, `fs/open.c:941-943`, `fs/file_table.c:519-526`). |
| `dentry`, `nameidata` | A dentry holds a parent, name and optional inode. A negative dentry records absence. A lookup with a reference pairs with `dput`. The caller keeps `nameidata` for one walk and terminates the walk before returning (`include/linux/dcache.h:93-121`, `fs/dcache.c:2555-2576`, `fs/namei.c:728-751`, `fs/namei.c:4994-5000`). |
| `inode`, `address_space` | The inode holds mode, size, link and reference counts, operations and a page mapping. A dying dentry drops its inode reference with `iput`. On the last one ramfs chooses eviction. The default eviction path discards cached pages and destroys the inode (`include/linux/fs.h:762-858`, `include/linux/fs.h:471-485`, `fs/dcache.c:824-826`, `fs/dcache.c:457-480`, `fs/inode.c:2054-2064`, `fs/ramfs/inode.c:214-218`, `fs/inode.c:1954-1958`, `fs/inode.c:1979-2015`, `fs/inode.c:821-847`). |
| `inode_operations`, `file_operations` | The directory inode supplies lookup, create and unlink. The open file supplies read, write and release. Ramfs shares static tables between objects (`include/linux/fs.h:1996-2015`, `include/linux/fs.h:1919-1936`, `fs/ramfs/inode.c:189-200`, `fs/ramfs/file-mmu.c:41-55`). |
| `files_struct` → `fdtable` → `file` | A task refers to a table owner. The table holds pointers and bitmaps for open and close-on-exec slots. Each installed slot holds a file reference. Position, access mode, status flags and private data belong to the open file (`include/linux/sched.h:1202-1207`, `include/linux/fdtable.h:26-57`, `include/linux/fs.h:1255-1296`). |
| `pipe_inode_info`, `pipe_buffer` | The pipe owns a mutex, two wait queues, counts and a ring. Each live slot holds a page, offset, length and operations used to release it (`include/linux/pipe_fs_i.h:102-128`, `include/linux/pipe_fs_i.h:29-35`, `fs/pipe.c:313-318`). |

## Engineering techniques worth stealing

- **Give reservations a lifetime.** Linux's `FD_PREPARE` cleanup handles every early return. In Rust a guard can give back an unpublished slot on `Drop`. The guard should own the reservation and release the table lock while the syscall works.
- **Separate a name from an open file.** Removing and recreating `/tmp/x` lets a new lookup find new bytes while an old fd still reads the original. This also explains why a quota must count unlinked files that are still open.
- **Make the operation visible only after the copy succeeds.** Linux advances a pipe buffer only after the copy for that piece succeeds (`fs/pipe.c:418-426`). The same rule protects an fd pair or a shared file position on a fault.
- **Treat wake-up as a reason to look again.** Another reader can take the data first. A close can also wake a reader. The condition tells the task whether to transfer, finish or sleep again.

## Our Rust design and why it differs

These are proposals for discussion. They assume the A answers below. M5 still runs on one CPU, with one thread per process. The [Redox study](redox-overview.md) recommended keeping file operations inside the kernel. The [M4 study](04-processes.md) left the program table and console shortcuts for M5.

### One archive and one tree

- **Build.** Have [xtask](../../xtask/src/main.rs) write one deterministic, uncompressed `newc` archive from its explicit program list. Include the six current ELF files, the new test program, `junk` with execute permission for the `-ENOEXEC` test, `etc/message`, `tmp`, `dev` and `dev/console`. Emit directories before children. Use fixed metadata and relative byte names. Generate the same input for clippy and the kernel build. Replace [the per-program table](../../kernel/src/usr/initramfs_data.rs) with one `include_bytes!`. No host cpio dependency.
- **Parse.** A safe `klib` iterator borrows names and data from a slice. Decode all 13 hex fields. Check each addition, alignment and slice end before indexing. Require one trailing NUL in each name, zero check field, zero padding, a zero-length `TRAILER!!!` entry and only zero bytes after it. Recognize the trailer before type checks. Return a typed error with the byte offset. This is a stricter subset than Linux's format.
- **Unpack.** Build a private tree, then publish it once. Reject absolute archive names, empty components, `.`, `..`, duplicate paths, missing parents, overlong components, links, unsupported types and bodies on directories or devices. Accept just the console device at `dev/console` with numbers 5 and 1. Bound entries and depth. A malformed built-in archive should stop boot with a clear error. No fallback program table can hide a failed unpack.
- **Storage.** Let immutable regular inodes borrow `&'static [u8]` from the embedded archive. The existing [ELF loader](../../kernel/src/fs/binfmt_elf.rs) already takes `&[u8]` and copies loadable segments into private pages. Linux links the archive into init memory and can free it after extraction (`arch/arm64/kernel/vmlinux.lds.S:278-285`, `include/asm-generic/vmlinux.lds.h:998-1003`, `init/main.c:1565-1575`). Our kernel must keep these bytes for the life of the tree.

**A size check on the Mac.** On 2026-12-16 the six existing debug ELF files totaled 3,900,808 bytes. I measured a trial archive of just those files in `target/aarch64-unknown-none-softfloat/debug/user-bin`.

```sh
wc -c init hello fault undef forktest spin
printf '%s\n' init hello fault undef forktest spin | /usr/bin/cpio -o -H newc | wc -c
```

The archive was 3,901,952 bytes. For `init`, `namesize = 5`. The ELF magic appeared at byte 116 and the next header at byte 832,116. Our [buddy allocator](../../klib/src/mm/buddy.rs) tops out at 4 MiB per block. Copying the entire archive into a single heap buffer would leave little room for growth. Borrowing each body also avoids a second copy of debug data. This measurement used the existing M4 binaries. A rebuild can change the sizes.

### VFS and ramfs

| Linux idea | Proposed Rust equivalent | Why |
|---|---|---|
| Inode operations and file operations | Safe `InodeOps` for lookup, creation and opening, and `FileOps` for I/O on an open object. Use `Send + Sync` trait objects in `kernel/src/fs/`. Keep byte parsing, path components, slot selection and ring arithmetic host-testable in `klib`. | Regular files, pipes and the console use the same syscall path. Hardware access and user copies stay in `foundation`. |
| Mounts, dentries and lookup caches | One root. A directory owns its child entries by byte name. An entry holds an `Arc` to its inode. Use weak parent links for `..`, with the root as its own boundary. A missing key means absent. | No disk lookup, negative cache, RCU or strong parent-child cycle. |
| Page cache and write exclusion for exec | Keep archive files immutable. Allow bounded, non-executable scratch files only inside the resolved `/tmp` directory. Cap live scratch inodes, file size and total allocated storage. Charge an unlinked file until its last owner drops it. | Protect boot programs from replacement. Checking the resolved directory also handles `/tmp/../init` correctly. Scratch is shared until credentials exist. |
| `files_struct` and `file` | Give each [Task](../../kernel/src/kernel/task.rs) a locked table of 64 slots initially, with free, reserved and installed states. An installed slot holds `Arc<OpenFile>` and a close-on-exec bit. The open file holds access mode, status flags, operations and a shared position for regular files. | A bounded scan finds the lowest free fd. Opening twice gives two positions. Copying slots shares a position. Return `-EMFILE` when full. |
| Character devices and TTY | A console inode opens a stream backed by [console::write_bytes](../../foundation/src/console.rs). Preserve arbitrary bytes and the current newline conversion. Until M6, return `-EIO` for a nonempty console read. | Reuse the PL011 output path. Keep early boot and panic output independent of the fd table. |

**Path rules.** Share the walker between `openat`, `unlinkat` and exec. Copy a user path once, without a lock. Work in bytes. Allow 255 bytes per name and 4096 per path including NUL (`include/uapi/linux/limits.h:12-14`). Start relative paths at a directory fd or the working directory, fixed at `/` for M5. Resolve each component in order. `/missing/../init` must fail at `missing`. `/init/` and `/init/../etc` must fail with `-ENOTDIR`. Support repeated slashes and `.`. Clamp `..` at root. Leave symlinks, mount crossings and `chdir` for later.

### Where M4 changes

1. **Boot.** [kernel_init](../../kernel/src/init/main.rs) runs [leak_selftest](../../kernel/src/kernel/sched/selftest.rs) **before** it execs `/init`. That test already execs `/forktest` through [a kernel helper](../../kernel/src/kernel/umh.rs). Populate the tree and install one console open in slots 0–2 before the test. Give the helper its own references to the standard streams. Ordinary kernel threads can keep an empty table.
2. **Fork.** Copy installed slots and their individual flags before [sys_clone](../../kernel/src/kernel/fork.rs) publishes the child. Continue to reject `CLONE_FILES`. A child closing fd 1 leaves its parent's fd 1 intact.
3. **Exec.** [sys_execve](../../kernel/src/fs/exec.rs) currently copies the argument arrays first. Resolve the path and keep a handle to the executable first, as Linux does. Then a missing program with bad arguments gives `-ENOENT`. Require a regular executable. Pass the same resolved object to the ELF loader without using a user fd. Close marked fds after all fallible work succeeds, outside the `mm` lock. A failed exec must leave the old image and fds usable.
4. **Exit.** [do_exit](../../kernel/src/kernel/exit.rs) leaves a zombie in the process tree. Detach and drop the fd table before notifying the parent. Waiting for `Task::drop` could deadlock a parent that reads to EOF before calling `wait4`. Drop displaced files outside the table, process tree and run queue locks. The last pipe end may wake another task.

### ARM64 calls for the proposed scope

The numbers come from `scripts/syscall.tbl:35-36`, `scripts/syscall.tbl:48` and `scripts/syscall.tbl:74-83`. Keep [the existing register decoder](../../klib/src/syscall.rs) and [user syscall stubs](../../user/src/sys.rs). The decoder currently tests 63 as unknown. That test changes once `read` exists.

| Number | Call | M5 behavior |
|---|---|---|
| 24 | `dup3(oldfd, newfd, flags)` | Redirect a stream. Allow 0 or `O_CLOEXEC`. Equal fds give `-EINVAL`. |
| 35 | `unlinkat(dirfd, path, flags)` | Remove a scratch file with flags 0. Keep any open handle valid. |
| 56 | `openat(dirfd, path, flags, mode)` | Read, write or both as allowed. Support `O_DIRECTORY`, `O_CLOEXEC` and scratch create, exclusive create and truncate. |
| 57 | `close(fd)` | Remove one slot. A second close without reuse gives `-EBADF`. |
| 59 | `pipe2(pair, flags)` | Two 32-bit fds in read, write order. Accept `O_CLOEXEC` and `O_NONBLOCK`. |
| 63, 64 | `read(fd, buf, count)`, `write(fd, buf, count)` | Dispatch through the fd. Replace [the 0–2 special case](../../kernel/src/fs/read_write.rs). A directory read gives `-EISDIR` (`fs/libfs.c:223-236`). |

Keep `dirfd` signed (`AT_FDCWD = -100`), ordinary fds unsigned 32-bit, flags 32-bit, mode 16-bit, pointers and counts 64-bit (`include/uapi/linux/fcntl.h:106-108`, `include/linux/types.h:23`, `arch/arm64/include/asm/syscall_wrapper.h:49-70`). ARM64 overrides `O_DIRECTORY` to bit 14. `O_NONBLOCK` is bit 11 and `O_CLOEXEC` bit 19 (`arch/arm64/include/uapi/asm/fcntl.h:23-28`, `include/uapi/asm-generic/fcntl.h:18-43`, `include/uapi/asm-generic/fcntl.h:65-67`). Reject unsupported flags explicitly with `-EINVAL`. Linux masks some unknown bits on legacy `openat` (`fs/open.c:1185-1198`). Leave `getdents64`, `lseek` and the rest of the shell's needs for M6.

### Copies, blocking and pipe ownership

[User copies](../../foundation/src/uaccess.rs) can fault after touching part of a buffer. [The fault handler](../../kernel/src/mm/memory.rs) can take the run queue and address-space locks and allocate pages. [schedule](../../kernel/src/kernel/sched/core.rs) requires all spinlocks released.

- **Look up once.** Clone the file reference under the fd lock. Release the lock, check the access mode and validate the whole user range. For zero bytes, align [access_ok](../../klib/src/mm/layout.rs) with Linux's upper bound (`arch/arm64/include/asm/uaccess.h:31-53`, `include/asm-generic/access_ok.h:31-41`). Never allocate a buffer sized by the caller's count.
- **Copy in bounded pieces.** For writes, stage bytes in kernel memory before committing them. For reads, inspect the next bytes, copy out, then advance the offset or consume pipe data only for a successful piece. On fault return earlier completed bytes or `-EFAULT`. A failed copy can still touch the user's destination. M4's helpers report success or failure for a whole piece. Linux regular reads can report finer progress.
- **Keep the read position stable.** On M5's one CPU, user copies can demand-map a page but do not schedule. No other process runs between inspecting and committing a piece if that path never yields. Sleep only before inspecting it. Before adding kernel preemption, sleeping faults or M7, serialize that interval with a sleepable lock or a reservation. A spinlock across the copy would violate the fault rules.
- **Own each end once.** Two open files each own one endpoint on an `Arc<Pipe>`. Their final drops close their sides and wake peers. Use a bounded byte ring, for example 8 KiB. Keep writes of up to `PIPE_BUF` bytes atomic (4096 bytes, `include/uapi/linux/limits.h:14`). Two writers must never interleave bytes within one such write. For writes up to that limit, check peers and space, stage the whole request and commit it together. If space is short, wait or return `-EAGAIN` without a partial write. Recheck after waking. Larger writes can make progress in pieces. A broken pipe gives `-EPIPE` before progress. `SIGPIPE` waits for M6.
- **Keep sleep and wake paired.** Under the pipe lock check readiness. If blocked, register a weak task reference on the correct queue and mark the task `Interruptible` before unlocking. Release the guard before `schedule()`. On data, freed space or last close, collect affected waiters, unlock and call `wake_up_process`. Wake blocked writers even if the ring was only partly full. A 4096-byte write can be waiting for the last few bytes of space. Recheck and remove stale registrations on every return. M4's child-exit wake can also wake a parent blocked on a pipe. Weak links avoid a pipe → task → fd → pipe cycle.
- **Bound resources.** Limit live pipe storage across tasks as well as per table. Use fallible allocation for variable buffers and return errors on limits. A table limit alone cannot prevent many children from exhausting memory. It also cannot provide isolation between users.

### What would demonstrate the design

- **Host.** Check a known `newc` fixture independently of the writer and round-trip the generated archive. Cover all four padding cases, truncation at every byte of a small archive, invalid hex, oversized lengths, bad names, duplicate entries, forbidden device numbers and missing trailer. Exercise slot reuse, rollback and ring wraparound.
- **QEMU.** Let a parent create a close-on-exec pipe and fork. The child redirects fd 1 to the writer with `dup3` and execs a program that opens `/etc/message` and copies it to stdout. The new fd 1 survives exec. The program checks that the original two pipe fds are closed before opening the file, which can reuse their numbers. The parent closes its writer, compares the bytes, checks EOF **before** waiting, then checks the child's exit status. Use a payload larger than the ring and small reads to exercise short transfers. Keep the timeout.
- **Failure cases.** Force a full pipe and an empty pipe, including a peer closing while the other sleeps. Have two writers send distinct `PIPE_BUF` records and verify the stream contains whole records. Check that a bad `pipe2` pointer or only one free slot leaks neither fd. Retry a failed read with a good buffer and recover the same bytes. Check sharing after fork, a separate open, failed exec with marked fds, and unlink while open. Repeat creation and close with live file and pipe counts. M4's free-page comparison can miss small leaked objects.

### Decisions carried from M4

| M4 item | Recommendation for M5 |
|---|---|
| Copy-on-write fork, ASIDs, lazy TLB and moving the image high | Keep M4's page copies, full flush and low image. Sharing an open file needs no shared user pages. Revisit with the M6 workload and before M7. |
| `brk`, `mmap`, `munmap`, FP/SIMD | Leave for M6's C library. M5 can read bytes and load static ELF segments with today's machinery. |
| Signals, syscall restart and first return to user mode | Use wake-ups, EOF and `-EPIPE` now. Revisit `SIGPIPE`, `SIGCHLD`, `-ERESTARTSYS`, trap defaults and `ret_from_fork` together in M6. |
| Wake-up preemption and kernel-thread DAIF masks | Keep the M4 tick and masks. A blocked task explicitly schedules. Measure pipe handoff latency before changing scheduling policy. |
| Credentials and `CAP_SYS_BOOT` | Protect the boot tree by construction. Full permissions and the unrestricted `reboot` call remain open for M6. M5 assumes trusted test programs. |

## Open questions

The user answered on 2026-12-16: option A for all five questions.

1. **How should the archive reach the kernel?**
   - **A (recommended).** Embed one uncompressed `newc` archive built by `xtask`. This keeps the current boot command and lets files borrow their bytes.
   - **B.** Pass an external archive with QEMU `-initrd`. It can change without relinking. We would also need to validate the device-tree bounds and reserve that memory (`drivers/of/fdt.c:806-834`, `init/initramfs.c:617-654`).
   - **Answer (user, 2026-12-16): A.**

2. **Should programs be able to create files?**
   - **A (recommended).** Allow bounded writes, creation and removal under `/tmp`. Keep boot files immutable. This teaches why removing a name leaves open handles alive.
   - **B.** Populate ramfs only at boot. Keep regular files read-only in M5 and defer scratch storage and `unlinkat`.
   - **Answer (user, 2026-12-16): A.**

3. **Should M5 support redirecting standard output?**
   - **A (recommended).** Include `dup3`. The child can run an ordinary program with stdout connected to the pipe, and we can check inheritance across exec.
   - **B.** Pass data directly through the inherited pipe fds. Leave `dup3` for M6's shell.
   - **Answer (user, 2026-12-16): A.**

4. **Which pipe modes should we support?**
   - **A (recommended).** Blocking and nonblocking pipes. Both use the same readiness checks. Nonblocking calls make full and empty cases easy to test.
   - **B.** Blocking only. Still test wake-ups, EOF and broken pipes. Add `O_NONBLOCK` in M6.
   - **Answer (user, 2026-12-16): A.**

5. **When should console input work?**
   - **A (recommended).** Support output now. Return `-EIO` on nonempty console reads until M6 adds the TTY.
   - **B.** Add raw serial input now. This brings receive interrupts, buffering and input wake-ups into M5.
   - **Answer (user, 2026-12-16): A.**

## What really happened (M5 built 2026-12-19 to 2026-12-23)

**The real boot log** (QEMU 11.1.3 `virt`, `cortex-a72`, 512 MiB, debug build), only the lines that M5 added or changed. `README.md` has the whole log.

```
Memory: 514564K/524288K available (592K kernel code, 84K rwdata, 6312K rodata, 9724K reserved)
rust_kernel: rootfs: 15 entries unpacked from the built-in initramfs
rust_kernel: path walk self-test OK
rust_kernel: leak self-test OK (5 runs of forktest, fstest and pipetest; pages, files, pipes and scratch unchanged): 128592 pages free
fstest: open and read /etc/message OK
fstest: a second open has its own position OK
fstest: read to EOF OK
fstest: read into a bad buffer gives -EFAULT, position kept OK
fstest: path lookup errors OK
fstest: directories and open flags OK
fstest: openat relative to a directory fd OK
fstest: close, and the lowest free fd is reused OK
fstest: dup3 shares a position and replaces the target OK
fstest: 64 fds, then -EMFILE OK
fstest: fork shares the open file, not the table OK
fstest: a failed exec keeps every fd OK
fstest: exec closes close-on-exec fds only OK
fstest: create, write and read back /tmp/a OK
fstest: the boot files cannot be changed OK
fstest: an unlinked file lives while it is open OK
fstest: /tmp limits give -ENOSPC and -EFBIG OK
init: fstest[134] exited with code 0
pipetest: pipe2 gives a read end and a write end OK
pipetest: read with a bad buffer keeps the data OK
pipetest: nonblocking empty and full OK
pipetest: EOF after the writer closes OK
pipetest: write with no reader gives -EPIPE OK
pipetest: pipe2 with a bad pointer leaks no fd OK
pipetest: pipe2 with one free slot gives -EMFILE OK
pipetest: a blocked reader wakes at EOF OK
pipetest: a blocked writer gets -EPIPE when the reader goes OK
pipetest: cat /etc/message through a pipe: 12288 bytes, then EOF OK
pipetest: two writers' 4096-byte records stay whole OK
init: pipetest[139] exited with code 0
reboot: Power down
```

**The numbers:**
- **The archive** has 15 entries. Its files are borrowed from the image, so unpacking copies no file bytes.
- **The leak self-test** runs `forktest`, `fstest` and `pipetest` five times after a warm-up. The free pages, open files, pipes, scratch files and scratch bytes are all unchanged.
- **The exit test** moves 12,288 bytes through an 8 KiB pipe in 100-byte reads, so both sides must sleep and wake each other.

**How it was built.** Three parts, 13 tasks, and a fresh Opus review at the end of each part. No new `unsafe`, and `foundation` did not change.
- Part 1 (the pure parts in `klib`): one Important issue. The path walk collected its components in a `Vec`: 48 KiB for a hostile path, and a panic if that failed. It now allocates nothing.
- Part 2 (the tree and file descriptors): no kernel bug. One test hole was fixed: `fstest` did not see a failed exec that loses its close-on-exec fds.
- Part 3 (scratch files and pipes): no kernel bug. One Important test gap was fixed. In `pipetest` steps 8 and 9 the parent slept and its child closed the pipe by exiting. But a child's exit wakes its parent wherever it sleeps, so the steps passed even when closing a pipe end woke nobody. Now the child sleeps too, and only the close can wake it.

**Changes made while building** (the full list, with what each costs if wrong, is in the plan's ledger, `.superpowers/sdd/2026-12-16-m5-files/progress.md`, which git ignores):
- **Forked fds came early.** `fork` copies the fd table since Task 7, not Task 9: without it no forked program has a console.
- **`O_CREAT | O_EXCL` on `/`, `.` or `..`** gives `-EEXIST`, as in Linux (`namei.c:4806-4807`). The plan said `-EISDIR`, which is right only without `O_EXCL`.
- **An open that fails after it made a file** (`-ENFILE`) removes the file again. Linux takes the open file first, so it makes none.
- **`pipetest` step 9** fills the pipe before the fork, so a slow machine cannot make it fail.
- **A leaked file in the leak test's mutation** must have an inode. A leaked pipe end makes `pipetest` wait for ever, before the leak test compares anything.
- **Mutation checks** showed that the tests can fail: no wake-up after a read, no wake-up when an end closes, `exit` without closing the fds, broken `PIPE_BUF` writes, and leaked files and pipes.

**Where we differ from Linux on purpose:**
- Unknown `openat` flags give `-EINVAL`; Linux ignores them.
- A pipe write copies its bytes in first, so a bad buffer gives `-EFAULT` where Linux gives `-EPIPE` or `-EAGAIN`.
- Every waiter on a pipe is woken. Linux wakes one writer or reader at a time.
- There is no `SIGPIPE`: a write with no reader only gives `-EPIPE`.

**Before later milestones:**
- **M6:** `lseek`, `getdents64`, `fcntl`, `O_APPEND`, `mkdir`/`rmdir`, `chdir`/`getcwd`; credentials instead of protection by construction; `SIGPIPE`; TTY input; FIFOs. A process that blocks on its own pipe cannot be killed until there are signals.
- **M7:** a sleeping lock for the file position, per-CPU or atomic counters, and a pipe read that does not count on nothing running between `peek` and `consume`.

**Small issues the reviews found and we did not fix (minors):**
- Part 1:
  - Test gaps: `dup3(0, 64)`, an archive name whose own parent is missing (`etc/x/y` without `etc/x`), a 4094-byte archive name, a set-user-ID bit, and the errno values themselves.
  - A name over 255 bytes gives `-ENAMETOOLONG` before the walk starts. Linux finds a missing or wrong parent first (`-ENOENT`, `-ENOTDIR`).
- Part 2:
  - `fstest` never passes `O_CLOEXEC` to `dup3`.
  - `xtask/src/policy.rs` says only `Weak::upgrade` compares and exchanges a `usize`; `Arc::downgrade` does too. The entry is still safe.
  - `kernel/src/fs/read_write.rs` cites `ksys_read` at `:554-583`; it is at `:706`.
- Part 3:
  - No test in the tree reaches the system-wide limits (1,024 open files, 64 pipes). The reviewer ran both in a scratch copy, and they were right.
