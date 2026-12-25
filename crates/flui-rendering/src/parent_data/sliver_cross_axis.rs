//! Per-child track policy for cross-axis sliver groups.

use std::num::NonZeroU32;

/// How a cross-axis sliver group assigns one child's track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the group assigns a track by each allocation, and a `_` arm would size a new one wrongly"
)]
pub enum SliverCrossAxisAllocation {
    /// Claim the child's explicitly reported cross-axis extent first.
    Content,
    /// Share the remaining extent proportionally, with a positive weight.
    Flex(NonZeroU32),
}

impl Default for SliverCrossAxisAllocation {
    fn default() -> Self {
        Self::Flex(NonZeroU32::MIN)
    }
}

/// Authored track policy. Committed positions stay in the render tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SliverCrossAxisParentData {
    /// Track allocation; ordinary children default to one flexible share.
    pub allocation: SliverCrossAxisAllocation,
}

impl SliverCrossAxisParentData {
    /// A track that takes `allocation`.
    #[must_use]
    pub const fn new(allocation: SliverCrossAxisAllocation) -> Self {
        Self { allocation }
    }
}

impl super::ParentData for SliverCrossAxisParentData {
    /// `parent.allocation` (`Content` or `Flex`) and, for a flexible track, `parent.flex`, its
    /// weight; nothing for the one flexible share a child the view left alone takes.
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        use flui_foundation::inspect::Value;

        if self.allocation == SliverCrossAxisAllocation::default() {
            return;
        }
        let variant = |name| Value::Variant {
            ty: "SliverCrossAxisAllocation",
            name,
        };
        match self.allocation {
            SliverCrossAxisAllocation::Content => {
                out.value("parent.allocation", variant("Content"));
            }
            SliverCrossAxisAllocation::Flex(weight) => {
                out.value("parent.allocation", variant("Flex"));
                // One type for `parent.flex` under every parent: `FlexParentData` writes an `i64`.
                out.field("parent.flex", &i64::from(weight.get()));
            }
        }
    }
}
