//! Pinned children of the lazy multi-box slivers.
//!
//! A pinned child is a resident the element tree keeps through a pin
//! (`KeepAliveHandle::pin` in `flui-view`) while it lies outside the cache
//! band. The sliver lays it out after the band, at its estimated place, so the
//! semantics tree keeps it and focus can measure it. It is laid out and placed
//! like any other child, which is what the semantics walk asks for, so the
//! sliver announces the slots [`PinnedChildren::lay_out`] lays out on its shown
//! record (`crate::shown::SliverParts`), which paint and hit testing read:
//! nothing else would keep it off screen, since a viewport clip is not there
//! under `Clip::None`. Its extent goes into none of the sliver's geometry,
//! anchor or measured extents.

use std::collections::BTreeSet;
use std::ops::Range;

use flui_foundation::Variable;
use flui_foundation::geometry::Offset;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::SliverLayoutContext;
use flui_rendering::parent_data::SliverMultiBoxAdapterParentData;

use crate::shown::PartsBuilder;

/// Where one pinned child goes: the constraints it is laid out under, its
/// main-axis layout offset and its paint offset.
pub(super) struct PinnedPlace {
    pub(super) constraints: BoxConstraints,
    pub(super) layout_offset: f64,
    pub(super) paint_offset: Offset,
}

/// The pinned indices a lazy sliver was told about.
#[derive(Clone, Debug, Default)]
pub(super) struct PinnedChildren {
    indices: BTreeSet<usize>,
}

impl PinnedChildren {
    /// Replace the pinned indices. A change relays out the sliver and
    /// republishes its semantics, since a pinned child joins the tree.
    pub(super) fn set(&mut self, indices: &BTreeSet<usize>) -> RenderUpdateImpact {
        if self.indices == *indices {
            return RenderUpdateImpact::NONE;
        }
        self.indices.clone_from(indices);
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    }

    /// The pinned indices, inside the band or outside it.
    pub(super) fn indices(&self) -> &BTreeSet<usize> {
        &self.indices
    }

    /// Lay out and place every pinned index outside `band` that has an
    /// attached child, at the place `place` gives for its logical index, and
    /// announce each slot laid out on `pass`. An index `place` has no place
    /// for (past the end of the data) is skipped.
    pub(super) fn lay_out(
        &self,
        band: Range<usize>,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdapterParentData>,
        pass: &mut PartsBuilder,
        mut place: impl FnMut(usize) -> Option<PinnedPlace>,
    ) -> flui_rendering::RenderResult<()> {
        if self.indices.is_empty() {
            return Ok(());
        }
        for slot in 0..ctx.child_count() {
            let Some(index) = ctx.child_parent_data(slot).map(|data| data.index) else {
                continue;
            };
            if band.contains(&index) || !self.indices.contains(&index) {
                continue;
            }
            let Some(at) = place(index) else {
                continue;
            };
            ctx.layout_box_child(slot, at.constraints)?;
            ctx.position_child(slot, at.paint_offset);
            if let Some(data) = ctx.child_parent_data_mut(slot) {
                data.layout_offset = at.layout_offset;
            }
            pass.announce(slot);
        }
        Ok(())
    }
}
