//! The paints a pass caught panicking, kept by the pass until it commits (ADR-0478 §3).
//!
//! The walk holds the owner by `&self`, so a catch writes here, and every serve of the pass
//! reads this set before it calls a paint: a node is caught once per pass however often the
//! pass reaches it (the repaint after a layer update, a boundary a take-back unserved, a
//! boundary served after the frame's repaint). The commit moves the caught nodes into the
//! owner's poison table and their reports into its queue; a pass that unwinds commits nothing.

use flui_foundation::RenderId;
use flui_foundation::panic::{CaughtPanic, is_internal_invariant};
use rustc_hash::FxHashSet;

use super::super::{PAINT_PANIC_REPORT_BOUND, PaintPanic, PaintPanicSite, PipelineOwner};

/// The paints one pass caught, and the poisoned nodes it painted without a panic.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct CaughtPaints {
    /// Every node whose paint the pass caught.
    ids: FxHashSet<RenderId>,
    /// The reports of the caught nodes that were not poisoned when the pass began, oldest
    /// first: at most [`PAINT_PANIC_REPORT_BOUND`].
    reports: Vec<PaintPanic>,
    /// The caught nodes past the bound that a report would have named.
    unreported: u32,
    /// The poisoned nodes the pass painted without a panic.
    recovered: Vec<RenderId>,
}

impl CaughtPaints {
    /// Whether the pass caught `id`'s paint.
    pub(super) fn contains(&self, id: RenderId) -> bool {
        !self.ids.is_empty() && self.ids.contains(&id)
    }

    /// Records the panic `caught` out of `id`'s paint at `site`, and destroys its payload
    /// under containment. A node already poisoned when the pass began is not reported again:
    /// its failure streak was reported when it entered the table.
    pub(super) fn catch(
        &mut self,
        owner: &PipelineOwner,
        id: RenderId,
        render_object: &'static str,
        site: PaintPanicSite,
        caught: CaughtPanic,
    ) {
        let payload_text = caught.text().map(Box::<str>::from);
        // The payload's destructor is user code; it runs contained as the panic drops.
        drop(caught);
        if !self.ids.insert(id) {
            debug_assert!(false, "BUG: a pass paints a caught node at most once");
            return;
        }
        if owner.paint_poison.contains(id) {
            tracing::debug!(
                render_object,
                id = id.as_u64(),
                %site,
                "a poisoned render object's paint panicked again; its box stays filled"
            );
            return;
        }
        if self.reports.len() < PAINT_PANIC_REPORT_BOUND {
            let internal_invariant = payload_text.as_deref().is_some_and(is_internal_invariant);
            self.reports.push(PaintPanic {
                render_id: id,
                render_object,
                site,
                payload_text,
                internal_invariant,
                context: owner.tree_context(id),
            });
        } else {
            self.unreported = self.unreported.saturating_add(1);
        }
    }

    /// Records that the poisoned node `id` painted without a panic.
    pub(super) fn recover(&mut self, id: RenderId) {
        self.recovered.push(id);
    }

    /// Whether the pass caught nothing and painted no poisoned node: its commit leaves the
    /// table and the queue as they are.
    pub(super) fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.recovered.is_empty()
    }

    /// Commits the pass into `owner`'s poison table and report queue, and lists in `changed`
    /// each node that entered or left the table. A node the pass painted and then caught stays
    /// poisoned.
    pub(super) fn commit(&mut self, owner: &mut PipelineOwner, changed: &mut Vec<RenderId>) {
        let ids = &self.ids;
        owner.paint_poison.commit(
            ids.iter().copied(),
            self.recovered
                .iter()
                .copied()
                .filter(|id| !ids.contains(id)),
            |id| changed.push(id),
        );
        for report in self.reports.drain(..) {
            owner.paint_panics.push(report);
        }
        owner
            .paint_panics
            .count_unreported(std::mem::take(&mut self.unreported));
        self.ids.clear();
        self.recovered.clear();
    }

    /// Empties every list for the next pass, whatever a pass that unwound left in it.
    pub(super) fn clear(&mut self) {
        self.ids.clear();
        self.reports.clear();
        self.unreported = 0;
        self.recovered.clear();
    }
}
