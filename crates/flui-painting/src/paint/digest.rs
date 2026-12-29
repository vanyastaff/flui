//! The bytes of a value as its `Debug` text holds them.

use std::hash::Hasher as _;

use rustc_hash::FxHasher;

/// Bytes too many to print, by their number and a hash of them: `FxHasher` has no seed, so the same
/// bytes print alike in every process of one target.
pub(super) struct Digest {
    len: usize,
    hash: u64,
}

impl Digest {
    pub(super) fn of(bytes: &[u8]) -> Self {
        let mut hasher = FxHasher::default();
        hasher.write(bytes);
        Self {
            len: bytes.len(),
            hash: hasher.finish(),
        }
    }
}

impl std::fmt::Debug for Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes #{:016x}", self.len, self.hash)
    }
}
