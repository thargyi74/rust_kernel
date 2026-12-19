// SPDX-License-Identifier: GPL-2.0-only
//! The bytes inside a pipe, and how much of a write may go in at once.
//! Linux counterpart: `fs/pipe.c`.
//!
//! Linux keeps a ring of pages (`struct pipe_buffer`), so that it can pass
//! whole pages on. Ours is a ring of bytes in one buffer.

use alloc::vec::Vec;

/// A write of at most this many bytes goes in whole or not at all.
pub use crate::uapi::limits::PIPE_BUF;
/// How many bytes a pipe holds: two pages (Linux starts with 16,
/// `PIPE_DEF_BUFFERS`).
pub const PIPE_RING_SIZE: usize = 8192;

/// The bytes that were written and not yet read, in order.
pub struct PipeRing {
    /// Always `PIPE_RING_SIZE` bytes long.
    buf: Vec<u8>,
    /// Where the oldest byte is.
    head: usize,
    len: usize,
}

impl PipeRing {
    /// An empty ring, or `None` if there is no memory for it.
    pub fn new() -> Option<PipeRing> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(PIPE_RING_SIZE).ok()?;
        buf.resize(PIPE_RING_SIZE, 0);
        Some(PipeRing { buf, head: 0, len: 0 })
    }

    /// How many bytes wait to be read.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many bytes still fit.
    pub fn space(&self) -> usize {
        PIPE_RING_SIZE - self.len
    }

    /// Adds the front part of `bytes` that fits, and returns its length.
    pub fn push(&mut self, bytes: &[u8]) -> usize {
        let n = bytes.len().min(self.space());
        let tail = (self.head + self.len) % PIPE_RING_SIZE;
        // Up to the end of the buffer, and the rest from its start.
        let (first, second) = bytes[..n].split_at(n.min(PIPE_RING_SIZE - tail));
        self.buf[tail..tail + first.len()].copy_from_slice(first);
        self.buf[..second.len()].copy_from_slice(second);
        self.len += n;
        n
    }

    /// Copies the oldest bytes to `out`, as many as there are and fit, and
    /// returns how many. They stay in the ring: the caller may still fail
    /// to hand them on.
    pub fn peek(&self, out: &mut [u8]) -> usize {
        let n = out.len().min(self.len);
        let (first, second) = out[..n].split_at_mut(n.min(PIPE_RING_SIZE - self.head));
        first.copy_from_slice(&self.buf[self.head..self.head + first.len()]);
        second.copy_from_slice(&self.buf[..second.len()]);
        n
    }

    /// Drops the `n` oldest bytes. Panics if there are fewer.
    pub fn consume(&mut self, n: usize) {
        assert!(n <= self.len, "consume {n} of {} bytes", self.len);
        self.head = (self.head + n) % PIPE_RING_SIZE;
        self.len -= n;
    }
}

/// How many of the `remaining` bytes of a write of `total` bytes may go
/// into `space` free bytes now; 0 means wait. A write of at most `PIPE_BUF`
/// bytes goes in whole, so two writers never mix their small records; a
/// larger one takes what fits (`anon_pipe_write`, `pipe.c:507-676`).
pub fn writable_now(space: usize, remaining: usize, total: usize) -> usize {
    if total <= PIPE_BUF && space < remaining { 0 } else { space.min(remaining) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n` bytes that repeat only after 251, so a byte in the wrong place
    /// shows.
    fn pattern(from: usize, n: usize) -> Vec<u8> {
        (from..from + n).map(|i| (i % 251) as u8).collect()
    }

    /// Everything in the ring.
    fn contents(ring: &PipeRing) -> Vec<u8> {
        let mut out = vec![0xff; PIPE_RING_SIZE + 1];
        let n = ring.peek(&mut out);
        assert_eq!(n, ring.len());
        out.truncate(n);
        out
    }

    #[test]
    fn push_peek_consume() {
        let mut ring = PipeRing::new().unwrap();
        assert_eq!(ring.push(b"hello "), 6);
        assert_eq!(ring.push(b"world"), 5);
        assert_eq!((ring.len(), ring.space()), (11, 8192 - 11));
        let mut out = [0; 4];
        assert_eq!((ring.peek(&mut out), &out), (4, b"hell"));
        ring.consume(4);
        assert_eq!(contents(&ring), b"o world");
        ring.consume(7);
        assert!(ring.is_empty());
        assert_eq!(contents(&ring), b"");
    }

    #[test]
    fn wraparound() {
        let mut ring = PipeRing::new().unwrap();
        assert_eq!(ring.push(&pattern(0, 6000)), 6000);
        ring.consume(5000);
        assert_eq!(ring.push(&pattern(6000, 6000)), 6000);
        assert_eq!(contents(&ring), pattern(5000, 7000));
        // A short peek that ends at, just after and well after the wrap.
        for n in [3192, 3193, 5000] {
            let mut out = vec![0; n];
            assert_eq!(ring.peek(&mut out), n);
            assert_eq!(out, pattern(5000, n), "peek of {n}");
        }
        // And consume across it.
        ring.consume(4000);
        assert_eq!(contents(&ring), pattern(9000, 3000));
    }

    #[test]
    fn full_and_empty() {
        let mut ring = PipeRing::new().unwrap();
        assert_eq!((ring.len(), ring.space(), ring.is_empty()), (0, 8192, true));
        assert_eq!(ring.push(b""), 0);
        assert_eq!(ring.push(&pattern(0, 8190)), 8190);
        // Only the front of the bytes fits.
        assert_eq!(ring.push(&pattern(8190, 10)), 2);
        assert_eq!((ring.len(), ring.space(), ring.is_empty()), (8192, 0, false));
        assert_eq!(ring.push(b"x"), 0);
        assert_eq!(contents(&ring), pattern(0, 8192));
        ring.consume(8192);
        assert_eq!((ring.len(), ring.space()), (0, 8192));
    }

    #[test]
    fn peek_does_not_consume() {
        let mut ring = PipeRing::new().unwrap();
        ring.push(b"abc");
        assert_eq!(contents(&ring), b"abc");
        assert_eq!(contents(&ring), b"abc");
        assert_eq!(ring.peek(&mut []), 0);
        assert_eq!(ring.len(), 3);
    }

    #[test]
    #[should_panic(expected = "consume 4 of 3 bytes")]
    fn consume_needs_the_bytes() {
        let mut ring = PipeRing::new().unwrap();
        ring.push(b"abc");
        ring.consume(4);
    }

    #[test]
    fn small_writes_are_all_or_nothing() {
        assert_eq!(writable_now(4095, 4096, 4096), 0);
        assert_eq!(writable_now(4096, 4096, 4096), 4096);
        assert_eq!(writable_now(0, 1, 1), 0);
        assert_eq!(writable_now(8192, 1, 1), 1);
    }

    #[test]
    fn large_writes_take_what_fits() {
        assert_eq!(writable_now(100, 5000, 5000), 100);
        assert_eq!(writable_now(8192, 900, 5000), 900);
        assert_eq!(writable_now(0, 900, 5000), 0);
        // The last bytes of a large write are not a small write.
        assert_eq!(writable_now(100, 900, 4097), 100);
    }
}
