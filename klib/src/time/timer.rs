// SPDX-License-Identifier: GPL-2.0-only
//! Sleeps that end at a time: who sleeps until when, and how long a
//! `struct timespec` is in ticks. Linux counterpart: `kernel/time/timer.c`
//! (a wheel of buckets, for very many timers), `kernel/time/sleep_timeout.c`
//! and `include/linux/jiffies.h`.

use super::HZ;
use crate::uapi::errno::{EINVAL, ENOMEM};
use alloc::vec::Vec;

/// Nanoseconds in a second.
pub const NSEC_PER_SEC: i64 = 1_000_000_000;

/// The longest sleep in ticks, about 584 million years; so a tick count plus
/// a sleep never wraps.
const MAX_SLEEP: u64 = 1 << 62;

struct Sleeper<T> {
    expires: u64,
    id: u64,
    item: T,
}

/// Items that wait for a tick. The list is sorted, the first to expire at
/// the end, so taking that one out needs no memory and moves nothing. There
/// are few: at most one for each process.
pub struct Sleepers<T> {
    list: Vec<Sleeper<T>>,
    next_id: u64,
}

impl<T> Default for Sleepers<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Sleepers<T> {
    pub const fn new() -> Self {
        Sleepers { list: Vec::new(), next_id: 0 }
    }

    /// Adds `item`, which waits for tick `expires`, and returns its ID for
    /// [`remove`](Self::remove). `-ENOMEM` if there is no memory.
    pub fn insert(&mut self, expires: u64, item: T) -> Result<u64, i64> {
        self.list.try_reserve(1).map_err(|_| -ENOMEM)?;
        let id = self.next_id;
        self.next_id += 1;
        // Of two with the same tick, the older one goes first.
        let at = self.list.partition_point(|s| (s.expires, s.id) > (expires, id));
        self.list.insert(at, Sleeper { expires, id, item });
        Ok(id)
    }

    /// Takes out the item with this ID, if it has not expired.
    pub fn remove(&mut self, id: u64) -> Option<T> {
        let at = self.list.iter().position(|s| s.id == id)?;
        Some(self.list.remove(at).item)
    }

    /// Takes out the next item whose tick has come at `now`, the earliest
    /// first.
    pub fn pop_expired(&mut self, now: u64) -> Option<T> {
        if self.next_expiry()? > now {
            return None;
        }
        self.list.pop().map(|s| s.item)
    }

    /// The tick at which the first item expires.
    pub fn next_expiry(&self) -> Option<u64> {
        self.list.last().map(|s| s.expires)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// How many ticks from now a sleep of `sec` seconds and `nsec` nanoseconds
/// ends (`timespec64_to_jiffies`, and the tick more that `msleep` adds). It
/// is rounded up, with one tick more because the current one is partly over
/// already: a sleep is never too short. `-EINVAL` for a negative time or a
/// second or more in `nsec` (`timespec64_valid`, `include/linux/time64.h`).
pub fn timespec_to_jiffies(sec: i64, nsec: i64) -> Result<u64, i64> {
    let (Ok(sec), Ok(nsec), true) = (u64::try_from(sec), u64::try_from(nsec), nsec < NSEC_PER_SEC) else {
        return Err(-EINVAL);
    };
    let ticks = nsec.div_ceil(NSEC_PER_SEC as u64 / HZ) + 1;
    Ok(sec.saturating_mul(HZ).saturating_add(ticks).min(MAX_SLEEP))
}

/// The point in time that is `sec` seconds and `nsec` nanoseconds after the
/// start of its clock, in nanoseconds. One that does not fit (after more than
/// 584 years) is the largest number: never. `-EINVAL` as in
/// [`timespec_to_jiffies`].
pub fn timespec_to_ns(sec: i64, nsec: i64) -> Result<u64, i64> {
    timespec_to_jiffies(sec, nsec)?;
    // Both are checked now, so neither is negative.
    Ok((sec as u64).saturating_mul(NSEC_PER_SEC as u64).saturating_add(nsec as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(s: &mut Sleepers<char>, now: u64) -> String {
        core::iter::from_fn(|| s.pop_expired(now)).collect()
    }

    #[test]
    fn expired_in_order() {
        let mut s = Sleepers::new();
        for (expires, item) in [(30, 'c'), (10, 'a'), (20, 'b'), (20, 'B'), (40, 'd'), (10, 'A')] {
            s.insert(expires, item).unwrap();
        }
        assert_eq!(drain(&mut s, 9), "");
        assert_eq!(drain(&mut s, 20), "aAbB");
        assert_eq!(drain(&mut s, 20), "");
        assert_eq!((s.len(), s.is_empty()), (2, false));
        assert_eq!(drain(&mut s, u64::MAX), "cd");
        assert!(s.is_empty());
    }

    #[test]
    fn remove_by_id() {
        let mut s = Sleepers::new();
        let a = s.insert(10, 'a').unwrap();
        let b = s.insert(10, 'b').unwrap();
        let c = s.insert(5, 'c').unwrap();
        assert_eq!(s.remove(b), Some('b'));
        assert_eq!(s.remove(b), None);
        assert_eq!(drain(&mut s, 5), "c");
        assert_eq!(s.remove(c), None, "it has expired");
        // An ID is never used again.
        let d = s.insert(10, 'd').unwrap();
        assert!(![a, b, c].contains(&d));
        assert_eq!(s.remove(a), Some('a'));
        assert_eq!(drain(&mut s, 10), "d");
    }

    #[test]
    fn next_expiry_follows() {
        let mut s = Sleepers::new();
        assert_eq!(s.next_expiry(), None);
        s.insert(20, 'b').unwrap();
        assert_eq!(s.next_expiry(), Some(20));
        let a = s.insert(10, 'a').unwrap();
        s.insert(30, 'c').unwrap();
        assert_eq!(s.next_expiry(), Some(10));
        s.remove(a);
        assert_eq!(s.next_expiry(), Some(20));
        assert_eq!(s.pop_expired(20), Some('b'));
        assert_eq!(s.next_expiry(), Some(30));
    }

    #[test]
    fn timespec_rounds_up() {
        assert_eq!(timespec_to_jiffies(0, 0), Ok(1));
        assert_eq!(timespec_to_jiffies(0, 1), Ok(2));
        assert_eq!(timespec_to_jiffies(0, 4_000_000), Ok(2));
        assert_eq!(timespec_to_jiffies(0, 4_000_001), Ok(3));
        assert_eq!(timespec_to_jiffies(0, 999_999_999), Ok(251));
        assert_eq!(timespec_to_jiffies(1, 0), Ok(251));
        assert_eq!(timespec_to_jiffies(i64::MAX, 999_999_999), Ok(1 << 62));
        for (sec, nsec) in [(-1, 0), (0, -1), (0, 1_000_000_000), (i64::MIN, i64::MIN)] {
            assert_eq!(timespec_to_jiffies(sec, nsec), Err(-EINVAL), "{sec} {nsec}");
        }
    }

    #[test]
    fn a_time_that_does_not_fit_is_never() {
        assert_eq!(timespec_to_ns(0, 0), Ok(0));
        assert_eq!(timespec_to_ns(2, 5), Ok(2_000_000_005));
        // The largest number is in second 18,446,744,073.
        assert_eq!(timespec_to_ns(18_446_744_073, 709_551_615), Ok(u64::MAX));
        assert_eq!(timespec_to_ns(18_446_744_073, 709_551_616), Ok(u64::MAX));
        assert_eq!(timespec_to_ns(i64::MAX, 999_999_999), Ok(u64::MAX));
        for (sec, nsec) in [(-1, 0), (0, -1), (0, 1_000_000_000)] {
            assert_eq!(timespec_to_ns(sec, nsec), Err(-EINVAL), "{sec} {nsec}");
        }
    }
}
