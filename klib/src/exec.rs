// SPDX-License-Identifier: GPL-2.0-only
//! The initial user stack of a new program: the strings, the random
//! bytes, and `argc`, `argv`, `envp` and the auxiliary vector. Linux
//! counterpart: `fs/exec.c` (`copy_strings`, `:1936-1945`) and
//! `create_elf_tables` in `fs/binfmt_elf.c` (`:164-358`).

use crate::uapi::errno::E2BIG;
use alloc::vec;
use alloc::vec::Vec;

// Auxiliary vector types (`include/uapi/linux/auxvec.h`).
const AT_NULL: u64 = 0;
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_PAGESZ: u64 = 6;
const AT_ENTRY: u64 = 9;
const AT_RANDOM: u64 = 25;
const AT_EXECFN: u64 = 31;
const PAGE_SIZE: u64 = 4096;
/// `sizeof(struct elf64_phdr)`.
const PHENT: u64 = 56;

/// What the auxiliary vector says about the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuxInfo {
    pub phdr: u64,
    pub phnum: u64,
    pub entry: u64,
}

/// The stack of a new program: `bytes` is the image of `[sp, top)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitialStack {
    pub sp: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackError {
    /// The arguments do not fit in `limit` bytes.
    TooBig,
}

impl StackError {
    pub fn errno(self) -> i64 {
        match self {
            StackError::TooBig => -E2BIG,
        }
    }
}

/// Build the stack a new program starts on, below `top`, using at most
/// `limit` bytes. From `top` down:
/// 1. `filename` and a NUL (`AT_EXECFN` points here);
/// 2. the `envp` strings, then the `argv` strings, each with its NUL, so
///    that `argv[0]` is the lowest (`copy_strings`, `exec.c:1936-1945`);
/// 3. aligned down to 16 (`arch_align_stack`, without its random offset),
///    the 16 `random` bytes (`AT_RANDOM`, `binfmt_elf.c:226-227`);
/// 4. at `sp`, rounded down to 16 (`STACK_ROUND`): `argc`, the `argv`
///    pointers and a NULL, the `envp` pointers and a NULL, and the auxv
///    pairs, ending with `AT_NULL` (`create_elf_tables`).
pub fn build_initial_stack(
    top: u64,
    limit: u64,
    filename: &[u8],
    argv: &[&[u8]],
    envp: &[&[u8]],
    aux: &AuxInfo,
    random: &[u8; 16],
) -> Result<InitialStack, StackError> {
    // Work out the size first, so nothing is built that does not fit.
    let strings: u64 = [filename].iter().chain(envp).chain(argv).map(|s| s.len() as u64 + 1).sum();
    let p = top.checked_sub(strings).ok_or(StackError::TooBig)?;
    let rand_at = (p & !0xf).checked_sub(16).ok_or(StackError::TooBig)?;
    let auxv = 8;
    let items = 1 + (argv.len() as u64 + 1) + (envp.len() as u64 + 1) + 2 * auxv;
    let sp = rand_at.checked_sub(items * 8).ok_or(StackError::TooBig)? & !0xf;
    if top - sp > limit {
        return Err(StackError::TooBig);
    }

    let mut bytes = vec![0u8; (top - sp) as usize];
    let mut put = |addr: u64, v: &[u8]| {
        let i = (addr - sp) as usize;
        bytes[i..i + v.len()].copy_from_slice(v);
    };
    let mut p = top;
    let mut push_str = |s: &[u8], put: &mut dyn FnMut(u64, &[u8])| {
        p -= s.len() as u64 + 1;
        put(p, s);
        p
    };
    let execfn = push_str(filename, &mut put);
    let mut env_ptrs: Vec<u64> = envp.iter().rev().map(|s| push_str(s, &mut put)).collect();
    let mut arg_ptrs: Vec<u64> = argv.iter().rev().map(|s| push_str(s, &mut put)).collect();
    env_ptrs.reverse();
    arg_ptrs.reverse();
    put(rand_at, random);

    let aux_pairs = [
        (AT_PAGESZ, PAGE_SIZE),
        (AT_PHDR, aux.phdr),
        (AT_PHENT, PHENT),
        (AT_PHNUM, aux.phnum),
        (AT_ENTRY, aux.entry),
        (AT_RANDOM, rand_at),
        (AT_EXECFN, execfn),
        (AT_NULL, 0),
    ];
    let table = [argv.len() as u64]
        .into_iter()
        .chain(arg_ptrs)
        .chain([0])
        .chain(env_ptrs)
        .chain([0])
        .chain(aux_pairs.into_iter().flat_map(|(k, v)| [k, v]));
    for (i, word) in table.enumerate() {
        put(sp + 8 * i as u64, &word.to_le_bytes());
    }
    Ok(InitialStack { sp, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const TOP: u64 = 0x4000_0000;
    const LIMIT: u64 = 0x1_0000;
    const RANDOM: [u8; 16] = *b"0123456789abcdef";
    const AUX: AuxInfo = AuxInfo { phdr: 0x40_0040, phnum: 3, entry: 0x40_0078 };

    struct Img(InitialStack);

    impl Img {
        fn u64(&self, addr: u64) -> u64 {
            let i = (addr - self.0.sp) as usize;
            u64::from_le_bytes(self.0.bytes[i..i + 8].try_into().unwrap())
        }
        fn str(&self, addr: u64) -> &[u8] {
            let i = (addr - self.0.sp) as usize;
            let len = self.0.bytes[i..].iter().position(|&b| b == 0).unwrap();
            &self.0.bytes[i..i + len]
        }
    }

    fn build(argv: &[&[u8]], envp: &[&[u8]]) -> Img {
        let s = build_initial_stack(TOP, LIMIT, b"/hello", argv, envp, &AUX, &RANDOM).unwrap();
        assert_eq!(s.bytes.len() as u64, TOP - s.sp);
        Img(s)
    }

    /// The auxv pairs, read from just after `envp`'s NULL.
    fn auxv(img: &Img, mut at: u64) -> Vec<(u64, u64)> {
        let mut v = Vec::new();
        loop {
            let pair = (img.u64(at), img.u64(at + 8));
            v.push(pair);
            at += 16;
            if pair.0 == 0 {
                return v;
            }
        }
    }

    #[test]
    fn layout_points_at_the_strings() {
        let img = build(&[b"hello", b"-v"], &[b"HOME=/", b"TERM=linux"]);
        let sp = img.0.sp;
        assert_eq!(img.u64(sp), 2);
        assert_eq!(img.str(img.u64(sp + 8)), b"hello");
        assert_eq!(img.str(img.u64(sp + 16)), b"-v");
        assert_eq!(img.u64(sp + 24), 0);
        assert_eq!(img.str(img.u64(sp + 32)), b"HOME=/");
        assert_eq!(img.str(img.u64(sp + 40)), b"TERM=linux");
        assert_eq!(img.u64(sp + 48), 0);
        // argv[0] is the lowest string, and the file name is at the top.
        assert!(img.u64(sp + 8) < img.u64(sp + 16));
        assert!(img.u64(sp + 16) < img.u64(sp + 32));
        let aux = auxv(&img, sp + 56);
        let execfn = TOP - 7;
        assert_eq!(img.str(execfn), b"/hello");
        let random = aux[5].1;
        assert_eq!(
            aux,
            [(6, 4096), (3, 0x40_0040), (4, 56), (5, 3), (9, 0x40_0078), (25, random), (31, execfn), (0, 0)]
        );
    }

    #[test]
    fn sp_is_16_aligned() {
        let args: [&[u8]; 3] = [b"a", b"bb", b"ccc"];
        for n in 0..=3 {
            for envp in [&[][..], &[&b"X=1"[..]][..]] {
                let img = build(&args[..n], envp);
                assert_eq!(img.0.sp % 16, 0, "{n} args");
                assert_eq!(img.u64(img.0.sp), n as u64);
            }
        }
    }

    #[test]
    fn random_bytes_are_where_at_random_says() {
        let img = build(&[b"hello"], &[]);
        let aux = auxv(&img, img.0.sp + 32);
        let at = aux.iter().find(|p| p.0 == 25).unwrap().1;
        let i = (at - img.0.sp) as usize;
        assert_eq!(img.0.bytes[i..i + 16], RANDOM);
        // Below the strings: argv[0] starts above the random bytes.
        assert!(at + 16 <= img.u64(img.0.sp + 8));
    }

    #[test]
    fn too_big_is_refused() {
        let big = [b'a'; 0x8000];
        let argv: [&[u8]; 2] = [&big, &big];
        let r = build_initial_stack(TOP, LIMIT, b"/hello", &argv, &[], &AUX, &RANDOM);
        assert_eq!(r.unwrap_err(), StackError::TooBig);
        assert_eq!(StackError::TooBig.errno(), -7);
        // A small top cannot wrap either.
        let r = build_initial_stack(0x100, LIMIT, b"/hello", &argv, &[], &AUX, &RANDOM);
        assert_eq!(r.unwrap_err(), StackError::TooBig);
        // One just under the limit fits.
        let ok = [b'a'; 0x7000];
        let argv: [&[u8]; 2] = [&ok, &ok];
        assert!(build_initial_stack(TOP, LIMIT, b"/hello", &argv, &[], &AUX, &RANDOM).is_ok());
    }

    #[test]
    fn empty_envp() {
        let img = build(&[b"hello"], &[]);
        let sp = img.0.sp;
        assert_eq!(img.u64(sp), 1);
        assert_eq!(img.str(img.u64(sp + 8)), b"hello");
        assert_eq!(img.u64(sp + 16), 0);
        assert_eq!(img.u64(sp + 24), 0); // envp's NULL
        assert_eq!(auxv(&img, sp + 32)[0], (6, 4096));
    }
}
