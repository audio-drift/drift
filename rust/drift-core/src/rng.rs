//! Randomness for the radio, injected so tests and the parity harness can
//! seed it.
//!
//! The C++ shuffled with `QRandomGenerator::global()`, which can't be
//! seeded. Here the queue takes any [`RandomSource`]; [`SplitMix64`] is a
//! small, fast, well-distributed generator. A music shuffle needs no
//! cryptographic strength.

use std::hash::{BuildHasher, Hasher};

/// A source of uniformly distributed random numbers.
pub trait RandomSource {
    /// The next 64 random bits.
    fn next_u64(&mut self) -> u64;

    /// A uniform integer in `0..n` (Lemire's multiply-shift with rejection, unbiased).
    ///
    /// # Panics
    /// If `n` is 0.
    ///
    /// ```
    /// use drift_core::{RandomSource, SplitMix64};
    /// let mut rng = SplitMix64::new(1);
    /// assert!((0..1000).all(|_| rng.below(7) < 7));
    /// ```
    fn below(&mut self, n: usize) -> usize {
        assert!(n > 0, "below(0)");
        let n = n as u64;
        loop {
            let product = u128::from(self.next_u64()) * u128::from(n);
            let low = product as u64;
            // Reject the few draws that would favour small results.
            if low >= n.wrapping_neg() % n {
                return (product >> 64) as usize;
            }
        }
    }

    /// Fisher–Yates shuffle: every order equally likely.
    ///
    /// ```
    /// use drift_core::{RandomSource, SplitMix64};
    /// let mut v: Vec<u32> = (0..10).collect();
    /// SplitMix64::new(3).shuffle(&mut v);
    /// v.sort();
    /// assert_eq!(v, (0..10).collect::<Vec<_>>());
    /// ```
    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

/// SplitMix64 (Steele, Lea & Flood, 2014): one 64-bit state word.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// A generator that always produces the same sequence for `seed`.
    ///
    /// ```
    /// use drift_core::{RandomSource, SplitMix64};
    /// assert_eq!(SplitMix64::new(0).next_u64(), 0xe220a8397b1dcdaf);
    /// ```
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// A generator seeded from the process's random hash keys, for real use.
    pub fn from_entropy() -> Self {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(0x5eed);
        Self::new(hasher.finish())
    }
}

impl RandomSource for SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entropy_seeds_differ() {
        let a = SplitMix64::from_entropy().next_u64();
        let b = SplitMix64::from_entropy().next_u64();
        assert_ne!(a, b);
    }

    #[test]
    #[should_panic(expected = "below(0)")]
    fn below_zero_panics() {
        SplitMix64::new(1).below(0);
    }

    #[test]
    fn below_rejects_biased_draws_for_large_ranges() {
        // Just over half of all u64 draws are rejected for this n.
        let n = (usize::MAX / 2) + 2;
        let mut rng = SplitMix64::new(9);
        assert!((0..64).all(|_| rng.below(n) < n));
    }

    #[test]
    fn below_is_roughly_uniform() {
        let mut rng = SplitMix64::new(42);
        let mut counts = [0u32; 6];
        for _ in 0..60_000 {
            counts[rng.below(6)] += 1;
        }
        assert!(counts.iter().all(|&c| (9_000..11_000).contains(&c)), "{counts:?}");
    }
}
