// SPDX-License-Identifier: GPL-2.0-only
//! Buckets for measured times: every value is counted, and a percentile is
//! right to one part in 16. Up to 31 each value has a bucket of its own; from
//! there on each power of two has 16 of them. Linux counterpart: the
//! histograms of `kernel/trace/trace_events_hist.c`, whose buckets are powers
//! of two (`.log2`) or all of one size.

/// The buckets that each power of two has, as a power of two.
const SUB_BITS: u32 = 4;
const SUB: usize = 1 << SUB_BITS;
/// How many buckets there are for all values of a `u32`.
pub const BUCKETS: usize = (u32::BITS - SUB_BITS + 1) as usize * SUB;

/// The bucket of `value`.
pub fn bucket_of(value: u32) -> usize {
    // How many low bits do not count: the highest 5 do.
    let shift = (u32::BITS - value.leading_zeros()).saturating_sub(SUB_BITS + 1);
    shift as usize * SUB + (value >> shift) as usize
}

/// The largest value in bucket `i`.
fn upper_end(i: usize) -> u32 {
    let shift = (i / SUB).saturating_sub(1);
    let next = (i - shift * SUB + 1) as u64;
    ((next << shift) - 1) as u32
}

/// The value that `percent` of all counted values do not pass, rounded up to
/// the end of its bucket. `None` if nothing was counted.
pub fn percentile(counts: &[u64; BUCKETS], percent: u64) -> Option<u32> {
    let total: u64 = counts.iter().sum();
    let rank = (total * percent).div_ceil(100).max(1);
    let mut seen = 0;
    let reaches_rank = |&n: &u64| {
        seen += n;
        seen >= rank
    };
    counts.iter().position(reaches_rank).map(upper_end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(values: impl IntoIterator<Item = u32>) -> [u64; BUCKETS] {
        let mut counts = [0; BUCKETS];
        for v in values {
            counts[bucket_of(v)] += 1;
        }
        counts
    }

    #[test]
    fn buckets_follow_each_other() {
        assert_eq!(bucket_of(0), 0);
        assert_eq!(bucket_of(31), 31);
        assert_eq!(bucket_of(u32::MAX), BUCKETS - 1);
        for i in 0..BUCKETS - 1 {
            let end = upper_end(i);
            assert_eq!(bucket_of(end), i, "the end of bucket {i}");
            assert_eq!(bucket_of(end + 1), i + 1, "the start of the next one");
        }
        assert_eq!(upper_end(BUCKETS - 1), u32::MAX);
    }

    #[test]
    fn a_bucket_is_narrow() {
        for i in 1..BUCKETS {
            let (start, end) = (upper_end(i - 1) + 1, upper_end(i));
            assert!(end - start <= start / 16, "bucket {i}: {start} to {end}");
        }
    }

    #[test]
    fn percentiles() {
        let counts = count(1..=20);
        assert_eq!(percentile(&counts, 50), Some(10));
        assert_eq!(percentile(&counts, 95), Some(19));
        assert_eq!(percentile(&counts, 100), Some(20));
        // One large value does not move the median.
        assert_eq!(percentile(&count([5, 5, 5, 1_000_000]), 50), Some(5));
        assert_eq!(percentile(&count([7]), 1), Some(7));
        assert_eq!(percentile(&count([]), 50), None);
    }
}
