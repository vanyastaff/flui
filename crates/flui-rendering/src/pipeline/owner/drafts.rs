//! The end of a frame's layout: each draft its last layouts left is decided and taken over, once
//! (ADR-0521 §7).

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;

use crate::layout::{DueDraft, Rerun, Settled, Verdict};
use crate::pipeline::handle::AttachmentEpoch;

use super::PipelineOwner;

/// Lends the owner for one step. Between two steps nothing of this module borrows it.
pub(super) trait Lend {
    fn lend<R>(&mut self, step: impl FnOnce(&mut PipelineOwner) -> R) -> R;
}

impl Lend for PipelineOwner {
    fn lend<R>(&mut self, step: impl FnOnce(&mut PipelineOwner) -> R) -> R {
        step(self)
    }
}

/// Hands over the drafts of the nodes that are laid out and placed. That of any other node waits.
///
/// Whoever decides on a proposal is called while the owner is not lent. A panic of theirs refuses
/// the proposal, and the first one is resumed once every draft is settled.
pub(super) fn hand_over(owner: &mut impl Lend) {
    let is_asked_outside = owner.lend(|owner| owner.scheduler.take_asked_from_outside());
    let due = owner.lend(PipelineOwner::take_due_nodes);
    let mut failure = FirstPanic::new();
    for (id, epoch) in due {
        let Some(draft) = owner.lend(|owner| owner.take_draft(id, epoch)) else {
            continue;
        };
        let mut draft = draft.of_a_frame_asked_outside(is_asked_outside);
        if draft.is_void() {
            failure.retire(draft);
            continue;
        }
        let verdict = failure.contain(|| draft.decide()).unwrap_or_else(|| {
            failure.contain(|| {
                tracing::error!(
                    id = %id,
                    "whoever decides on what the layout of a render object proposed panicked"
                );
            });
            Verdict::Again
        });
        let settled = match owner.lend(|owner| owner.settle_draft(id, epoch, draft, verdict)) {
            Ok(Some(settled)) => settled,
            Ok(None) => continue,
            Err(draft) => {
                failure.retire(draft);
                continue;
            }
        };
        let Settled { rerun, retired } = settled;
        failure.retire(retired);
        match rerun {
            Rerun::Rests => {}
            Rerun::NextFrame => {
                // In the inbox, which no phase of this frame takes a layout from.
                let node = owner.lend(|owner| owner.local_render_invalidation_handle(id));
                failure.contain(|| node.map(|node| node.request_rerun()));
            }
            Rerun::Spent => {
                failure.contain(|| {
                    tracing::warn!(
                        id = %id,
                        "a render object asked for a layout of itself in too many frames running; \
                         it waits for a change from outside"
                    );
                });
            }
        }
    }
    failure.resume();
}

impl PipelineOwner {
    /// Takes the nodes whose draft is due off the list, and leaves the others on it.
    fn take_due_nodes(&mut self) -> Vec<(RenderId, AttachmentEpoch)> {
        let mut due = self.local_dirty.take_drafts();
        if due.is_empty() {
            return due;
        }
        due.retain(|&(id, epoch)| self.holds(id, epoch));
        let waiting: Vec<_> = due
            .extract_if(.., |(id, _)| !self.is_laid_out_and_placed(*id))
            .collect();
        if !waiting.is_empty() {
            self.local_dirty.keep_drafts(waiting);
        }
        due
    }

    fn holds(&self, id: RenderId, epoch: AttachmentEpoch) -> bool {
        self.render_tree
            .get(id)
            .is_some_and(|node| node.is_attached_for(epoch))
    }

    /// Whether the last layout of every ancestor of `id`, up to the root, placed the node below it,
    /// and `id` awaits no layout.
    fn is_laid_out_and_placed(&self, id: RenderId) -> bool {
        let tree = &self.render_tree;
        let Some(mut node) = tree.get(id).filter(|node| !node.needs_layout()) else {
            return false;
        };
        let mut id = id;
        while let Some(parent_id) = tree.parent(id) {
            let Some(parent) = tree.get(parent_id) else {
                return false;
            };
            if !node.was_placed_by(parent_id, parent.layout_generation()) {
                return false;
            }
            (id, node) = (parent_id, parent);
        }
        self.root_id.map(crate::storage::ResolvedId::id) == Some(id)
    }

    fn take_draft(&mut self, id: RenderId, epoch: AttachmentEpoch) -> Option<DueDraft> {
        if !self.holds(id, epoch) {
            return None;
        }
        self.render_tree.get_mut(id)?.take_draft()
    }

    /// Gives a decided draft back to its node, or back to the caller where the node has left.
    fn settle_draft(
        &mut self,
        id: RenderId,
        epoch: AttachmentEpoch,
        draft: DueDraft,
        verdict: Verdict,
    ) -> Result<Option<Settled>, DueDraft> {
        if !self.holds(id, epoch) {
            return Err(draft);
        }
        match self.render_tree.get_mut(id) {
            Some(node) => Ok(node.settle_draft(draft, verdict)),
            None => Err(draft),
        }
    }
}
