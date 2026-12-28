//! Sliver protocol parent data variants - Specialized types for scrollable
//! layouts.

use std::hash::{Hash, Hasher};

use super::ParentData;
use flui_foundation::geometry::{Offset, canonical_bits_f64};

// ============================================================================
// SLIVER MULTI BOX ADAPTOR PARENT DATA
// ============================================================================

/// The pair a lazy sliver hands down to each materialised child.
///
/// Both halves travel together by construction. Keeping them in one value is
/// the point: the failure this exists to prevent is a semantic position that
/// drifts from the row it describes, which is exactly what happens when the two
/// are threaded, stamped, or defaulted independently.
///
/// Minted by the lazy host, inherited through however many component
/// elements sit between it and the child's first render descendant, and
/// consumed once at adopt time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub struct SliverSlot {
    /// The logical index: what layout and the band walk key on.
    pub logical: usize,
    /// The position within the semantic set, or `None` for a child that is not
    /// a member of it — see
    /// [`SliverMultiBoxAdaptorParentData::semantic_index`].
    pub semantic: Option<usize>,
}

impl SliverSlot {
    /// A slot whose semantic position is its logical index.
    ///
    /// The 1:1 case; interleaved delegates supply explicit positions instead.
    #[must_use]
    pub const fn identity(logical: usize) -> Self {
        Self {
            logical,
            semantic: Some(logical),
        }
    }

    /// A slot for a child that occupies a logical index without being a member
    /// of the semantic set — a separator, a header the reader should not count.
    #[must_use]
    pub const fn unindexed(logical: usize) -> Self {
        Self {
            logical,
            semantic: None,
        }
    }

    /// The slot of a child that stands at `semantic` in the semantic set, or outside it.
    #[must_use]
    pub const fn with_semantic(mut self, semantic: Option<usize>) -> Self {
        self.semantic = semantic;
        self
    }
}

/// Parent data for sliver multi-box adaptor children (SliverList, etc).
///
/// Combines logical offset, index, and keep-alive functionality.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SliverMultiBoxAdaptorParentData {
    /// Logical offset in scrollable axis.
    pub layout_offset: f64,

    /// Index of this child in the list.
    pub index: usize,

    /// This child's position within the *semantic* set, when it is a member.
    ///
    /// Distinct from [`Self::index`], which is the LOGICAL index layout and the
    /// band walk key on. The two coincide for a delegate that materialises one
    /// set member per logical index, and
    /// diverge for any that interleaves non-members, such as a separated
    /// list that puts separators at odd logical indices. `None`
    /// means "not a member of the set": a separator has a logical index and no
    /// position to announce.
    ///
    /// Carried beside the logical index rather than derived from it, because
    /// the delegate is the only thing that knows which is which and the
    /// semantics assembler that publishes the position never sees the delegate.
    pub semantic_index: Option<usize>,
}

impl SliverMultiBoxAdaptorParentData {
    /// Create with a logical index that is also its semantic position.
    #[must_use]
    pub const fn new(index: usize) -> Self {
        Self {
            layout_offset: 0.0,
            index,
            semantic_index: Some(index),
        }
    }

    /// Create with a logical index and an explicit semantic position.
    ///
    /// `None` marks a child that is not a member of the set.
    #[must_use]
    pub const fn with_semantic_index(index: usize, semantic_index: Option<usize>) -> Self {
        Self {
            layout_offset: 0.0,
            index,
            semantic_index,
        }
    }

    /// Create at origin with index 0.
    #[must_use]
    pub const fn zero() -> Self {
        Self::new(0)
    }

    /// Builder: set layout offset.
    #[must_use]
    pub const fn with_layout_offset(mut self, offset: f64) -> Self {
        self.layout_offset = offset;
        self
    }

    /// Builder: set index.
    #[must_use]
    pub const fn with_index(mut self, index: usize) -> Self {
        self.index = index;
        // Both halves, or neither. Moving the logical index while leaving the
        // semantic one behind is exactly the drift these two travel together to
        // prevent -- `zero().with_index(9)` would otherwise keep announcing the
        // position it held at index 0. A caller that needs them to differ says
        // so through [`Self::with_semantic_index`].
        self.semantic_index = Some(index);
        self
    }

    /// Check if at origin.
    #[inline]
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.layout_offset == 0.0
    }
}

impl Default for SliverMultiBoxAdaptorParentData {
    fn default() -> Self {
        Self::zero()
    }
}

impl Hash for SliverMultiBoxAdaptorParentData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        canonical_bits_f64(self.layout_offset).hash(state);
        self.index.hash(state);
    }
}

/// Describes nothing: the index and the semantic position are the child's slot in its list,
/// which the element side stamps and the list's layout rewrites, and the layout offset is the
/// layout's output. No view sets any of them.
impl crate::parent_data::ParentData for SliverMultiBoxAdaptorParentData {}

// ============================================================================
// SLIVER PHYSICAL PARENT DATA
// ============================================================================

/// Parent data for sliver children with physical paint offset.
///
/// Unlike logical offset, paint offset is the actual position where
/// the child should be painted relative to the viewport.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SliverPhysicalParentData {
    /// Physical paint offset from viewport origin.
    pub paint_offset: Offset,
}

impl SliverPhysicalParentData {
    /// Create with paint offset.
    #[must_use]
    pub const fn new(paint_offset: Offset) -> Self {
        Self { paint_offset }
    }

    /// Create at origin.
    #[must_use]
    pub const fn zero() -> Self {
        Self::new(Offset::ZERO)
    }

    /// Builder: set paint offset.
    #[must_use]
    pub const fn with_paint_offset(mut self, offset: Offset) -> Self {
        self.paint_offset = offset;
        self
    }

    /// Check if at origin.
    #[inline]
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.paint_offset == Offset::ZERO
    }
}

impl Default for SliverPhysicalParentData {
    fn default() -> Self {
        Self::zero()
    }
}

impl ParentData for SliverPhysicalParentData {}

impl Hash for SliverPhysicalParentData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        canonical_bits_f64(self.paint_offset.dx).hash(state);
        canonical_bits_f64(self.paint_offset.dy).hash(state);
    }
}

// `PartialEq` by hand: a NaN field is the same as itself, as the canonical bits the
// `Hash` below stores make it, so a value holding NaN keeps `Eq`'s promise.
impl PartialEq for SliverPhysicalParentData {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        crate::float_eq::same_offset(self.paint_offset, other.paint_offset)
    }
}

impl Eq for SliverPhysicalParentData {}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// `with_index` moves BOTH halves.
    ///
    /// Moving the logical index while leaving the semantic one behind is the
    /// drift the pair exists to prevent, and this builder is where it can
    /// happen — the constructors derive both from one value and cannot
    /// disagree with themselves.
    #[test]
    fn with_index_moves_the_semantic_position_too() {
        let moved = SliverMultiBoxAdaptorParentData::zero().with_index(9);
        assert_eq!(
            (moved.index, moved.semantic_index),
            (9, Some(9)),
            "`Some(0)` here is the position the child held before the move, \
             which would announce it as item 1 rather than item 10"
        );
    }
}
