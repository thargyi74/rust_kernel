// SPDX-License-Identifier: GPL-2.0-only
//! The line discipline: what happens between a key and `read`. In line
//! mode it collects a line, echoes it and lets the user correct it. In raw
//! mode every byte goes straight to the reader. Ctrl-C and its relatives
//! become signals. A pure state machine: the caller writes the echo to the
//! device, sends the signals and wakes the readers. Linux counterpart:
//! `drivers/tty/n_tty.c`.
//!
//! Not here: flow control (Ctrl-S, Ctrl-Q), the "next byte is a letter" and
//! "show the line again" keys, and UTF-8. Their flags are stored and do
//! nothing.

use crate::uapi::errno::ENOMEM;
use crate::uapi::signal::{SIGINT, SIGQUIT, SIGTSTP};
use crate::uapi::termbits::{
    ECHO, ECHOCTL, ECHOE, ECHOK, ECHOKE, ECHONL, ICANON, ICRNL, IEXTEN, ISIG, NOFLSH, VEOF, VEOL, VEOL2, VERASE, VINTR,
    VKILL, VQUIT, VSUSP, VWERASE,
};
use alloc::vec::Vec;

/// The input buffer (Linux has the same name and size).
pub const N_TTY_BUF_SIZE: usize = 4096;

/// The terminal's settings (Linux `struct termios`, `termbits.h:10-17`, 36
/// bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Termios {
    pub iflag: u32,
    pub oflag: u32,
    pub cflag: u32,
    pub lflag: u32,
    pub line: u8,
    pub cc: [u8; 19],
}

impl Termios {
    /// What a terminal starts with (`tty_std_termios`,
    /// `drivers/tty/tty_io.c:124-134`): line mode, with echo and signals.
    /// `c_cflag` is `B38400 | CS8 | CREAD | HUPCL`.
    pub const STD: Termios = Termios {
        iflag: 0x500,
        oflag: 5,
        cflag: 0x4bf,
        lflag: 0x8a3b,
        line: 0,
        cc: [3, 0x1c, 0x7f, 0x15, 4, 0, 1, 0, 0x11, 0x13, 0x1a, 0, 0x12, 0x0f, 0x17, 0x16, 0, 0, 0],
    };

    pub fn from_bytes(b: &[u8; 36]) -> Termios {
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        Termios {
            iflag: word(0),
            oflag: word(4),
            cflag: word(8),
            lflag: word(12),
            line: b[16],
            cc: core::array::from_fn(|i| b[17 + i]),
        }
    }

    pub fn to_bytes(&self) -> [u8; 36] {
        let mut b = [0; 36];
        for (i, word) in [self.iflag, self.oflag, self.cflag, self.lflag].iter().enumerate() {
            b[4 * i..4 * i + 4].copy_from_slice(&word.to_le_bytes());
        }
        b[16] = self.line;
        b[17..].copy_from_slice(&self.cc);
        b
    }

    /// Whether any of the `lflag` bits in `flags` is set.
    fn l(&self, flags: u32) -> bool {
        self.lflag & flags != 0
    }

    /// Whether `c` is the control character `cc[index]`. The value 0
    /// switches one off (`__DISABLED_CHAR`).
    fn is(&self, c: u8, index: usize) -> bool {
        c != 0 && c == self.cc[index]
    }
}

/// Where echoed bytes go.
type Echo<'a> = &'a mut dyn FnMut(&[u8]);

/// One terminal's input.
///
/// The buffer is a ring with three counters, `read_tail <= canon_head <=
/// read_head` in line mode: the finished lines lie in front of
/// `canon_head`, the line being typed behind it. Raw mode does not use
/// `canon_head`. The counters are never cut to the ring's size; only the
/// index is.
#[derive(Debug)]
pub struct NTty {
    termios: Termios,
    buf: Vec<u8>,
    /// Line mode: one bit for each byte that ends a line. A Ctrl-D is a 0
    /// byte with its bit set; the reader never gets it.
    ends: [u64; N_TTY_BUF_SIZE / 64],
    read_head: u64,
    canon_head: u64,
    read_tail: u64,
    /// The cursor's column, and the one where the line being typed starts.
    /// Erasing a tab needs them.
    column: u32,
    canon_column: u32,
}

fn index(at: u64) -> usize {
    at as usize & (N_TTY_BUF_SIZE - 1)
}

/// How far the cursor moves from `column` when `c` is echoed.
fn width(c: u8, column: u32, echoctl: bool) -> u32 {
    match c {
        b'\t' => 8 - column % 8,
        _ if c.is_ascii_control() => 2 * u32::from(echoctl),
        _ => 1,
    }
}

impl NTty {
    /// An empty terminal in line mode, or `-ENOMEM`.
    pub fn new() -> Result<NTty, i64> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(N_TTY_BUF_SIZE).map_err(|_| -ENOMEM)?;
        buf.resize(N_TTY_BUF_SIZE, 0);
        Ok(NTty {
            termios: Termios::STD,
            buf,
            ends: [0; N_TTY_BUF_SIZE / 64],
            read_head: 0,
            canon_head: 0,
            read_tail: 0,
            column: 0,
            canon_column: 0,
        })
    }

    /// Take one key (`n_tty_receive_char_special`, `:1330-1385`). The bytes
    /// to show go to `echo`, with a plain `\n` for a new line. Returns the
    /// signal to send to the foreground group, if the key is one of those.
    pub fn receive(&mut self, byte: u8, echo: Echo) -> Option<u8> {
        let t = self.termios;
        if t.l(ISIG) {
            let signal = [(VINTR, SIGINT), (VQUIT, SIGQUIT), (VSUSP, SIGTSTP)].into_iter().find(|s| t.is(byte, s.0));
            if let Some((_, signal)) = signal {
                // `n_tty_receive_signal_char`, `:1182-1192`, and `isig`, `:1067-1099`.
                if !t.l(NOFLSH) {
                    self.flush_input();
                }
                if t.l(ECHO) {
                    self.echo_char(byte, echo);
                }
                return Some(signal);
            }
        }
        let c = if byte == b'\r' && t.iflag & ICRNL != 0 { b'\n' } else { byte };
        if t.l(ICANON) {
            self.receive_canon(c, echo);
        } else if self.make_room() {
            if t.l(ECHO) {
                self.echo_char(c, echo);
            }
            self.put(c);
        }
        None
    }

    /// A key in line mode (`n_tty_receive_char_canon`, `:1245-1328`).
    fn receive_canon(&mut self, c: u8, echo: Echo) {
        let t = self.termios;
        let extended = t.l(IEXTEN);
        if t.is(c, VERASE) {
            return self.erase(echo);
        }
        if t.is(c, VKILL) {
            return self.kill_line(echo);
        }
        if t.is(c, VWERASE) && extended {
            return self.erase_word(echo);
        }
        if !self.make_room() {
            return;
        }
        let eof = c != b'\n' && t.is(c, VEOF);
        let end = c == b'\n' || eof || t.is(c, VEOL) || (t.is(c, VEOL2) && extended);
        if !eof && (t.l(ECHO) || (c == b'\n' && t.l(ECHONL))) {
            self.echo_char(c, echo);
        }
        if end {
            // `n_tty_receive_handle_newline`, `:1234-1243`.
            let at = index(self.read_head);
            self.ends[at / 64] |= 1 << (at % 64);
            self.put(if eof { 0 } else { c });
            self.canon_head = self.read_head;
        } else {
            self.put(c);
        }
    }

    /// Whether one more byte can be stored (`:1700-1710`). One place stays
    /// free for the end of a line. A line that fills the whole buffer alone
    /// may use that place and then loses its last byte for each new one, so
    /// it can always be finished. If a finished line waits, a reader will
    /// make room, and the new byte is dropped (M6 plan, Decision 14).
    fn make_room(&mut self) -> bool {
        let used = (self.read_head - self.read_tail) as usize;
        if used < N_TTY_BUF_SIZE - 1 {
            return true;
        }
        if !self.termios.l(ICANON) || self.canon_head != self.read_tail {
            return false;
        }
        if used == N_TTY_BUF_SIZE {
            self.read_head -= 1;
        }
        true
    }

    fn put(&mut self, c: u8) {
        self.buf[index(self.read_head)] = c;
        self.read_head += 1;
    }

    /// The last byte of the line being typed. A finished line cannot be
    /// changed any more.
    fn last(&self) -> Option<u8> {
        (self.read_head != self.canon_head).then(|| self.buf[index(self.read_head - 1)])
    }

    /// Take the last byte `c` out of the line and off the screen
    /// (`eraser`, `:925-1041`).
    fn rub_out(&mut self, c: u8, echo: Echo) {
        self.read_head -= 1;
        if !self.termios.l(ECHO) {
            return;
        }
        // The width of a tab depends on what is in front of it, back to the
        // tab before: that one ended at a multiple of 8. Looking no further
        // keeps the erasing of a line full of tabs short.
        let echoctl = self.termios.l(ECHOCTL);
        let column = if c == b'\t' {
            let mut line = self.canon_head..self.read_head;
            let mut column = self.canon_column % 8;
            if let Some(tab) = line.clone().rev().find(|&at| self.buf[index(at)] == b'\t') {
                (line.start, column) = (tab + 1, 0);
            }
            line.fold(column, |column, at| column + width(self.buf[index(at)], column, echoctl))
        } else {
            0
        };
        for _ in 0..width(c, column, echoctl) {
            self.echo_raw(b"\x08 \x08", echo);
        }
    }

    /// `VERASE`: one byte.
    fn erase(&mut self, echo: Echo) {
        let Some(c) = self.last() else { return };
        if self.termios.l(ECHO) && !self.termios.l(ECHOE) {
            self.read_head -= 1;
            self.echo_char(self.termios.cc[VERASE], echo);
        } else {
            self.rub_out(c, echo);
        }
    }

    /// `VWERASE`: a word, and what lies between it and the cursor.
    fn erase_word(&mut self, echo: Echo) {
        let mut in_word = false;
        while let Some(c) = self.last() {
            // Every byte of a letter outside ASCII counts as a letter.
            if c.is_ascii_alphanumeric() || c == b'_' || !c.is_ascii() {
                in_word = true;
            } else if in_word {
                break;
            }
            self.rub_out(c, echo);
        }
    }

    /// `VKILL`: the whole line.
    fn kill_line(&mut self, echo: Echo) {
        let t = self.termios;
        if self.last().is_none() {
            return;
        }
        if t.l(ECHO) && !(t.l(ECHOE) && t.l(ECHOK) && t.l(ECHOKE)) {
            self.read_head = self.canon_head;
            self.echo_char(t.cc[VKILL], echo);
            if t.l(ECHOK) {
                self.echo_raw(b"\n", echo);
            }
            return;
        }
        while let Some(c) = self.last() {
            self.rub_out(c, echo);
        }
    }

    /// Echo a key, a control character as `^X` (`echo_char`, `:887-899`).
    fn echo_char(&mut self, c: u8, echo: Echo) {
        if self.read_head == self.canon_head {
            self.canon_column = self.column;
        }
        if self.termios.l(ECHOCTL) && c.is_ascii_control() && c != b'\t' && c != b'\n' {
            self.echo_raw(&[b'^', c ^ 0x40], echo);
        } else {
            self.echo_raw(&[c], echo);
        }
    }

    fn echo_raw(&mut self, bytes: &[u8], echo: Echo) {
        self.note_output(bytes);
        echo(bytes);
    }

    /// A program wrote `bytes`: follow the cursor (`do_output_char`,
    /// `:402-461`). The echo is counted already. A `\n` goes to column 0,
    /// because the console always writes `\r\n`.
    pub fn note_output(&mut self, bytes: &[u8]) {
        for &c in bytes {
            match c {
                b'\n' | b'\r' => (self.column, self.canon_column) = (0, 0),
                0x08 => self.column = self.column.saturating_sub(1),
                // Only the rest of a division by 8 matters.
                _ => self.column = self.column.wrapping_add(width(c, self.column, false)),
            }
        }
    }

    /// Whether `read` has something to return.
    pub fn readable(&self) -> bool {
        let end = if self.termios.l(ICANON) { self.canon_head } else { self.read_head };
        self.read_tail != end
    }

    /// Whether the byte at `at` ends a line, and whether it is a Ctrl-D.
    fn end_at(&self, at: u64) -> (bool, bool) {
        let at = index(at);
        let end = self.ends[at / 64] >> (at % 64) & 1 != 0;
        (end, end && self.buf[at] == 0)
    }

    /// Take the next byte out of the buffer.
    fn get(&mut self) -> u8 {
        let at = index(self.read_tail);
        self.ends[at / 64] &= !(1 << (at % 64));
        self.read_tail += 1;
        self.buf[at]
    }

    /// Fill `buf` (`n_tty_read`, `:2184-2313`): in line mode from one line,
    /// in raw mode with what is there. `None` if the reader must wait,
    /// `Some(0)` at an EOF. What does not fit stays for the next read.
    pub fn read(&mut self, buf: &mut [u8]) -> Option<usize> {
        if buf.is_empty() {
            return Some(0);
        }
        let mut n = 0;
        while self.readable() {
            let (end, eof) = self.end_at(self.read_tail);
            if eof {
                // Also when `buf` is full: a Ctrl-D after the last byte
                // belongs to this read (`canon_skip_eof`, `:2053-2074`).
                self.get();
                return Some(n);
            }
            if n == buf.len() {
                break;
            }
            buf[n] = self.get();
            n += 1;
            if end {
                break;
            }
        }
        (n > 0).then_some(n)
    }

    pub fn termios(&self) -> &Termios {
        &self.termios
    }

    /// Change the settings (`n_tty_set_termios`, `:1774-1855`). From line
    /// mode to raw mode, a half-typed line becomes readable. From raw mode
    /// to line mode, the unread bytes become one finished line.
    pub fn set_termios(&mut self, t: Termios) {
        let was_canon = self.termios.l(ICANON);
        self.termios = t;
        if was_canon && !t.l(ICANON) {
            // A Ctrl-D is not a byte, so it goes away. (Linux gives the
            // reader a 0 here.)
            let mut to = self.read_tail;
            for from in self.read_tail..self.read_head {
                if !self.end_at(from).1 {
                    self.buf[index(to)] = self.buf[index(from)];
                    to += 1;
                }
            }
            self.read_head = to;
            self.ends.fill(0);
        } else if !was_canon && t.l(ICANON) {
            if self.read_head != self.read_tail {
                let at = index(self.read_head - 1);
                self.ends[at / 64] |= 1 << (at % 64);
            }
            self.canon_head = self.read_head;
        }
    }

    /// Throw away everything that nobody has read (`reset_buffer_flags`).
    pub fn flush_input(&mut self) {
        self.read_tail = self.read_head;
        self.canon_head = self.read_head;
        self.ends.fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    fn tty() -> NTty {
        NTty::new().unwrap()
    }

    /// Type `keys`; what was echoed, and the signals.
    fn type_in(t: &mut NTty, keys: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut echo, mut signals) = (Vec::new(), Vec::new());
        for &key in keys {
            signals.extend(t.receive(key, &mut |b| echo.extend_from_slice(b)));
        }
        (echo, signals)
    }

    /// The same, for keys that send no signal.
    fn echo(t: &mut NTty, keys: &[u8]) -> String {
        let (echo, signals) = type_in(t, keys);
        assert!(signals.is_empty());
        String::from_utf8(echo).unwrap()
    }

    fn read(t: &mut NTty, max: usize) -> Option<Vec<u8>> {
        let mut buf = alloc::vec![0xee; max];
        let ready = t.readable();
        let n = t.read(&mut buf);
        assert_eq!(n.is_some(), ready || max == 0, "`readable` and `read` agree");
        n.map(|n| buf[..n].to_vec())
    }

    fn line(t: &mut NTty) -> Option<String> {
        read(t, 8192).map(|b| String::from_utf8(b).unwrap())
    }

    /// Change `lflag`: take `off` out, add `on`.
    fn lflag(t: &mut NTty, off: u32, on: u32) {
        let mut termios = *t.termios();
        termios.lflag = termios.lflag & !off | on;
        t.set_termios(termios);
    }

    const RUBOUT: &str = "\x08 \x08";

    #[test]
    fn defaults_match_tty_std_termios() {
        let b = tty().termios().to_bytes();
        assert_eq!(b.len(), 36);
        assert_eq!(b[..17], [0, 5, 0, 0, 5, 0, 0, 0, 0xbf, 4, 0, 0, 0x3b, 0x8a, 0, 0, 0]);
        let cc = [3, 0x1c, 0x7f, 0x15, 4, 0, 1, 0, 0x11, 0x13, 0x1a, 0, 0x12, 0x0f, 0x17, 0x16, 0, 0, 0];
        assert_eq!(b[17..], cc);
        let other: [u8; 36] = core::array::from_fn(|i| i as u8 + 1);
        let t = Termios::from_bytes(&other);
        assert_eq!((t.iflag, t.lflag, t.line, t.cc[0]), (0x0403_0201, 0x100f_0e0d, 17, 18));
        assert_eq!(t.to_bytes(), other);
    }

    #[test]
    fn a_line_is_read_whole() {
        let mut t = tty();
        assert_eq!(echo(&mut t, b"ab"), "ab");
        assert_eq!(line(&mut t), None);
        assert_eq!(echo(&mut t, b"\r"), "\n");
        assert_eq!(line(&mut t).unwrap(), "ab\n");
        assert_eq!(line(&mut t), None);
        // One line for each read.
        type_in(&mut t, b"one\ntwo\r");
        assert_eq!(line(&mut t).unwrap(), "one\n");
        assert_eq!(line(&mut t).unwrap(), "two\n");
    }

    #[test]
    fn a_short_buffer_keeps_the_rest() {
        let mut t = tty();
        type_in(&mut t, b"hello\r");
        assert_eq!(read(&mut t, 2).unwrap(), b"he");
        assert_eq!(read(&mut t, 0).unwrap(), b"");
        assert_eq!(read(&mut t, 9).unwrap(), b"llo\n");
        assert_eq!(read(&mut t, 9), None);
        assert_eq!(read(&mut t, 0).unwrap(), b"", "a read of nothing never waits");
    }

    #[test]
    fn erase_kill_and_word() {
        let mut t = tty();
        assert_eq!(echo(&mut t, b"abX\x7fc\r"), "abX\x08 \x08c\n");
        assert_eq!(line(&mut t).unwrap(), "abc\n");
        assert_eq!(echo(&mut t, b"ab cd\x17e\r"), ["ab cd", RUBOUT, RUBOUT, "e\n"].concat());
        assert_eq!(line(&mut t).unwrap(), "ab e\n");
        assert_eq!(echo(&mut t, b"abc\x15d\r"), ["abc", RUBOUT, RUBOUT, RUBOUT, "d\n"].concat());
        assert_eq!(line(&mut t).unwrap(), "d\n");
        // Ctrl-W takes the spaces after the word too, and stops at a sign.
        type_in(&mut t, b"/bin/l_2  \x17x\r");
        assert_eq!(line(&mut t).unwrap(), "/bin/x\n");
        // Without `IEXTEN` it is a letter like any other.
        lflag(&mut t, IEXTEN, 0);
        assert_eq!(echo(&mut t, b"a\x17\r"), "a^W\n");
        assert_eq!(line(&mut t).unwrap(), "a\x17\n");
    }

    #[test]
    fn erase_follows_the_echo_flags() {
        let mut t = tty();
        lflag(&mut t, ECHO, 0);
        assert_eq!(echo(&mut t, b"abc\x7f\x17xy\x15z\r"), "");
        assert_eq!(line(&mut t).unwrap(), "z\n");
        lflag(&mut t, ECHOE, ECHO);
        assert_eq!(echo(&mut t, b"ab\x7f\r"), "ab^?\n");
        assert_eq!(line(&mut t).unwrap(), "a\n");
        lflag(&mut t, ECHOKE, ECHOE);
        assert_eq!(echo(&mut t, b"ab\x15c\r"), "ab^U\nc\n");
        assert_eq!(line(&mut t).unwrap(), "c\n");
        lflag(&mut t, ECHOK, 0);
        assert_eq!(echo(&mut t, b"ab\x15c\r"), "ab^Uc\n");
        assert_eq!(line(&mut t).unwrap(), "c\n");
    }

    #[test]
    fn erase_stops_at_the_last_line() {
        let mut t = tty();
        assert_eq!(echo(&mut t, b"a\r\x7f\x7fb\r"), "a\nb\n");
        assert_eq!(line(&mut t).unwrap(), "a\n");
        assert_eq!(line(&mut t).unwrap(), "b\n");
        assert_eq!(echo(&mut t, b"\x7f\x17\x15"), "", "nothing to erase");
    }

    #[test]
    fn erase_control_and_tab_widths() {
        let mut t = tty();
        assert_eq!(echo(&mut t, b"\x01\x7f"), ["^A", RUBOUT, RUBOUT].concat());
        t.note_output(b"/ # ");
        assert_eq!(echo(&mut t, b"\t\x7f"), ["\t", &RUBOUT.repeat(4)].concat());
        // Column 4, then "ab" and a tab from 6 to 8, then one from 8 to 16.
        assert_eq!(echo(&mut t, b"ab\t\t"), "ab\t\t");
        assert_eq!(echo(&mut t, b"\x7f"), RUBOUT.repeat(8));
        assert_eq!(echo(&mut t, b"\x7f"), RUBOUT.repeat(2));
        assert_eq!(echo(&mut t, b"\x15"), RUBOUT.repeat(2));
        // Output that ends a line starts again at column 0.
        t.note_output(b"text\n\tx\x08\r12345");
        assert_eq!(echo(&mut t, b"\t\x7f"), ["\t", &RUBOUT.repeat(3)].concat());
        // Without `ECHOCTL` a control character takes no column.
        lflag(&mut t, ECHOCTL, 0);
        assert_eq!(echo(&mut t, b"\x01\x7f"), "\x01");
    }

    #[test]
    fn a_tab_is_measured_from_the_one_before() {
        let mut t = tty();
        t.note_output(b"123");
        // From column 3: "a" to 4, a tab to 8, "^A" to 10, a tab to 16, "b".
        assert_eq!(echo(&mut t, b"a\t\x01\tb"), "a\t^A\tb");
        for width in [1, 6, 2, 4, 1] {
            assert_eq!(echo(&mut t, b"\x7f"), RUBOUT.repeat(width));
        }
    }

    #[test]
    fn ctrl_d() {
        let mut t = tty();
        assert_eq!(echo(&mut t, b"xy\x04"), "xy");
        assert_eq!(line(&mut t).unwrap(), "xy");
        assert_eq!(line(&mut t), None);
        assert_eq!(echo(&mut t, b"\x04"), "");
        assert_eq!(read(&mut t, 0).unwrap(), b"", "a read of nothing does not eat the EOF");
        assert_eq!(line(&mut t).unwrap(), "");
        assert_eq!(line(&mut t), None);
        // A read that ends exactly at the Ctrl-D takes it along. Otherwise
        // the next read would report an EOF that nobody typed.
        type_in(&mut t, b"xy\x04");
        assert_eq!(read(&mut t, 2).unwrap(), b"xy");
        assert_eq!(read(&mut t, 2), None);
        // A `\0` byte is data, not an EOF.
        assert_eq!(echo(&mut t, b"\0\r"), "^@\n");
        assert_eq!(line(&mut t).unwrap(), "\0\n");
    }

    #[test]
    fn eol_characters_end_a_line() {
        let mut t = tty();
        let mut termios = Termios::STD;
        termios.cc[VEOL] = b';';
        termios.cc[VEOL2] = b'!';
        t.set_termios(termios);
        assert_eq!(echo(&mut t, b"a;b!"), "a;b!");
        assert_eq!(line(&mut t).unwrap(), "a;");
        assert_eq!(line(&mut t).unwrap(), "b!");
        lflag(&mut t, IEXTEN, 0);
        type_in(&mut t, b"b!");
        assert_eq!(line(&mut t), None);
    }

    /// The value 0 switches a control character off (busybox does that to
    /// some), so the byte 0 does nothing special.
    #[test]
    fn control_characters_can_be_switched_off() {
        let mut t = tty();
        t.set_termios(Termios { cc: [0; 19], ..Termios::STD });
        assert_eq!(type_in(&mut t, b"\0\x03\x04\r"), (b"^@^C^D\n".to_vec(), Vec::new()));
        assert_eq!(line(&mut t).unwrap(), "\0\x03\x04\n");
    }

    #[test]
    fn long_line_keeps_4095_and_newline() {
        let mut t = tty();
        let keys: Vec<u8> = (0..5000).map(|i| b'a' + (i % 26) as u8).collect();
        assert_eq!(echo(&mut t, &keys).len(), 5000);
        assert_eq!(line(&mut t), None);
        type_in(&mut t, b"\r");
        let got = read(&mut t, 8192).unwrap();
        assert_eq!(got.len(), 4096);
        assert_eq!(got[..4095], keys[..4095]);
        assert_eq!(got[4095], b'\n');
        // The next line is right again.
        type_in(&mut t, b"next\r");
        assert_eq!(line(&mut t).unwrap(), "next\n");
    }

    #[test]
    fn a_full_buffer_drops_but_ctrl_c_works() {
        let mut t = tty();
        for _ in 0..585 {
            type_in(&mut t, b"123456\r");
        }
        assert_eq!(echo(&mut t, b"z\r"), "", "dropped, and not echoed");
        assert_eq!(line(&mut t).unwrap(), "123456\n");
        // Now there is room for 7 bytes. A half line that fills them can
        // still be erased.
        assert_eq!(echo(&mut t, b"abcdefgh\x7fG\r"), ["abcdefg", RUBOUT, "G"].concat());
        assert_eq!(type_in(&mut t, b"\x03"), (b"^C".to_vec(), alloc::vec![2]));
        assert_eq!(line(&mut t), None);
        type_in(&mut t, b"new\r");
        assert_eq!(line(&mut t).unwrap(), "new\n");
    }

    #[test]
    fn signals_flush_and_echo() {
        let mut t = tty();
        assert_eq!(type_in(&mut t, b"ab\x03"), (b"ab^C".to_vec(), alloc::vec![2]));
        assert_eq!(line(&mut t), None);
        type_in(&mut t, b"\r");
        assert_eq!(line(&mut t).unwrap(), "\n", "\"ab\" is gone");
        assert_eq!(type_in(&mut t, b"\x1c\x1a"), (b"^\\^Z".to_vec(), alloc::vec![3, 20]));
        type_in(&mut t, b"done\r");
        type_in(&mut t, b"\x03");
        assert_eq!(line(&mut t), None, "finished lines are emptied too");

        lflag(&mut t, 0, NOFLSH);
        assert_eq!(type_in(&mut t, b"ab\x03\r").1, [2]);
        assert_eq!(line(&mut t).unwrap(), "ab\n");
        lflag(&mut t, ECHO, 0);
        assert_eq!(type_in(&mut t, b"\x03"), (Vec::new(), alloc::vec![2]));
    }

    #[test]
    fn raw_mode() {
        let mut t = tty();
        lflag(&mut t, ICANON | ECHO | ISIG, 0);
        assert_eq!(line(&mut t), None);
        assert_eq!(type_in(&mut t, b"\x03\r"), (Vec::new(), Vec::new()));
        assert_eq!(line(&mut t).unwrap(), "\x03\n");
        type_in(&mut t, b"\x7f\x04\x15");
        assert_eq!(read(&mut t, 2).unwrap(), b"\x7f\x04");
        assert_eq!(line(&mut t).unwrap(), "\x15");
        // One place stays free, so that line mode can still end the line.
        type_in(&mut t, &[b'x'; 5000]);
        assert_eq!(line(&mut t).unwrap().len(), 4095);
        // Without `ICRNL`, Enter stays `\r`.
        t.set_termios(Termios { iflag: 0, ..*t.termios() });
        type_in(&mut t, b"\r");
        assert_eq!(line(&mut t).unwrap(), "\r");
    }

    #[test]
    fn echo_without_line_mode_and_echonl() {
        let mut t = tty();
        lflag(&mut t, ICANON, 0);
        assert_eq!(echo(&mut t, b"a\x01\t\x7f\r"), "a^A\t^?\n");
        lflag(&mut t, ECHO, ICANON | ECHONL);
        assert_eq!(echo(&mut t, b"secret\r"), "\n");
    }

    #[test]
    fn mode_changes() {
        let mut t = tty();
        type_in(&mut t, b"half");
        assert_eq!(line(&mut t), None);
        lflag(&mut t, ICANON, 0);
        assert_eq!(line(&mut t).unwrap(), "half");

        type_in(&mut t, b"x");
        lflag(&mut t, 0, ICANON);
        type_in(&mut t, b"y\x7f\x7f\x7fz\r");
        assert_eq!(line(&mut t).unwrap(), "x", "a finished line: nothing can erase it");
        assert_eq!(line(&mut t).unwrap(), "z\n");

        // Nothing unread: no line appears.
        lflag(&mut t, ICANON, 0);
        lflag(&mut t, 0, ICANON);
        assert_eq!(line(&mut t), None);

        // Finished lines become plain bytes, and a Ctrl-D is no byte.
        type_in(&mut t, b"one\rtwo\x04\x04th");
        lflag(&mut t, ICANON, 0);
        assert_eq!(line(&mut t).unwrap(), "one\ntwoth");
        // Other flags leave the input alone.
        lflag(&mut t, 0, ICANON);
        type_in(&mut t, b"one\rtw");
        lflag(&mut t, ECHO, 0);
        type_in(&mut t, b"o\r");
        assert_eq!(line(&mut t).unwrap(), "one\n");
        assert_eq!(line(&mut t).unwrap(), "two\n");
    }

    #[test]
    fn flush_empties_everything() {
        let mut t = tty();
        type_in(&mut t, b"one\r\x04half");
        t.flush_input();
        assert_eq!(line(&mut t), None);
        type_in(&mut t, b"two\r");
        assert_eq!(line(&mut t).unwrap(), "two\n");
    }

    /// A line end that a flush forgets would cut a later line in two, when
    /// the ring comes around to its place.
    #[test]
    fn a_flush_forgets_the_line_ends() {
        for keys in [&b"a\rb\r\x04c\x03"[..], b"a\rb\r\x04c"] {
            let mut t = tty();
            type_in(&mut t, keys);
            t.flush_input();
            let long = [&[b'x'; 1000][..], b"\n"].concat();
            for round in 0..5 {
                type_in(&mut t, &long);
                assert_eq!(read(&mut t, 8192).unwrap(), long, "round {round}");
            }
        }
    }

    #[test]
    fn signals_work_in_raw_mode_too() {
        let mut t = tty();
        lflag(&mut t, ICANON | ECHO, 0);
        assert_eq!(type_in(&mut t, b"ab\x03"), (Vec::new(), alloc::vec![2]));
        assert_eq!(line(&mut t), None, "the input is emptied");
        assert_eq!(type_in(&mut t, b"\x1c\x1ac").1, [3, 20]);
        assert_eq!(line(&mut t).unwrap(), "c");
    }

    /// In raw mode there is no line to finish, so a full buffer keeps every
    /// byte it has and drops the new ones.
    #[test]
    fn a_full_raw_buffer_keeps_what_it_has() {
        let mut t = tty();
        lflag(&mut t, ICANON | ECHO | ISIG, 0);
        let keys: Vec<u8> = (0..5000).map(|i| b'a' + (i % 26) as u8).collect();
        type_in(&mut t, &keys);
        assert_eq!(read(&mut t, 8192).unwrap(), keys[..4095]);
    }

    #[test]
    fn counters_wrap() {
        let mut t = tty();
        for i in 0..3000 {
            let text = alloc::format!("{i:06}\n");
            type_in(&mut t, text.as_bytes());
            assert_eq!(line(&mut t).unwrap(), text);
        }
        // A line that lies across the end of the ring, read in pieces.
        for i in 0..3000 {
            let text = alloc::format!("{i:06}\n");
            type_in(&mut t, text.as_bytes());
            let mut got = read(&mut t, 4).unwrap();
            got.extend(read(&mut t, 4).unwrap());
            assert_eq!(got, text.as_bytes());
        }
    }
}
