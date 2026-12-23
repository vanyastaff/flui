//! Which placement of an entry's texels a recording or a binding was made
//! against (ADR-0461 §3).
//!
//! An image entry, an image atlas page and a glyph slot each carry the
//! [`Generation`] their holder minted when it placed them. Whatever can change
//! their texels (an eviction, a re-placement by an atlas's own LRU, an atlas
//! reset, a page made after another went) places them again under a new one,
//! and a page that grows keeps every slot's. A recording stores the generation
//! of each image and glyph it names, and its splice compares each with its
//! holder's, or, while no glyph page can evict, the [`PageGeneration`] of the
//! glyph pages for all its glyphs at once: the same generation names the same
//! texels. A binding is kept under the generation of the texture it binds, so
//! a binding of an evicted texture is never taken for its successor.

use std::num::NonZeroU64;

use flui_foundation::{IdExhausted, IdMint};

/// One placement of an entry's texels: an image entry or a glyph slot.
/// Minted only by a [`GenerationMint`], so two placements of one holder
/// never share one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Generation(NonZeroU64);

/// An atlas's page: the texture of one image atlas page, or the glyph
/// atlas's pages from one reset to the next. A page made after another went
/// answers a new one. A type of its own, so a page's generation is never
/// taken for the generation of an entry placed on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PageGeneration(Generation);

/// The generations one holder mints, increasing, never one twice.
#[derive(Debug, Default)]
pub(crate) struct GenerationMint(IdMint<NonZeroU64>);

impl GenerationMint {
    /// The generation of the next placement, or [`IdExhausted`] once the
    /// mint is spent, after `u64::MAX` placements: the holder then places
    /// nothing more.
    pub(crate) fn next(&self) -> Result<Generation, IdExhausted> {
        self.0.next().map(Generation)
    }

    /// The generation of the next page, from the same sequence as
    /// [`Self::next`].
    pub(crate) fn next_page(&self) -> Result<PageGeneration, IdExhausted> {
        self.next().map(PageGeneration)
    }
}

#[cfg(test)]
mod tests {
    use super::GenerationMint;

    /// Every placement takes a new generation, and a spent mint places
    /// nothing rather than handing one out again.
    #[test]
    fn a_mint_never_hands_out_a_generation_twice() {
        let mint = GenerationMint::default();
        let first = mint.next().expect("a fresh mint");
        let second = mint.next().expect("a fresh mint");
        assert_ne!(first, second);

        let spent = GenerationMint(flui_foundation::IdMint::starting_after(u64::MAX - 1));
        assert!(spent.next().is_ok(), "the last generation");
        assert!(spent.next().is_err(), "a spent mint places nothing");
        assert!(spent.next_page().is_err(), "nor a page");
    }
}
