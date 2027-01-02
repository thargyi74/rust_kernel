// SPDX-License-Identifier: GPL-2.0-only
//! Project rules that the compiler cannot check by itself.
//!
//! "No crates": every package in the workspace's `Cargo.lock` must be one of
//! our own path crates. Cargo writes a `source = ...` line only for packages
//! that come from a registry (crates.io) or git, so any such line breaks the
//! rule. This covers normal, build and dev dependencies of every crate,
//! including xtask, and cannot be fooled by a registry crate that happens to
//! share a name with one of ours.
//!
//! "`unsafe` in the user programs only in `user/src/sys.rs` and the file of each
//! architecture beside it": see [`unsafe_outside`].
//!
//! "MMU-off instructions": code that runs while the MMU is off (the boot
//! path, the console, the panic path) must not use atomic read-modify-write
//! or `dc zva`. On real hardware they are unreliable or fault on the Device
//! memory the CPU sees then; QEMU runs them fine, so no boot scenario can
//! catch them. [`functions_using`] finds them in the kernel's disassembly.
//!
//! "No FP in the kernel": the FP/SIMD registers hold a user program's values
//! while the kernel runs, and only a task switch saves them. So only
//! [`FP_FUNCTIONS`] may name them.

use std::collections::BTreeSet;

/// Names of the `[[package]]` entries in `cargo_lock` that have a `source`.
pub fn outside_packages(cargo_lock: &str) -> Vec<String> {
    let mut outside = Vec::new();
    let mut name: Option<&str> = None;
    for line in cargo_lock.lines().map(str::trim) {
        if line == "[[package]]" {
            name = None;
        } else if let Some(n) = line.strip_prefix("name = ") {
            name = Some(n.trim_matches('"'));
        } else if line.starts_with("source = ") {
            outside.push(name.unwrap_or("<unnamed package>").to_string());
        }
    }
    outside
}

/// The only functions that may hold atomic read-modify-write instructions,
/// besides those [`ALLOWED_RMW_PREFIXES`] covers. A new entry needs a
/// reason why nothing reaches it with the MMU off.
pub const ALLOWED_RMW: &[&str] = &[
    // `SpinLock::acquire`, the only caller: it takes a ticket, and asserts
    // that the MMU is on first.
    "<core::sync::atomic::Atomic<u32>>::fetch_add",
    // Four callers, and none gets here with the MMU off:
    // - `SpinLock`: `try_lock` asserts that the MMU is on, and `unlock` comes
    //   after a lock that did;
    // - `foundation::smp::claim_panic` (which CPU reports a fatal error) and
    //   `foundation::console` (whose turn it is to write) look first, and
    //   with the MMU off take another path, without this;
    // - `foundation::smp::try_set_online` and `cancel_start` (whether a CPU
    //   came in time): both CPUs have their MMU on by then.
    "core::sync::atomic::atomic_compare_exchange::<u32>",
    // `foundation::task::switch_to`, the only caller: it claims the next
    // thread (`on_cpu`). A thread exists only once the heap does, after the
    // MMU is on.
    "<core::sync::atomic::Atomic<bool>>::swap",
    // `Weak::upgrade`, the only code that compares and exchanges a `usize`:
    // a `Weak` that points at something exists only once the heap does,
    // after the MMU is on.
    "core::sync::atomic::atomic_compare_exchange_weak::<usize>",
];

/// Name prefixes of functions that may hold atomic read-modify-write
/// instructions: `Arc` and `Weak` (M4 plan, Decision 11). An `Arc` exists
/// only once the heap does, after the MMU is on; before `init_heap` every
/// allocation fails. Each new `Arc<T>` brings its own names, so a list
/// would grow with every type.
pub const ALLOWED_RMW_PREFIXES: &[&str] = &[
    // Up to rustc 1.100.
    "<alloc::sync::Arc<",
    "<alloc::sync::Weak<",
    "alloc::sync::Arc<",
    // The same two types in rustc 1.101, which keeps them in another module.
    "<alloc::rcs::arc::Arc<",
    "<alloc::rcs::arc::Weak<",
    "alloc::rcs::arc::Arc<",
];

/// Whether the function `name` (demangled) may hold atomic
/// read-modify-write instructions.
pub fn rmw_allowed(name: &str) -> bool {
    ALLOWED_RMW.contains(&name) || ALLOWED_RMW_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// The only functions of the kernel that name an FP/SIMD register
/// (`foundation/src/arch/aarch64/fpsimd.rs`), sorted.
pub const FP_FUNCTIONS: &[&str] = &["fpsimd_load_state", "fpsimd_save_state"];

/// Classes of instructions that only some functions may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forbidden {
    /// An atomic read-modify-write: the exclusives (`ldxr`/`stxr` and
    /// friends) or an LSE atomic (`cas`, `swp`, `ldadd`, ...).
    Rmw,
    /// `dc zva`, which faults on Device memory.
    DcZva,
    /// Any instruction with an FP/SIMD register as an operand.
    Fp,
}

/// Whether `operands` name an FP/SIMD register: `v0`-`v31` (also `v0.16b`),
/// the scalar views `q`, `d`, `s`, `h` and `b`, `FPCR` or `FPSR`. The
/// symbol that objdump prints in `<...>` and a `//` comment do not count.
fn names_fp_register(operands: &str) -> bool {
    let code = operands.split_once('<').map_or(operands, |(code, _)| code);
    let code = code.split_once("//").map_or(code, |(code, _)| code);
    code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|word| {
        let word = word.to_ascii_lowercase();
        let number = word.strip_prefix(['v', 'q', 'd', 's', 'h', 'b']);
        matches!(word.as_str(), "fpcr" | "fpsr")
            || number.is_some_and(|n| n.len() <= 2 && n.parse::<u8>().is_ok_and(|n| n < 32))
    })
}

/// Which forbidden class, if any, an AArch64 instruction belongs to.
pub fn classify(mnemonic: &str, operands: &str) -> Option<Forbidden> {
    let size = |s: &str| matches!(s, "" | "b" | "h");
    let order_size = |s: &str| {
        let s = s.strip_prefix('a').unwrap_or(s);
        size(s.strip_prefix('l').unwrap_or(s))
    };
    let release_size = |s: &str| size(s.strip_prefix('l').unwrap_or(s));
    let any = |bases: &[&str], suffix_ok: &dyn Fn(&str) -> bool| {
        bases.iter().any(|b| mnemonic.strip_prefix(b).is_some_and(suffix_ok))
    };
    let exclusive = any(&["ldxr", "ldaxr", "stxr", "stlxr", "ldxp", "ldaxp", "stxp", "stlxp"], &size);
    let lse = any(
        &["cas", "casp", "swp", "ldadd", "ldclr", "ldeor", "ldset", "ldsmax", "ldsmin", "ldumax", "ldumin"],
        &order_size,
    );
    let lse_store = any(&["stadd", "stclr", "steor", "stset", "stsmax", "stsmin", "stumax", "stumin"], &release_size);
    if exclusive || lse || lse_store {
        Some(Forbidden::Rmw)
    } else if mnemonic == "dc" && operands.trim_start().starts_with("zva") {
        Some(Forbidden::DcZva)
    } else if names_fp_register(operands) {
        Some(Forbidden::Fp)
    } else {
        None
    }
}

/// The functions in `disasm` that hold an instruction of `class`. `disasm`
/// is the output of `llvm-objdump -d --no-show-raw-insn -C`: a line
/// `<hex> <name>:` starts a function, and `<hex>:\t<mnemonic>\t<operands>`
/// is an instruction.
pub fn functions_using(disasm: &str, class: Forbidden) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut function: Option<&str> = None;
    for line in disasm.lines() {
        let Some((addr, rest)) = line.split_once(|c: char| c == ' ' || c == ':') else { continue };
        if addr.is_empty() || !addr.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        if let Some(name) = rest.strip_prefix('<').and_then(|r| r.strip_suffix(">:")) {
            function = Some(name);
            continue;
        }
        let mut fields = line.split('\t').skip(1);
        let mnemonic = fields.next().unwrap_or("").trim();
        let operands = fields.next().unwrap_or("");
        if classify(mnemonic, operands) == Some(class) {
            found.insert(function.unwrap_or("<no function>").to_string());
        }
    }
    found
}

/// The exception-return paths, which must mask all of DAIF before they
/// load ELR and SPSR: an interrupt taken after that would overwrite them
/// (Linux's `local_daif_mask` before returning, `entry-common.c:58`,
/// `:124`). A handler in safe code may have unmasked.
pub const EXCEPTION_RETURNS: &[&str] = &["ret_to_kernel", "ret_to_user"];

/// The first instruction after the label `<symbol>:` in `disasm` (the same
/// format as [`functions_using`]), as `(mnemonic, operands)`.
pub fn first_instruction<'a>(disasm: &'a str, symbol: &str) -> Option<(&'a str, &'a str)> {
    let label = format!("<{symbol}>:");
    let mut lines = disasm.lines().skip_while(|l| !l.trim_end().ends_with(&label)).skip(1);
    let line = lines.find(|l| l.contains('\t'))?;
    let mut fields = line.split('\t').skip(1);
    Some((fields.next()?.trim(), fields.next().unwrap_or("").trim()))
}

/// Whether an instruction masks all four DAIF bits (`msr daifset, #0xf`).
pub fn masks_daif(mnemonic: &str, operands: &str) -> bool {
    mnemonic == "msr" && operands.replace(' ', "").eq_ignore_ascii_case("daifset,#0xf")
}

/// The paths in `files` (`(path, text)` pairs), other than those `allowed`, whose
/// text holds the identifier `unsafe` outside `//` comments (doc comments
/// included). An identifier is a maximal run of `[A-Za-z0-9_]`, so the lint
/// name `unsafe_code` does not count. This keeps the user crate's `unsafe`
/// in its system-call files, as nolibc keeps its `asm` in `arch-<arch>.h` (M3
/// plan, Decision 4; M8 plan, Decision 3).
pub fn unsafe_outside(files: &[(String, String)], allowed: &[&str]) -> Vec<String> {
    let uses_unsafe = |text: &str| {
        text.lines().any(|line| {
            let code = line.split_once("//").map_or(line, |(code, _)| code);
            code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|word| word == "unsafe")
        })
    };
    files
        .iter()
        .filter(|(path, text)| !allowed.contains(&path.as_str()) && uses_unsafe(text))
        .map(|(path, _)| path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISASM: &str = "\
vmlinux:\tfile format elf64-littleaarch64

Disassembly of section .text:

0000000040081738 <<core::sync::atomic::Atomic<u32>>::fetch_add>:
40081738:      \tldxr\tw8, [x0]
4008173c:      \tadd\tw9, w8, w1
40081740:      \tstxr\tw10, w9, [x0]

0000000040081800 <kernel::kernel::panic::panic>:
40081800:      \tldarb\tw8, [x0]
40081804:      \tstlrb\tw9, [x0]
40081808:      \tldr\tx0, [x1]

0000000040081900 <lse::user>:
40081900:      \tcasal\tw0, w1, [x2]
40081904:      \tswpal\tw0, w1, [x2]

0000000040081a00 <memset>:
40081a00:      \tdc\tzva, x0
40081a04:      \tdc\tcivac, x0
";

    #[test]
    fn finds_exclusives_and_lse_atomics_by_function() {
        let found = functions_using(DISASM, Forbidden::Rmw);
        let want: Vec<&str> = vec!["<core::sync::atomic::Atomic<u32>>::fetch_add", "lse::user"];
        assert_eq!(found.iter().map(String::as_str).collect::<Vec<_>>(), want);
    }

    #[test]
    fn arc_functions_are_allowed_by_prefix() {
        for name in [
            "<alloc::sync::Arc<foundation::task::Thread> as core::clone::Clone>::clone",
            "<alloc::sync::Arc<foundation::task::Thread> as core::ops::drop::Drop>::drop",
            "<alloc::sync::Weak<foundation::task::Thread, &alloc::alloc::Global> as core::ops::drop::Drop>::drop",
            "alloc::sync::Arc<foundation::task::Thread>::drop_slow",
            "alloc::sync::Arc<foundation::task::Thread>::increment_strong_count",
            // As rustc 1.101 names them.
            "<alloc::rcs::arc::Arc<foundation::task::Thread> as core::clone::Clone>::clone",
            "<alloc::rcs::arc::Arc<foundation::task::Thread>>::increment_strong_count_in",
            "<alloc::rcs::arc::Weak<foundation::task::Thread, &alloc::alloc::Global> as core::ops::drop::Drop>::drop",
        ] {
            assert!(rmw_allowed(name), "{name}");
        }
    }

    #[test]
    fn the_words_of_the_locks_are_allowed_by_name() {
        assert!(rmw_allowed("<core::sync::atomic::Atomic<u32>>::fetch_add"));
        assert!(rmw_allowed("core::sync::atomic::atomic_compare_exchange::<u32>"));
        // The ticket lock had two 16-bit halves of its own until M7.
        assert!(!rmw_allowed("<core::sync::atomic::Atomic<u16>>::fetch_add"));
        assert!(!rmw_allowed("core::sync::atomic::atomic_compare_exchange::<u16>"));
        assert!(!rmw_allowed("<core::sync::atomic::Atomic<u32>>::fetch_sub"));
    }

    #[test]
    fn the_claim_of_a_thread_is_allowed_by_name() {
        assert!(rmw_allowed("<core::sync::atomic::Atomic<bool>>::swap"));
        // The flag of another type, and other changes of a `bool`, are not.
        assert!(!rmw_allowed("<core::sync::atomic::Atomic<u32>>::swap"));
        assert!(!rmw_allowed("<core::sync::atomic::Atomic<bool>>::fetch_or"));
        assert!(!rmw_allowed("<core::sync::atomic::Atomic<bool>>::compare_exchange"));
    }

    #[test]
    fn other_rmw_is_still_reported() {
        assert!(!rmw_allowed("kernel::kernel::sched::core::schedule"));
        // A prefix must start the name, not appear inside it.
        assert!(!rmw_allowed("kernel::f::<alloc::sync::Arc<u8>>"));
        assert!(!rmw_allowed("kernel::f::<alloc::rcs::arc::Arc<u8>>"));
        // Only the two types, not everything in their module.
        assert!(!rmw_allowed("<alloc::rcs::arc::Other<u8>>::f"));
    }

    #[test]
    fn acquire_loads_and_release_stores_are_not_read_modify_write() {
        assert!(!functions_using(DISASM, Forbidden::Rmw).contains("kernel::kernel::panic::panic"));
    }

    #[test]
    fn finds_dc_zva_but_not_other_cache_maintenance() {
        let found = functions_using(DISASM, Forbidden::DcZva);
        assert_eq!(found.into_iter().collect::<Vec<_>>(), vec!["memset".to_string()]);
    }

    #[test]
    fn every_read_modify_write_mnemonic_is_caught() {
        for m in ["ldxr", "ldaxrb", "stxrh", "stlxr", "ldaxp", "stlxp", "cash", "casp", "swpb", "ldaddal", "ldclrl",
            "ldeora", "ldset", "ldsmaxh", "lduminb", "stadd", "stclrl", "steor", "stset", "stumax"]
        {
            assert_eq!(classify(m, "w0, w1, [x2]"), Some(Forbidden::Rmw), "{m}");
        }
        for m in ["ldar", "stlr", "ldr", "str", "ldapr", "stp", "ldp", "casx"] {
            assert_eq!(classify(m, "w0, [x2]"), None, "{m}");
        }
    }

    const FP_DISASM: &str = "\
0000000040083000 <fpsimd_save_state>:
40083000:      \tstp\tq0, q1, [x0]
40083004:      \tmrs\tx8, FPSR

0000000040083100 <fpsimd_load_state>:
40083100:      \tldp\tq0, q1, [x0]

0000000040083200 <kernel::bad>:
40083200:      \tmovi\tv0.2d, #0000000000000000

0000000040083300 <kernel::good>:
40083300:      \tstp\tx29, x30, [sp, #-0x10]!
40083304:      \tbl\t0x40083200 <kernel::d1>
40083308:      \tadd\tx0, x0, #0xd0             // =s1
4008330c:      \tmsr\tCPACR_EL1, x0
40083310:      \tmrs\tx1, S3_0_C4_C0_0
";

    #[test]
    fn fp_registers_are_found_by_function() {
        let found = functions_using(FP_DISASM, Forbidden::Fp);
        let bad: Vec<&str> = found.iter().map(String::as_str).filter(|f| !FP_FUNCTIONS.contains(f)).collect();
        assert_eq!(bad, vec!["kernel::bad"]);
        assert_eq!(found.len(), 3, "{found:?}");
    }

    #[test]
    fn every_fp_register_name_is_caught() {
        for o in ["q31, [x0]", "x0, d8", "s0, s1", "v7.16b, v8.16b", "{ v0.4s }, [x1]", "FPCR, x0", "x0, fpsr", "h3", "b9"] {
            assert_eq!(classify("op", o), Some(Forbidden::Fp), "{o}");
        }
        for o in ["x0, x1", "w8, [sp, #0x20]", "sp, sp, #0xd1", "0x400810b0 <s1>", "x32", "v32", "SPSel, #0x1", "ish", ""] {
            assert_eq!(classify("op", o), None, "{o}");
        }
    }

    const RETURNS: &str = "\
0000000040082000 <ret_to_kernel>:
40082000:      \tmsr\tDAIFSet, #0xf
40082004:      \tldp\tx21, x22, [sp, #0x100]

0000000040082100 <ret_to_user>:
40082100:      \tldp\tx21, x22, [sp, #0x100]
";

    #[test]
    fn first_instruction_of_a_symbol() {
        assert_eq!(first_instruction(RETURNS, "ret_to_kernel"), Some(("msr", "DAIFSet, #0xf")));
        assert_eq!(first_instruction(RETURNS, "ret_to_user"), Some(("ldp", "x21, x22, [sp, #0x100]")));
        assert_eq!(first_instruction(RETURNS, "ret_to"), None);
    }

    #[test]
    fn only_msr_daifset_0xf_masks_all_of_daif() {
        assert!(masks_daif("msr", "DAIFSet, #0xf"));
        assert!(masks_daif("msr", "daifset, #0xf"));
        assert!(!masks_daif("msr", "DAIFSet, #0x3"));
        assert!(!masks_daif("msr", "DAIFClr, #0xf"));
        assert!(!masks_daif("ldp", "x21, x22, [sp, #0x100]"));
    }

    #[test]
    fn workspace_only_lock_is_clean() {
        let lock = "version = 4\n\n[[package]]\nname = \"foundation\"\nversion = \"0.1.0\"\ndependencies = [\n \"klib\",\n]\n\n[[package]]\nname = \"klib\"\nversion = \"0.1.0\"\n";
        assert!(outside_packages(lock).is_empty());
    }

    #[test]
    fn flags_registry_package() {
        let lock = "[[package]]\nname = \"kernel\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"spin\"\nversion = \"0.9.8\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"6980e8d7511241f8acf4aebddbb1ff938df5eebe98691418c4468d0b72a96a67\"\n";
        assert_eq!(outside_packages(lock), vec!["spin".to_string()]);
    }

    #[test]
    fn flags_git_package_even_if_named_like_ours() {
        let lock = "[[package]]\nname = \"klib\"\nversion = \"0.1.0\"\nsource = \"git+https://example.com/klib#abc\"\n";
        assert_eq!(outside_packages(lock), vec!["klib".to_string()]);
    }

    const SYS: &[&str] = &["user/src/sys.rs", "user/src/sys/aarch64.rs"];

    fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect()
    }

    #[test]
    fn unsafe_word_outside_the_allowed_file_is_found() {
        let f = files(&[
            ("user/src/bin/hello.rs", "fn main() -> i32 {\n    unsafe { go() }\n}\n"),
            ("user/src/bin/fault.rs", "fn main() -> i32 { 3 }\n"),
            ("user/src/bin/undef.rs", "#[unsafe(no_mangle)]\nfn f() {}\n"),
            ("user/src/sys.rs", "unsafe { asm!(\"svc #0\") }\n"),
            ("user/src/sys/aarch64.rs", "unsafe { asm!(\"svc #0\") }\n"),
            ("user/src/sys/other.rs", "unsafe { asm!(\"svc #0\") }\n"),
        ]);
        let want = vec!["user/src/bin/hello.rs", "user/src/bin/undef.rs", "user/src/sys/other.rs"];
        assert_eq!(unsafe_outside(&f, SYS), want);
    }

    #[test]
    fn unsafe_code_lint_name_is_not_the_word_unsafe() {
        let f = files(&[(
            "user/src/bin/hello.rs",
            "#![deny(unsafe_code)]\n#[allow(unsafe_code, dead_code)]\nfn not_unsafe_at_all() {}\n",
        )]);
        assert!(unsafe_outside(&f, SYS).is_empty());
    }

    #[test]
    fn unsafe_in_a_line_comment_is_ignored() {
        let f = files(&[(
            "user/src/bin/hello.rs",
            "//! No unsafe here.\n/// unsafe in a doc comment\nlet x = 1; // unsafe after code\n",
        )]);
        assert!(unsafe_outside(&f, SYS).is_empty());
    }

    #[test]
    fn the_allowed_file_may_use_unsafe() {
        let f = files(&[("user/src/sys.rs", "// SAFETY: fine\nunsafe { asm!(\"udf #0\") }\n")]);
        assert!(unsafe_outside(&f, SYS).is_empty());
    }
}
