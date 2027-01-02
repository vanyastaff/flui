//! [`EncodedImage`]: the bytes of an encoded image an application holds,
//! as the identity a cache keeps its decoded image under.

use std::fmt;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};
use std::sync::{Arc, OnceLock};

/// The encoded bytes (PNG, JPEG, GIF, …) of an image an application already
/// holds, read by [`ImageSource::memory`](super::ImageSource::memory).
///
/// Equal bytes are one image, wherever they are stored: two values compare
/// by allocation first, then by hash and length, then byte for byte. The
/// bytes are hashed once, when the value is made, so a probe of the cache
/// costs no pass over them until two distinct buffers hash alike. Cloning
/// shares the bytes.
#[derive(Clone)]
pub struct EncodedImage {
    bytes: Arc<[u8]>,
    hash: u64,
}

/// Process-seeded SipHash shared across in-memory image bytes and [`ImageSource`](super::ImageSource)
/// cache keys so untrusted URLs, paths, and byte buffers are hashed once at construction while
/// keeping randomized collision resistance.
pub(super) fn sip_hash_one<T: Hash + ?Sized>(value: &T) -> u64 {
    static KEYS: OnceLock<RandomState> = OnceLock::new();
    KEYS.get_or_init(RandomState::new).hash_one(value)
}

impl EncodedImage {
    /// The image encoded in `bytes`.
    ///
    /// Hashes the bytes in one pass, and copies them unless they come as an
    /// `Arc<[u8]>`: make the value once and keep it, rather than in each build.
    #[must_use]
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        let bytes = bytes.into();
        let hash = sip_hash_one(&*bytes);
        Self { bytes, hash }
    }

    pub(super) const fn precomputed_hash(&self) -> u64 {
        self.hash
    }

    /// The encoded bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The encoded bytes, shared.
    pub(super) fn shared(&self) -> Arc<[u8]> {
        Arc::clone(&self.bytes)
    }
}

impl PartialEq for EncodedImage {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.bytes, &other.bytes)
            || (self.hash == other.hash
                && self.bytes.len() == other.bytes.len()
                && self.bytes == other.bytes)
    }
}

impl Eq for EncodedImage {}

impl Hash for EncodedImage {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash.hash(state);
    }
}

/// The length and the hash: the bytes may be megabytes, and an application's
/// image is its content.
impl fmt::Debug for EncodedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodedImage")
            .field("len", &self.bytes.len())
            .field("hash", &self.hash)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::hash::{BuildHasher, BuildHasherDefault};

    use super::EncodedImage;

    fn hash_of(image: &EncodedImage) -> u64 {
        BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(image)
    }

    /// Equal bytes in two allocations are equal and hash alike; other bytes
    /// of the same length are neither, and the debug form names only the
    /// length and the hash.
    #[test]
    fn equal_bytes_are_one_image_and_other_bytes_are_not() {
        let first = EncodedImage::new(vec![1_u8, 2, 3]);
        let copy = EncodedImage::new(vec![1_u8, 2, 3]);
        let other = EncodedImage::new(vec![1_u8, 2, 4]);
        let shorter = EncodedImage::new(vec![1_u8, 2]);

        assert_eq!(first.bytes(), &[1, 2, 3]);
        assert_eq!(first, first.clone());
        assert_eq!(first, copy);
        assert_eq!(hash_of(&first), hash_of(&copy));
        assert_ne!(first, other);
        assert_ne!(first, shorter);
        assert_ne!(hash_of(&first), hash_of(&other));

        // A forged hash: equal hashes alone never make two images one.
        let forged = EncodedImage {
            bytes: other.shared(),
            hash: first.hash,
        };
        assert_ne!(first, forged, "equal hashes still compare the bytes");
        let forged_short = EncodedImage {
            bytes: shorter.shared(),
            hash: first.hash,
        };
        assert_ne!(first, forged_short, "equal hashes still compare the length");

        assert_eq!(
            format!("{first:?}"),
            format!("EncodedImage {{ len: 3, hash: {} }}", first.hash)
        );
    }
}
