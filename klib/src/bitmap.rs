// SPDX-License-Identifier: GPL-2.0-only
//! A fixed-size bitmap that hands out the lowest clear bit. Linux
//! counterpart: `find_first_zero_bit` (`lib/find_bit.c`) with
//! `__set_bit`/`__clear_bit`.

/// `64 * WORDS` bits, all clear at first.
#[derive(Debug)]
pub struct Bitmap<const WORDS: usize> {
    words: [u64; WORDS],
}

impl<const WORDS: usize> Bitmap<WORDS> {
    pub const fn new() -> Self {
        Bitmap { words: [0; WORDS] }
    }

    /// Sets the lowest clear bit and returns its number, or `None` if every
    /// bit is set.
    pub fn alloc(&mut self) -> Option<usize> {
        let (i, word) = self.words.iter_mut().enumerate().find(|(_, w)| **w != u64::MAX)?;
        let bit = word.trailing_ones() as usize;
        *word |= 1 << bit;
        Some(i * 64 + bit)
    }

    /// Clears `bit`. `false` if it was not set or is out of range.
    pub fn free(&mut self, bit: usize) -> bool {
        let Some(word) = self.words.get_mut(bit / 64) else {
            return false;
        };
        let mask = 1 << (bit % 64);
        let was_set = *word & mask != 0;
        *word &= !mask;
        was_set
    }
}

impl<const WORDS: usize> Default for Bitmap<WORDS> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_takes_the_lowest_clear_bit() {
        let mut b = Bitmap::<2>::new();
        for i in 0..70 {
            assert_eq!(b.alloc(), Some(i), "across the word boundary too");
        }
        assert!(b.free(3));
        assert!(b.free(65));
        assert_eq!(b.alloc(), Some(3));
        assert_eq!(b.alloc(), Some(65));
        assert_eq!(b.alloc(), Some(70));
    }

    #[test]
    fn free_then_alloc_reuses() {
        let mut b = Bitmap::<1>::new();
        assert_eq!((b.alloc(), b.alloc(), b.alloc()), (Some(0), Some(1), Some(2)));
        assert!(b.free(1));
        assert_eq!(b.alloc(), Some(1));
        assert_eq!(b.alloc(), Some(3));
    }

    #[test]
    fn full_bitmap_gives_none() {
        let mut b = Bitmap::<1>::new();
        for i in 0..64 {
            assert_eq!(b.alloc(), Some(i));
        }
        assert_eq!(b.alloc(), None);
        assert!(b.free(17));
        assert_eq!(b.alloc(), Some(17));
        assert_eq!(b.alloc(), None);
    }

    #[test]
    fn double_free_is_false() {
        let mut b = Bitmap::<1>::new();
        assert_eq!(b.alloc(), Some(0));
        assert!(b.free(0));
        assert!(!b.free(0), "already clear");
        assert!(!b.free(5), "never set");
        assert!(!b.free(64), "out of range");
        assert!(!b.free(usize::MAX));
    }
}
