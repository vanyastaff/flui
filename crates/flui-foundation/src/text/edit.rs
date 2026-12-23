//! What lies between two versions of one text.

use std::ops::Range;

/// The one stretch in which two texts differ.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextEdit {
    /// The bytes of the older text that are gone.
    pub removed: Range<usize>,
    /// How many bytes of the newer text stand in their place, from the same
    /// start.
    pub inserted: usize,
}

impl TextEdit {
    /// What turned `old` into `new`: what lies between the start and the end
    /// they share, in whole characters. `None` when they are equal.
    pub fn between(old: &str, new: &str) -> Option<Self> {
        if old == new {
            return None;
        }
        // The bytes both share are the same, so a character cut by their end, or by
        // the start of what both end with, is cut in both at the same byte of it:
        // what is a boundary in one text is one in the other.
        let start = old.floor_char_boundary(shared_start(old.as_bytes(), new.as_bytes()));
        let (old_rest, new_rest) = (&old[start..], &new[start..]);
        let shared = shared_end(old_rest.as_bytes(), new_rest.as_bytes());
        let gone = old_rest.ceil_char_boundary(old_rest.len() - shared);
        Some(Self {
            removed: start..start + gone,
            inserted: new_rest.len() - (old_rest.len() - gone),
        })
    }
}

/// How many bytes are compared at once: a comparison of two slices runs at
/// memory speed, one of two bytes does not.
const STRIDE: usize = 256;

/// How many bytes `a` and `b` start with alike.
fn shared_start(a: &[u8], b: &[u8]) -> usize {
    let (a_strides, _) = a.as_chunks::<STRIDE>();
    let (b_strides, _) = b.as_chunks::<STRIDE>();
    let strides = STRIDE * shared(a_strides, b_strides);
    strides + shared(&a[strides..], &b[strides..])
}

/// How many bytes `a` and `b` end with alike.
fn shared_end(a: &[u8], b: &[u8]) -> usize {
    let (_, a_strides) = a.as_rchunks::<STRIDE>();
    let (_, b_strides) = b.as_rchunks::<STRIDE>();
    let strides = STRIDE * shared(a_strides.iter().rev(), b_strides.iter().rev());
    let (a, b) = (&a[..a.len() - strides], &b[..b.len() - strides]);
    strides + shared(a.iter().rev(), b.iter().rev())
}

/// How many items `a` and `b` start with alike.
fn shared<T: PartialEq>(a: impl IntoIterator<Item = T>, b: impl IntoIterator<Item = T>) -> usize {
    a.into_iter().zip(b).take_while(|(a, b)| a == b).count()
}
