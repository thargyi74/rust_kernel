// SPDX-License-Identifier: GPL-2.0-only
//! The boot command line: which program is `init`, and its arguments.
//! Linux counterparts: `next_arg` (`lib/cmdline.c:237-284`), `parse_args`
//! (`kernel/params.c`), and `rdinit=` and the words after `--` in
//! `init/main.c:590-601`, `:1026-1033`. `user_reserve_pages=` is our own.

use alloc::vec::Vec;

/// The longest command line (`arch/arm64/include/uapi/asm/setup.h:25`).
pub const COMMAND_LINE_SIZE: usize = 2048;
/// The most arguments for init (`init/main.c:140`).
pub const MAX_INIT_ARGS: usize = 32;

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BootParams {
    /// The program to run in place of `/init`.
    pub rdinit: Option<Vec<u8>>,
    /// Its arguments, without `argv[0]`.
    pub init_args: Vec<Vec<u8>>,
    /// How many pages programs must leave free for the kernel (M6 plan,
    /// Decision 4).
    pub user_reserve_pages: Option<usize>,
    /// The options that we do not know.
    pub ignored: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamError {
    /// More than `COMMAND_LINE_SIZE` bytes.
    TooLong,
    /// More than `MAX_INIT_ARGS`.
    TooManyArgs,
    /// `rdinit=` names no program.
    EmptyRdinit,
    /// `user_reserve_pages=` is not a decimal number, or a too large one.
    BadReserve,
}

/// A decimal number: digits only, so no sign either.
fn decimal(digits: &[u8]) -> Option<usize> {
    let digits = core::str::from_utf8(digits).ok()?;
    digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().ok())?
}

/// Take the first word off `rest`. Double quotes keep white space inside a
/// word, and are not part of it. A missing end quote is at the end.
fn next_word(rest: &mut &[u8]) -> Option<Vec<u8>> {
    let line = rest.trim_ascii_start();
    if line.is_empty() {
        return None;
    }
    let mut word = Vec::new();
    let mut in_quote = false;
    let mut end = line.len();
    for (i, &b) in line.iter().enumerate() {
        match b {
            b'"' => in_quote = !in_quote,
            _ if b.is_ascii_whitespace() && !in_quote => {
                end = i;
                break;
            }
            _ => word.push(b),
        }
    }
    *rest = &line[end..];
    Some(word)
}

/// Read the command line. In front of a word `--` are the kernel's options:
/// the last `rdinit=` and the last `user_reserve_pages=` count, and the
/// unknown ones go to `ignored`. Everything after it goes to init.
pub fn parse(cmdline: &[u8]) -> Result<BootParams, ParamError> {
    if cmdline.len() > COMMAND_LINE_SIZE {
        return Err(ParamError::TooLong);
    }
    let mut params = BootParams::default();
    let mut rest = cmdline;
    let mut after_dashes = false;
    while let Some(word) = next_word(&mut rest) {
        if after_dashes {
            if params.init_args.len() == MAX_INIT_ARGS {
                return Err(ParamError::TooManyArgs);
            }
            params.init_args.push(word);
        } else if word == b"--" {
            after_dashes = true;
        } else if let Some(path) = word.strip_prefix(b"rdinit=") {
            params.rdinit = Some(path.to_vec());
        } else if let Some(pages) = word.strip_prefix(b"user_reserve_pages=") {
            params.user_reserve_pages = Some(decimal(pages).ok_or(ParamError::BadReserve)?);
        } else {
            params.ignored.push(word);
        }
    }
    if params.rdinit.as_ref().is_some_and(Vec::is_empty) {
        return Err(ParamError::EmptyRdinit);
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<Vec<u8>> {
        list.iter().map(|w| w.as_bytes().to_vec()).collect()
    }

    fn args(cmdline: &[u8]) -> Vec<Vec<u8>> {
        parse(cmdline).unwrap().init_args
    }

    fn rdinit(cmdline: &[u8]) -> Option<Vec<u8>> {
        parse(cmdline).unwrap().rdinit
    }

    #[test]
    fn rdinit_and_args() {
        let p = parse(b"rdinit=/bin/setsid quiet -- -c /bin/sh").unwrap();
        assert_eq!(p.rdinit.as_deref(), Some(&b"/bin/setsid"[..]));
        assert_eq!(p.init_args, words(&["-c", "/bin/sh"]));
        assert_eq!(p.ignored, words(&["quiet"]));
        // The last one wins, and only the whole word counts.
        assert_eq!(rdinit(b"rdinit=/a rdinit=/b"), Some(b"/b".to_vec()));
        let p = parse(b"xrdinit=/a rdinit console=ttyAMA0,115200").unwrap();
        assert_eq!(p.rdinit, None);
        assert_eq!(p.ignored, words(&["xrdinit=/a", "rdinit", "console=ttyAMA0,115200"]));
        // Everything after the first `--` belongs to init.
        let p = parse(b"-- rdinit=/a -- quiet").unwrap();
        assert_eq!((p.rdinit, p.ignored), (None, words(&[])));
        assert_eq!(p.init_args, words(&["rdinit=/a", "--", "quiet"]));
        assert_eq!(args(b"-c --x"), words(&[]), "`--x` is not `--`");
        // Any white space separates, also at both ends.
        assert_eq!(args(b"\t --  a\t\tb\n"), words(&["a", "b"]));
    }

    #[test]
    fn quotes() {
        assert_eq!(args(b"-- -c \"echo a b\""), words(&["-c", "echo a b"]));
        assert_eq!(args(b"-- a\" b\"c \"\" d"), words(&["a bc", "", "d"]));
        assert_eq!(args(b"-- \"open to the end "), words(&["open to the end "]));
        assert_eq!(rdinit(b"rdinit=\"/a b\""), Some(b"/a b".to_vec()));
        assert_eq!(rdinit(b"\"rdinit=/a b\""), Some(b"/a b".to_vec()));
    }

    #[test]
    fn limits() {
        assert!(parse(&[b'x'; 2048]).is_ok());
        assert_eq!(parse(&[b'x'; 2049]), Err(ParamError::TooLong));
        let with = |n: usize| ["--"].into_iter().chain(core::iter::repeat_n("a", n)).collect::<Vec<_>>().join(" ");
        assert_eq!(args(with(32).as_bytes()).len(), 32);
        assert_eq!(parse(with(33).as_bytes()), Err(ParamError::TooManyArgs));
        assert_eq!(parse(b"rdinit="), Err(ParamError::EmptyRdinit));
        assert_eq!(parse(b"rdinit=/a rdinit=\"\""), Err(ParamError::EmptyRdinit));
    }

    #[test]
    fn user_reserve() {
        let pages = |cmdline: &[u8]| parse(cmdline).map(|p| p.user_reserve_pages);
        assert_eq!(pages(b"user_reserve_pages=512"), Ok(Some(512)));
        assert_eq!(pages(b"user_reserve_pages=512 quiet user_reserve_pages=1024"), Ok(Some(1024)));
        assert_eq!(pages(b"user_reserve_page=1 -- user_reserve_pages=x"), Ok(None));
        for bad in ["", "-1", "+1", "12x", "0x10", " 1", "123456789012345678901234567890"] {
            let cmdline = ["user_reserve_pages=", bad].concat();
            assert_eq!(pages(cmdline.as_bytes()), Err(ParamError::BadReserve), "{bad:?}");
        }
    }

    #[test]
    fn empty_is_default() {
        for cmdline in [&b""[..], b"  ", b"--", b" -- "] {
            assert_eq!(parse(cmdline), Ok(BootParams::default()));
        }
    }
}
