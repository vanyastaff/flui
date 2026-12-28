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

use std::ops::Range;

use flui_foundation::Variable;
use flui_foundation::geometry::Offset;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::SliverLayoutContext;
use flui_rendering::lazy::LazyKey;
use flui_rendering::lazy::LazyParentData;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::virtualization::Virtualizer;
use smallvec::SmallVec;

use super::item_extent::{ExtentAnswers, ItemExtentDimensions, asked_extent};
use super::virtualized_band::stored_extent;
use crate::shown::PartsBuilder;

/// Where one pinned child goes: the constraints it is laid out under, its
/// main-axis layout offset and its paint offset.
pub(super) struct PinnedPlace {
    pub(super) constraints: BoxConstraints,
    pub(super) layout_offset: f64,
    pub(super) paint_offset: Offset,
}

/// The keys of the pinned children a lazy sliver was told about, ascending.
///
/// A list pins the few rows that hold the keyboard focus or a drag, so the keys lie inline.
#[derive(Clone, Debug)]
pub(super) struct PinnedChildren<K> {
    keys: SmallVec<[K; 2]>,
}

impl<K> Default for PinnedChildren<K> {
    fn default() -> Self {
        Self {
            keys: SmallVec::new(),
        }
    }
}

impl<K: LazyKey> PinnedChildren<K> {
    /// Replace the pinned keys, given ascending. A change relays out the sliver and
    /// republishes its semantics, since a pinned child joins the tree.
    pub(super) fn set(&mut self, keys: &[K]) -> RenderUpdateImpact {
        debug_assert!(
            keys.is_sorted(),
            "BUG: pinned keys are handed over ascending"
        );
        if self.keys.as_slice() == keys {
            return RenderUpdateImpact::NONE;
        }
        self.keys.clear();
        self.keys.extend_from_slice(keys);
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    }

    /// The pinned keys, ascending.
    pub(super) fn keys(&self) -> &[K] {
        &self.keys
    }

    /// Whether the child at `key` is pinned.
    pub(super) fn holds(&self, key: K) -> bool {
        self.keys.binary_search(&key).is_ok()
    }
}

impl PinnedChildren<usize> {
    /// Lay out and place every pinned index outside `band` that has an
    /// attached child, at the place `place` gives for its index, and
    /// announce each slot laid out on `pass`. An index `place` has no place
    /// for (past the end of the data) is skipped.
    pub(super) fn lay_out(
        &self,
        band: Range<usize>,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        pass: &mut PartsBuilder,
        mut place: impl FnMut(usize) -> Option<PinnedPlace>,
    ) -> flui_rendering::RenderResult<()> {
        if self.keys.is_empty() {
            return Ok(());
        }
        for slot in 0..ctx.child_count() {
            let Some(index) = ctx.child_parent_data(slot).map(LazyParentData::key) else {
                continue;
            };
            if band.contains(&index) || !self.holds(index) {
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

/// The answers of pinned rows outside the band that the offset index holds none for, by index:
/// kept beside the index, since a pin moves no offset (ADR-0265 §2), and forgotten with the
/// index's answers and when the row is no longer pinned outside the band. The varied-extent
/// list and the tree sliver hold one each.
#[derive(Debug, Default)]
pub(super) struct PinnedAnswers(Vec<(usize, f64)>);

impl PinnedAnswers {
    /// Asks `answers` once for each pinned row in `outside_band` that neither the index nor this
    /// record holds an answer for, and forgets the answers of rows no longer listed.
    ///
    /// # Errors
    ///
    /// An answer that is not finite or is negative; the answers asked before it are kept.
    pub(super) fn ask(
        &mut self,
        virtualizer: &Virtualizer,
        answers: &dyn ExtentAnswers,
        dimensions: &ItemExtentDimensions,
        outside_band: impl Iterator<Item = usize>,
    ) -> flui_rendering::RenderResult<()> {
        let mut kept = 0;
        for index in outside_band {
            if index >= virtualizer.len() || virtualizer.is_measured(index) {
                continue;
            }
            let answer = match self.0.iter().position(|&(held, _)| held == index) {
                Some(at) => self.0.remove(at).1,
                None => asked_extent(answers, index, dimensions)?,
            };
            self.0.insert(kept, (index, answer));
            kept += 1;
        }
        self.0.truncate(kept);
        Ok(())
    }

    /// The answers [`ask`](Self::ask) holds, by index, for a layout to store rather than ask
    /// again.
    pub(super) fn held(&self) -> &[(usize, f64)] {
        &self.0
    }

    /// The extent a pinned row outside the band is laid out at: its stored answer, the answer
    /// [`ask`](Self::ask) holds for it, or its estimate past the count.
    pub(super) fn extent(&self, virtualizer: &Virtualizer, index: usize) -> f64 {
        if !virtualizer.is_measured(index)
            && let Some(&(_, answer)) = self.0.iter().find(|&&(held, _)| held == index)
        {
            return answer;
        }
        stored_extent(virtualizer, index)
    }

    /// Forgets every answer: the index's answers, or the rows they were asked for, changed.
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}
