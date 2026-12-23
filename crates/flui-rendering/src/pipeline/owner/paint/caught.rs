//! What one pass's paints of panicking and poisoned nodes came to, kept by the pass until it
//! commits (ADR-0478 §3).
//!
//! The walk holds the owner by `&self`, so the pass writes here, and every serve of the pass
//! reads a node's status here before the owner's table: a pass can reach a node more than once
//! (the repaint after a layer update, a boundary a take-back unserved, a boundary served after
//! the frame's repaint), and each reach after the first follows what the first came to. A node
//! caught is filled on every later reach and asked to paint no more; a poisoned node that
//! painted is painted again, though its own flags were spent on the first reach. The commit
//! moves the caught nodes into the owner's poison table and their reports into its queue, and
//! lifts the poison of the nodes that painted; a pass that unwinds commits nothing.

use flui_foundation::RenderId;
use flui_foundation::panic::{CaughtPanic, is_internal_invariant};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::super::{PAINT_PANIC_REPORT_BOUND, PaintPanic, PaintPanicSite, PipelineOwner};

/// What a pass's paint of one node came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::pipeline::owner) enum PassPaint {
    /// Its paint panicked: every later reach of the pass fills its box.
    Caught,
    /// It was poisoned when the pass began, and a walk of the pass spent the invalidation that
    /// lets its paint be called again: a paint or a measure that did not panic, or a measure
    /// whose panic is not the node's, which the paint after it answers for ([`Self::Caught`] if
    /// that panics too). Every later reach of the pass calls its paint, and the commit lifts its
    /// poison.
    Recovered,
}

/// The paints one pass caught, and the poisoned nodes whose paint it called without catching one.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct CaughtPaints {
    /// The status of each node the pass caught or found poisoned and painted.
    status: FxHashMap<RenderId, PassPaint>,
    /// The reports of the caught nodes that were not poisoned when the pass began, oldest
    /// first: at most [`PAINT_PANIC_REPORT_BOUND`].
    reports: Vec<PaintPanic>,
    /// The caught nodes past the bound that a report would have named.
    unreported: u32,
}

impl CaughtPaints {
    /// What the pass's paint of `id` came to so far, if the pass caught it or painted it out of
    /// the poison table.
    pub(super) fn status(&self, id: RenderId) -> Option<PassPaint> {
        if self.status.is_empty() {
            return None;
        }
        self.status.get(&id).copied()
    }

    /// Whether the pass caught `id`'s paint.
    pub(super) fn caught(&self, id: RenderId) -> bool {
        self.status(id) == Some(PassPaint::Caught)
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
        if self.status.insert(id, PassPaint::Caught) == Some(PassPaint::Caught) {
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

    /// Records that the pass spent the invalidation of the poisoned node `id` and caught no
    /// paint of it ([`PassPaint::Recovered`]). A node the pass caught already stays caught.
    pub(super) fn recover(&mut self, id: RenderId) {
        self.status.entry(id).or_insert(PassPaint::Recovered);
    }

    /// Whether the pass caught nothing and painted no poisoned node: its commit leaves the
    /// table and the queue as they are.
    pub(super) fn is_empty(&self) -> bool {
        self.status.is_empty()
    }

    /// Commits the pass into `owner`'s poison table and report queue, and lists in `changed`
    /// each node that entered or left the table. A node the pass painted and then caught stays
    /// poisoned.
    pub(super) fn commit(
        &mut self,
        owner: &mut PipelineOwner,
        changed: &mut SmallVec<[RenderId; 4]>,
    ) {
        let status = &self.status;
        let with = |wanted: PassPaint| {
            status
                .iter()
                .filter(move |&(_, &paint)| paint == wanted)
                .map(|(&id, _)| id)
        };
        owner
            .paint_poison
            .commit(with(PassPaint::Caught), with(PassPaint::Recovered), |id| {
                changed.push(id);
            });
        for report in self.reports.drain(..) {
            owner.paint_panics.push(report);
        }
        owner
            .paint_panics
            .count_unreported(std::mem::take(&mut self.unreported));
        self.status.clear();
    }

    /// Empties every list for the next pass, whatever a pass that unwound left in it.
    pub(super) fn clear(&mut self) {
        self.status.clear();
        self.reports.clear();
        self.unreported = 0;
    }
}
