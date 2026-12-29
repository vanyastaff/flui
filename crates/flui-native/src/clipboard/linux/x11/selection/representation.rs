//! One representation of what the application owns a selection with: the bytes
//! a target is answered with, encoded a chunk at a time from the one copy
//! every answer shares.

use std::borrow::Cow;
use std::sync::Arc;

use x11rb::protocol::xproto;

use crate::clipboard::text::TextForm;

/// What a target is answered with.
#[derive(Clone)]
pub(super) struct Representation {
    /// The type of the property it is written to.
    pub(super) kind: xproto::Atom,
    pub(super) body: Body,
    /// How many bytes it takes in all.
    pub(super) len: usize,
}

/// Where a representation's bytes come from.
#[derive(Clone)]
pub(super) enum Body {
    /// The text, encoded in a form.
    Text(TextForm, Arc<str>),
    /// Bytes written as they are.
    Bytes(Arc<[u8]>),
}

impl Body {
    /// At most `limit` bytes from position `from` of what is held, and the
    /// position the next chunk starts at.
    pub(super) fn chunk(&self, from: usize, limit: usize) -> (Cow<'_, [u8]>, usize) {
        match self {
            Self::Text(form, text) => form.encode_chunk(text, from, limit),
            Self::Bytes(bytes) => {
                let end = from.saturating_add(limit).min(bytes.len());
                (Cow::Borrowed(&bytes[from..end]), end)
            }
        }
    }

    /// Whether `other` reads the same allocation, in whatever form.
    pub(super) fn shares(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(_, ours), Self::Text(_, theirs)) => Arc::ptr_eq(ours, theirs),
            (Self::Bytes(ours), Self::Bytes(theirs)) => Arc::ptr_eq(ours, theirs),
            (Self::Text(..), Self::Bytes(_)) | (Self::Bytes(_), Self::Text(..)) => false,
        }
    }

    /// How many bytes the allocation holds.
    pub(super) fn held(&self) -> usize {
        match self {
            Self::Text(_, text) => text.len(),
            Self::Bytes(bytes) => bytes.len(),
        }
    }
}
