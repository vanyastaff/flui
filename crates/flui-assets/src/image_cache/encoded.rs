//! [`EncodedImage`]: the bytes of an encoded image an application holds,
//! as the identity a cache keeps its decoded image under.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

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

impl EncodedImage {
    /// The image encoded in `bytes`.
    #[must_use]
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        let bytes = bytes.into();
        // A 64-bit SipHash of the bytes: two distinct buffers with one
        // hash and one length cost a byte comparison, never a wrong match.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Self {
            bytes,
            hash: hasher.finish(),
        }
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
