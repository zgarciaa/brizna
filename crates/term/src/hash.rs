//! A fast hasher for the terminal's small integer keys (packed styles,
//! string hashes, link slots), in place of std's SipHash, which costs more
//! than the lookup itself on every style change of a flood.
//!
//! One rotate, xor and multiply per word, as rustc's FxHasher. It is not
//! resistant to crafted collisions: the worst a program can do with styles
//! chosen to collide is slow down its own output in its own terminal.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

const K: u64 = 0xf135_7aea_2e62_a9c5;

#[derive(Clone, Copy, Default)]
pub struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut w = [0u8; 8];
            w[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(w));
        }
    }

    #[inline]
    fn write_u8(&mut self, x: u8) {
        self.write_u64(x.into());
    }

    #[inline]
    fn write_u16(&mut self, x: u16) {
        self.write_u64(x.into());
    }

    #[inline]
    fn write_u32(&mut self, x: u32) {
        self.write_u64(x.into());
    }

    #[inline]
    fn write_u64(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(5) ^ x).wrapping_mul(K);
    }

    #[inline]
    fn write_usize(&mut self, x: usize) {
        self.write_u64(x as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        // The multiply leaves the best bits at the top; hashbrown takes the
        // bucket from the low ones.
        self.0.rotate_left(26)
    }
}

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, Hash};

    fn h(x: impl Hash) -> u64 {
        BuildHasherDefault::<FastHasher>::default().hash_one(x)
    }

    #[test]
    fn neighbors_spread_over_the_low_bits() {
        // Ids 0..1024 land in at least 900 of 1024 buckets.
        let mut seen = [false; 1024];
        for i in 0u32..1024 {
            seen[(h(i) & 1023) as usize] = true;
        }
        assert!(seen.iter().filter(|&&s| s).count() > 900);
    }

    #[test]
    fn bytes_hash_like_words() {
        assert_eq!(h(7u64), {
            let mut s = FastHasher::default();
            s.write(&7u64.to_le_bytes());
            s.finish()
        });
    }
}
