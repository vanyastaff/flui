//! Application of invalidation accepted from any thread, the font-change replay and the
//! visual-update request to the host.

use flui_foundation::RenderId;
use flui_foundation::panic::{FailureClass, PanicRecovery, RecoveryScope};

use crate::RenderUpdateImpact;
use crate::layout::Sampling;
use crate::pipeline::handle::DirtyKind;
use crate::pipeline::local_invalidation::{RERUN, SAMPLE, bit, bits};

use super::PipelineOwner;

impl PipelineOwner {
    /// Sets the callback for when a visual update is needed.
    ///
    /// The callback asks the host for a frame and runs none itself. A mark made through a
    /// [`LocalRenderInvalidationHandle`](crate::pipeline::LocalRenderInvalidationHandle) while the wake
    /// of another such mark runs is drained by that frame, and asks for no other.
    pub fn set_on_need_visual_update<F>(&mut self, callback: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let outgoing = self.notifier.replace_need_visual_update(callback);
        let wake = self
            .local_dirty
            .has_pending()
            .then(|| self.notifier.visual_update());
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        if let Some(wake) = wake {
            wake.notify_with(&mut recovery.scope());
        }
        recovery.scope().retire(outgoing);
        recovery.finish();
    }

    /// Requests a visual update.
    ///
    /// Called by render objects when they need to be re-rendered.
    pub fn request_visual_update(&self) {
        self.notifier.visual_update().notify();
    }

    /// Binds a [`RenderInvalidationHandle`](crate::pipeline::RenderInvalidationHandle) to a
    /// live render object — the
    /// capability async producers (image decodes, arriving assets) use
    /// to repaint that node from any thread, with the platform woken on
    /// every request.
    ///
    /// `None` for a stale, foreign, or detached id. A handle remains bound to
    /// this exact attachment interval; detaching and reattaching the same
    /// `RenderId` mints a different interval and makes the old handle inert.
    pub fn render_invalidation_handle(
        &self,
        id: RenderId,
    ) -> Option<crate::pipeline::RenderInvalidationHandle> {
        let attachment_epoch = self.render_tree.get(id)?.attachment_epoch()?;
        Some(crate::pipeline::RenderInvalidationHandle::new(
            self.dirty_sender.clone(),
            id,
            attachment_epoch,
        ))
    }

    /// Return an owner-local capability for this node's current attachment.
    /// Pending marks coalesce independently of the bounded external channel.
    /// Detached, removed and foreign nodes have no capability.
    #[must_use]
    pub fn local_render_invalidation_handle(
        &self,
        id: RenderId,
    ) -> Option<crate::pipeline::LocalRenderInvalidationHandle> {
        self.render_tree.get(id)?.local_invalidation()
    }

    /// Drains the pending dirty-request channel into the scheduler's
    /// dirty sets.
    ///
    /// Called before a frame's first pass (`run_frame`); producers
    /// (background asset loaders, async work) write into the channel via
    /// a [`crate::pipeline::RenderInvalidationHandle`] and the owner observes them on
    /// the next frame. Non-blocking; processes every request
    /// available at the time of call and returns the count drained.
    ///
    /// Then applies a font collection change ([`Self::apply_font_change`]),
    /// the other invalidation that arrives from outside the frame.
    pub fn drain_pending_dirty(&mut self) -> usize {
        let mut recovery = PanicRecovery::new();
        let drained = self.drain_pending_dirty_with_recovery(&mut recovery.scope());
        recovery.finish();
        drained
    }

    /// Apply accepted invalidations under an enclosing owner's panic custody.
    /// Each mark and diagnostic is attempted independently so a failed callout
    /// cannot erase the accepted tail. Failures remain in `recovery`; this
    /// operation does not resume them.
    #[doc(hidden)]
    pub fn drain_pending_dirty_with_recovery(&mut self, recovery: &mut RecoveryScope<'_>) -> usize {
        let mut drained = 0;
        while let Ok(req) = self.dirty_rx.try_recv() {
            drained += 1;
            // Generation-validated replay through the SAME mark paths
            // local callers use: a stale id (the node died after the
            // producer captured its handle) falls out silently, the
            // layout mark walks to its relayout boundary and
            // keeps the queue⇒flag invariant, and every path carries
            // its own dedup. The request's depth is advisory — the live
            // node's depth is authoritative.
            if !self
                .render_tree
                .get(req.id)
                .is_some_and(|node| node.is_attached_for(req.attachment_epoch))
            {
                recovery.run_classified(FailureClass::Unknown, |_| {
                    tracing::trace!(?req, "drain_pending_dirty: stale attachment, dropped");
                });
                continue;
            }
            self.apply_pending_mark(req.id, req.kind, recovery);
        }
        let mut local = std::mem::take(&mut self.local_drained);
        self.local_dirty.drain_into(&mut local);
        let mut reruns = Vec::new();
        for queued in local.drain(..) {
            if !self
                .render_tree
                .get(queued.id)
                .is_some_and(|node| node.is_attached_for(queued.epoch))
            {
                continue;
            }
            let sampling = Sampling::before_layout();
            let marks = self.read_animations(queued.id, queued.marks, sampling, recovery);
            if marks & RERUN != 0 {
                reruns.push(queued.id);
            }
            for kind in [
                DirtyKind::Layout,
                DirtyKind::Paint,
                DirtyKind::Semantics,
                DirtyKind::CompositedLayerUpdate,
            ] {
                if marks & bit(kind) == 0 {
                    continue;
                }
                drained += 1;
                self.apply_pending_mark(queued.id, kind, recovery);
            }
        }
        self.local_drained = local;
        drained += self.apply_reruns(reruns, recovery);
        self.apply_font_change_with_recovery(recovery);
        drained
    }

    /// Marks the nodes that asked for another layout of themselves, none of which counts as asked from
    /// outside.
    fn apply_reruns(&mut self, nodes: Vec<RenderId>, recovery: &mut RecoveryScope<'_>) -> usize {
        let is_asked = self.scheduler.take_asked_from_outside();
        let count = nodes.len();
        for id in nodes {
            self.apply_pending_mark(id, DirtyKind::Layout, recovery);
        }
        self.scheduler.restore_asked_from_outside(is_asked);
        count
    }

    /// Takes the marks of `kinds` raised in the local dirty inbox by an earlier phase of this
    /// frame, so the phase that serves them does so now and not in the next frame. Marks of
    /// other kinds (such as `Layout`) stay queued for the next full drain, and so does an animation
    /// whose new value affects the layout, which is over.
    pub(super) fn drain_marks_of_this_frame(&mut self, kinds: &[DirtyKind]) {
        if !self.local_dirty.has_pending() {
            return;
        }
        let served = kinds.iter().fold(0, |served, &kind| served | bit(kind));
        let mut local = std::mem::take(&mut self.local_drained);
        self.local_dirty
            .drain_mask_into(served | SAMPLE, &mut local);
        if local.is_empty() {
            self.local_drained = local;
            return;
        }
        let mut recovery = PanicRecovery::new();
        {
            let mut scope = recovery.scope();
            for queued in local.drain(..) {
                if !self
                    .render_tree
                    .get(queued.id)
                    .is_some_and(|node| node.is_attached_for(queued.epoch))
                {
                    continue;
                }
                let sampling = Sampling::after_layout();
                let marks = self.read_animations(queued.id, queued.marks, sampling, &mut scope);
                let of_later_phases = marks & !served;
                if of_later_phases != 0 {
                    self.local_dirty
                        .retain(queued.id, queued.epoch, of_later_phases);
                }
                for &kind in kinds {
                    if marks & bit(kind) == 0 {
                        continue;
                    }
                    self.apply_pending_mark(queued.id, kind, &mut scope);
                }
            }
        }
        self.local_drained = local;
        recovery.finish();
    }

    /// Serves the [`SAMPLE`] mark of a drained node: reads its animations, and answers the other
    /// marks it was drained with, joined by those of the values that changed. [`SAMPLE`] is among
    /// them where a value waits for the next layout.
    fn read_animations(
        &mut self,
        id: RenderId,
        marks: u8,
        mut sampling: Sampling,
        recovery: &mut RecoveryScope<'_>,
    ) -> u8 {
        let asked = marks & !SAMPLE;
        if marks == asked {
            return asked;
        }
        let Some(node) = self.render_tree.get_mut(id) else {
            return asked;
        };
        let mut impact = RenderUpdateImpact::NONE;
        recovery.run_classified(FailureClass::Unknown, |_| {
            impact = node.sample_animations(&mut sampling);
        });
        let postponed = if sampling.has_postponed() { SAMPLE } else { 0 };
        recovery.run_classified(FailureClass::Unknown, |_| sampling.finish());
        asked | bits(impact) | postponed
    }

    fn apply_pending_mark(
        &mut self,
        id: RenderId,
        kind: DirtyKind,
        recovery: &mut RecoveryScope<'_>,
    ) {
        let mut needs_wake = false;
        // A failed numeric walk has not proved publication. The canonical
        // commit helpers enter no user code and return only after admission.
        recovery.run_classified(FailureClass::Unknown, |_| {
            needs_wake = match kind {
                DirtyKind::Layout => {
                    self.scheduler
                        .commit_needs_layout(&mut self.render_tree, id, &mut |visited| {
                            self.layout_poison.unpoison(visited);
                        })
                }
                DirtyKind::Paint => self.scheduler.commit_needs_paint(&self.render_tree, id),
                DirtyKind::Semantics => {
                    self.semantics_enabled()
                        && self.render_tree.get(id).is_some_and(|node| {
                            self.scheduler
                                .commit_node_needing_semantics(id, node.depth() as usize)
                        })
                }
                DirtyKind::CompositedLayerUpdate => self.commit_needs_composited_layer_update(id),
            };
        });
        if needs_wake {
            self.notifier.visual_update().notify_with(recovery);
        }
    }

    /// Lays out again, and repaints, every node that measured text since
    /// the font collection last changed, if it changed since this pipeline
    /// last looked. Returns whether it had changed.
    ///
    /// A face registered on the collection after text was laid out may
    /// change what that text measures to, and the node that measured it has
    /// no way to notice. The pipeline knows who measured: every loan of the
    /// text context records its node, so a render object that measures
    /// through its context needs no code of its own. The marks go through
    /// the ordinary [`Self::mark_needs_layout`] and [`Self::mark_needs_paint`]
    /// paths: a node removed since it measured is skipped, and the layout
    /// mark clears the cached intrinsics of the node and its ancestors and
    /// requests a visual update.
    ///
    /// While the context is lent (a drain run from inside a measurement) it
    /// does nothing and returns `false`: the change stays pending for the
    /// next drain. [`Self::drain_pending_dirty`] calls it, which both frame
    /// entries run first. Each call also forgets the removed nodes once they
    /// outnumber the live tree, so the record stays bounded in an app that
    /// never registers a font.
    pub fn apply_font_change(&mut self) -> bool {
        let mut recovery = PanicRecovery::new();
        let changed = self.apply_font_change_with_recovery(&mut recovery.scope());
        recovery.finish();
        changed
    }

    fn apply_font_change_with_recovery(&mut self, recovery: &mut RecoveryScope<'_>) -> bool {
        let render_tree = &self.render_tree;
        self.text_measurers
            .prune(render_tree.len(), |id| render_tree.get(id).is_some());
        let Some(generation) = self.text.fonts_generation() else {
            return false;
        };
        if generation == self.fonts_seen {
            return false;
        }
        self.fonts_seen = generation;
        let measured = self.text_measurers.take();
        // The generation and complete measured batch are admitted before this
        // diagnostic. Its delivery cannot cancel their independent marks.
        recovery.run_classified(FailureClass::Delivery, |_| {
            tracing::debug!(
                nodes = measured.len(),
                "the font collection changed; laying out the text measured on it again"
            );
        });
        for id in measured {
            if self.render_tree.get(id).is_some() {
                self.apply_pending_mark(id, DirtyKind::Layout, recovery);
                self.apply_pending_mark(id, DirtyKind::Paint, recovery);
            }
        }
        true
    }
}
