//! Owner-local invalidation, coalesced for one live render attachment.
//!
//! The marks a node's handle retains live in the inbox, one [`Attachment`]
//! per render-tree slot, so binding a handle to a new attachment asks the
//! heap for nothing unless the table must grow to a slot index it has not
//! reached yet. A handle names its attachment by node and epoch; it addresses
//! the slot only while the slot holds that attachment and admits marks, and
//! once the attachment is withdrawn or replaced it never does again.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use flui_foundation::{PagedVec, RenderId, SlotSet, generation::Generation};

use crate::RenderUpdateImpact;

use super::{
    handle::{AttachmentEpoch, DirtyKind, SendError},
    notifier::SharedNotifier,
};

/// The marks one attachment of a render-tree slot has retained.
#[derive(Clone, Copy)]
struct Attachment {
    /// The generation of the node that holds the slot; the slot is the
    /// entry's index.
    generation: Generation,
    epoch: AttachmentEpoch,
    /// Cleared when the attachment is withdrawn. A withdrawn attachment
    /// refuses marks for good: the slot's next bind writes another
    /// attachment, which only its own handles address.
    active: bool,
    /// Whether marks of the slot wait in the inbox for a drain.
    queued: bool,
    marks: u8,
}

// Sixteen bytes per render-tree slot ever bound: the table grows with the
// tree's slab, by doubling, and keeps no heap block per attachment.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<Option<Attachment>>() == 16);

impl Attachment {
    fn holds(&self, id: RenderId, epoch: AttachmentEpoch) -> bool {
        self.generation == id.generation() && self.epoch == epoch
    }
}

/// A pending attachment, as the owner drains it.
pub(crate) struct DrainedMarks {
    pub(crate) id: RenderId,
    pub(crate) epoch: AttachmentEpoch,
    pub(crate) marks: u8,
}

/// The mark of an animation the node listens to: what it changes is known once it is read.
pub(crate) const SAMPLE: u8 = 16;

/// The mark of a node that asks for another layout of itself. It counts how often it does so in a row,
/// with nothing else asking for a layout.
pub(crate) const RERUN: u8 = 32;

/// Every phase `impact` asks for.
pub(crate) fn bits(impact: RenderUpdateImpact) -> u8 {
    let mut marks = 0;
    for (needed, kind) in [
        (impact.needs_layout(), DirtyKind::Layout),
        (impact.needs_paint(), DirtyKind::Paint),
        (impact.needs_semantics_update(), DirtyKind::Semantics),
        (
            impact.needs_composited_layer_update(),
            DirtyKind::CompositedLayerUpdate,
        ),
    ] {
        if needed {
            marks |= bit(kind);
        }
    }
    marks
}

pub(crate) fn bit(kind: DirtyKind) -> u8 {
    match kind {
        DirtyKind::Layout => 1,
        DirtyKind::Paint => 2,
        DirtyKind::Semantics => 4,
        DirtyKind::CompositedLayerUpdate => 8,
    }
}

/// The nodes whose layout a frame driver has given a pass for already
/// ([`PipelineCell::note_layout_marks`](super::PipelineCell::note_layout_marks)).
///
/// A mark and an unread tick of an animation are noted apart: a tick that moved no layout does
/// not use up the pass of a mark made after it.
#[derive(Debug, Default)]
pub struct NotedLayouts {
    marked: SlotSet<RenderId>,
    ticked: SlotSet<RenderId>,
}

impl NotedLayouts {
    /// Forgets every node, once something was built that may give one a reason to ask again.
    pub fn clear(&mut self) {
        self.marked.clear();
        self.ticked.clear();
    }

    /// Notes what `marks` of `id` may lay out, and answers whether any of it is new.
    fn note(&mut self, id: RenderId, marks: u8) -> bool {
        let marked = marks & (bit(DirtyKind::Layout) | RERUN) != 0 && self.marked.insert(id);
        let ticked = marks & SAMPLE != 0 && self.ticked.insert(id);
        marked || ticked
    }
}

pub(crate) struct LocalDirtyInbox {
    /// One entry per render-tree slot index that has been bound, the
    /// attachment it holds now.
    attachments: RefCell<PagedVec<Option<Attachment>>>,
    /// The nodes whose attachment holds marks not yet drained, and the ids of `withdrawn` that no
    /// longer do: a drain skips them.
    pending: RefCell<Vec<RenderId>>,
    /// How many ids of `pending` were withdrawn since. A subtree of thousands of marked nodes may
    /// leave between two drains, and a search of the list for each would cost the square of their
    /// number.
    withdrawn: Cell<usize>,
    /// The attachments in which a layout left a draft since they were last
    /// taken, each once.
    drafts: RefCell<Vec<(RenderId, AttachmentEpoch)>>,
    notifier: SharedNotifier,
    /// Set while the owner paints. Paint must not change geometry, so a
    /// layout mark in that window is a bug in the render object that made it.
    painting: Cell<bool>,
    /// Set while a wake a mark asked for runs. The frame it asks for drains every mark made until it
    /// returns, so a mark the wake itself makes asks for none, and a source that changes at each
    /// wake does not recurse.
    waking: Cell<bool>,
    /// The first node that requested layout while `painting` was set.
    layout_during_paint: Cell<Option<RenderId>>,
}

/// Ends the wake of an inbox, whether it returned or unwound: the next mark after one that failed
/// asks again.
struct Waking<'a>(&'a Weak<LocalDirtyInbox>);

impl Drop for Waking<'_> {
    fn drop(&mut self) {
        if let Some(inbox) = self.0.upgrade() {
            inbox.waking.set(false);
        }
    }
}

impl LocalDirtyInbox {
    pub(crate) fn new(notifier: SharedNotifier) -> Rc<Self> {
        Rc::new(Self {
            attachments: RefCell::new(PagedVec::new()),
            pending: RefCell::new(Vec::new()),
            withdrawn: Cell::new(0),
            drafts: RefCell::new(Vec::new()),
            notifier,
            painting: Cell::new(false),
            waking: Cell::new(false),
            layout_during_paint: Cell::new(None),
        })
    }

    /// Opens `epoch` of `id` in the slot's entry and hands out its handle.
    /// Whatever the entry held before is replaced, so its handles refuse
    /// marks from here on. A replaced attachment still queued (its node left
    /// the tree without detaching) leaves its id in the pending list, where
    /// the drain skips it: the entry no longer holds that id's generation.
    pub(crate) fn bind(
        self: &Rc<Self>,
        id: RenderId,
        epoch: AttachmentEpoch,
    ) -> LocalRenderInvalidationHandle {
        let index = slot_index(id);
        let mut attachments = self.attachments.borrow_mut();
        while attachments.len() <= index {
            attachments.push(None);
        }
        attachments[index] = Some(Attachment {
            generation: id.generation(),
            epoch,
            active: true,
            queued: false,
            marks: 0,
        });
        drop(attachments);
        LocalRenderInvalidationHandle {
            inbox: Rc::downgrade(self),
            id,
            epoch,
        }
    }

    /// Takes the attachments in which a draft may wait.
    pub(crate) fn take_drafts(&self) -> Vec<(RenderId, AttachmentEpoch)> {
        self.drafts.take()
    }

    /// Puts back the attachments whose draft waits on, before those noted since.
    pub(crate) fn keep_drafts(&self, mut waiting: Vec<(RenderId, AttachmentEpoch)>) {
        let mut drafts = self.drafts.borrow_mut();
        waiting.append(&mut drafts);
        *drafts = waiting;
    }

    pub(crate) fn begin_paint(&self) {
        self.painting.set(true);
    }

    /// Leaves the paint window and returns the first node that requested
    /// layout inside it.
    pub(crate) fn end_paint(&self) -> Option<RenderId> {
        self.painting.set(false);
        self.layout_during_paint.take()
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending.borrow().len() > self.withdrawn.get()
    }

    /// Adds each node with a pending layout mark, or with an animation to read that may ask for a
    /// layout, to `noted`, and answers whether anything was new to it.
    pub(crate) fn note_layout_marks(&self, noted: &mut NotedLayouts) -> bool {
        let attachments = self.attachments.borrow();
        let mut any_new = false;
        for &id in self.pending.borrow().iter() {
            let marks = attachments
                .get(slot_index(id))
                .and_then(Option::as_ref)
                .filter(|attachment| attachment.generation == id.generation())
                .map_or(0, |attachment| attachment.marks);
            any_new |= noted.note(id, marks);
        }
        any_new
    }

    /// Takes only the mark bits in `mask` of every pending attachment into
    /// `drained`, leaving any other mark bits queued for the next full drain.
    pub(crate) fn drain_mask_into(&self, mask: u8, drained: &mut Vec<DrainedMarks>) {
        let mut pending = self.pending.borrow_mut();
        if pending.is_empty() {
            return;
        }
        self.withdrawn.set(0);
        let mut attachments = self.attachments.borrow_mut();
        pending.retain(|&id| {
            let Some(attachment) = attachments.get_mut(slot_index(id)).and_then(Option::as_mut)
            else {
                return false;
            };
            if attachment.generation != id.generation() || !attachment.queued {
                return false;
            }
            let matched = attachment.marks & mask;
            if matched != 0 {
                attachment.marks &= !mask;
                drained.push(DrainedMarks {
                    id,
                    epoch: attachment.epoch,
                    marks: matched,
                });
            }
            if attachment.marks == 0 {
                attachment.queued = false;
                false
            } else {
                true
            }
        });
    }

    /// Takes the marks of every pending attachment into `drained`, clearing
    /// them, and leaves the pending list empty with its capacity.
    pub(crate) fn drain_into(&self, drained: &mut Vec<DrainedMarks>) {
        let mut pending = self.pending.borrow_mut();
        self.withdrawn.set(0);
        let mut attachments = self.attachments.borrow_mut();
        drained.extend(pending.drain(..).filter_map(|id| {
            let attachment = attachments.get_mut(slot_index(id))?.as_mut()?;
            // An id whose slot was bound again since it was queued names an
            // attachment that is gone; the slot's present one may be queued
            // under its own id.
            if attachment.generation != id.generation() || !attachment.queued {
                return None;
            }
            attachment.queued = false;
            Some(DrainedMarks {
                id,
                epoch: attachment.epoch,
                marks: std::mem::replace(&mut attachment.marks, 0),
            })
        }));
    }

    /// Retains `marks` for `epoch` of `id`. Returns `false`, retaining
    /// nothing, when the slot no longer holds that attachment or it was
    /// withdrawn.
    pub(crate) fn retain(&self, id: RenderId, epoch: AttachmentEpoch, marks: u8) -> bool {
        let mut attachments = self.attachments.borrow_mut();
        let Some(attachment) = attachments
            .get_mut(slot_index(id))
            .and_then(Option::as_mut)
            .filter(|attachment| attachment.holds(id, epoch) && attachment.active)
        else {
            return false;
        };
        attachment.marks |= marks;
        let newly_queued = !std::mem::replace(&mut attachment.queued, true);
        drop(attachments);
        if newly_queued {
            self.pending.borrow_mut().push(id);
        }
        true
    }

    fn admits(&self, id: RenderId, epoch: AttachmentEpoch) -> bool {
        self.attachments
            .borrow()
            .get(slot_index(id))
            .and_then(Option::as_ref)
            .is_some_and(|attachment| attachment.holds(id, epoch) && attachment.active)
    }

    /// The epoch `id` is attached under, while it is.
    fn attached(&self, id: RenderId) -> Option<AttachmentEpoch> {
        let attachments = self.attachments.borrow();
        let attachment = attachments.get(slot_index(id))?.as_ref()?;
        (attachment.active && attachment.generation == id.generation()).then_some(attachment.epoch)
    }

    /// Withdraws `epoch` of `id`: its marks are dropped and its handles
    /// refuse marks for good.
    fn withdraw(&self, id: RenderId, epoch: AttachmentEpoch) {
        let mut attachments = self.attachments.borrow_mut();
        let Some(attachment) = attachments
            .get_mut(slot_index(id))
            .and_then(Option::as_mut)
            .filter(|attachment| attachment.holds(id, epoch))
        else {
            return;
        };
        attachment.active = false;
        attachment.marks = 0;
        let was_queued = std::mem::replace(&mut attachment.queued, false);
        if !was_queued {
            return;
        }
        // The id stays in the list until half of the list is such ids.
        let mut pending = self.pending.borrow_mut();
        let withdrawn = self.withdrawn.get() + 1;
        if 2 * withdrawn < pending.len() {
            self.withdrawn.set(withdrawn);
            return;
        }
        self.withdrawn.set(0);
        pending.retain(|&id| {
            attachments
                .get(slot_index(id))
                .and_then(Option::as_ref)
                .is_some_and(|attachment| {
                    attachment.generation == id.generation() && attachment.queued
                })
        });
    }
}

fn slot_index(id: RenderId) -> usize {
    usize::try_from(id.index()).expect("BUG: a render-tree slot index fits in usize")
}

/// An owner-local invalidation capability for one render-node attachment.
///
/// UI subscriptions commit marks before waking the frame driver. Repeated marks
/// coalesce by phase; they remain pending until the owner drains them, even when
/// no further animation sample arrives. Detach withdraws the capability before
/// invoking user cleanup. This handle cannot cross threads; external producers
/// use [`super::RenderInvalidationHandle`] and its bounded channel instead.
#[derive(Clone)]
pub struct LocalRenderInvalidationHandle {
    inbox: Weak<LocalDirtyInbox>,
    id: RenderId,
    epoch: AttachmentEpoch,
}

/// The node of a [`LocalRenderInvalidationHandle`] and its owner, without the attachment.
///
/// An object keeps it in place of the handle where a page holds the object by the thousand and few
/// of them ever listen to anything: it is a third smaller.
#[derive(Clone)]
pub struct LocalRenderNode {
    inbox: Weak<LocalDirtyInbox>,
    id: RenderId,
}

impl LocalRenderNode {
    /// The node.
    #[must_use]
    pub fn id(&self) -> RenderId {
        self.id
    }

    /// The handle of the node's present attachment; `None` while it is detached and once its owner is
    /// gone.
    #[must_use]
    pub fn handle(&self) -> Option<LocalRenderInvalidationHandle> {
        let epoch = self.inbox.upgrade()?.attached(self.id)?;
        Some(LocalRenderInvalidationHandle {
            inbox: Weak::clone(&self.inbox),
            id: self.id,
            epoch,
        })
    }
}

impl std::fmt::Debug for LocalRenderNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LocalRenderNode").field(&self.id).finish()
    }
}

impl std::fmt::Debug for LocalRenderInvalidationHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let active = self
            .inbox
            .upgrade()
            .is_some_and(|inbox| inbox.admits(self.id, self.epoch));
        f.debug_struct("LocalRenderInvalidationHandle")
            .field("id", &self.id)
            .field("active", &active)
            .finish_non_exhaustive()
    }
}

impl LocalRenderInvalidationHandle {
    /// The node this capability addresses during its attachment interval.
    #[must_use]
    pub fn id(&self) -> RenderId {
        self.id
    }

    /// The node without the attachment.
    #[must_use]
    pub fn node(&self) -> LocalRenderNode {
        LocalRenderNode {
            inbox: Weak::clone(&self.inbox),
            id: self.id,
        }
    }

    /// The attachment interval this capability addresses.
    pub(crate) fn epoch(&self) -> AttachmentEpoch {
        self.epoch
    }

    fn mark(&self, kind: DirtyKind) -> Result<(), SendError> {
        self.retain(bit(kind))
    }

    fn retain(&self, marks: u8) -> Result<(), SendError> {
        let Some(inbox) = self.inbox.upgrade() else {
            return Err(SendError::OwnerGone);
        };
        if !inbox.retain(self.id, self.epoch, marks) {
            return Err(SendError::OwnerGone);
        }
        // Reported only for a mark the attachment accepted. A subscriber the
        // event reaches may detach this node, which withdraws the mark with it.
        if marks & bit(DirtyKind::Layout) != 0
            && inbox.painting.get()
            && inbox.layout_during_paint.get().is_none()
        {
            inbox.layout_during_paint.set(Some(self.id));
            tracing::error!(
                id = self.id.as_u64(),
                "a render object requested layout during paint; the mark applies next frame"
            );
        }
        // Retry a missing or failed wake even if this phase was already queued.
        // No queue borrow, notifier guard or strong inbox reference survives
        // the callback: releasing the owner there must revoke every peer.
        if inbox.waking.replace(true) {
            return Ok(());
        }
        let _awake = Waking(&self.inbox);
        let wake = inbox.notifier.visual_update();
        drop(inbox);
        wake.notify();
        Ok(())
    }

    /// Commit every phase of an update together before invoking the frame wake.
    ///
    /// `Ok` says that the marks are kept until they are drained. Made while another mark wakes the host,
    /// they ride the frame that one asks for; if that wake panics, the next mark of any node asks again.
    ///
    /// # Errors
    /// Returns [`SendError::OwnerGone`] after detach or owner release.
    pub fn request_update(&self, impact: RenderUpdateImpact) -> Result<(), SendError> {
        let marks = bits(impact);
        if marks == 0 {
            return Ok(());
        }
        self.retain(marks)
    }

    /// Asks the next drain to read the animations of the node, and requests a frame.
    pub(crate) fn request_sample(&self) -> Result<(), SendError> {
        self.retain(SAMPLE)
    }

    /// Asks for a layout on behalf of the node itself, and requests a frame.
    pub(crate) fn request_rerun(&self) -> Result<(), SendError> {
        self.retain(RERUN)
    }

    /// Tells the owner that a layout left a draft in the node. The frame that lays it out takes it
    /// up, so nothing is woken.
    pub(crate) fn note_draft(&self) {
        if let Some(inbox) = self.inbox.upgrade() {
            inbox.drafts.borrow_mut().push((self.id, self.epoch));
        }
    }

    pub(crate) fn withdraw(&self) {
        if let Some(inbox) = self.inbox.upgrade() {
            inbox.withdraw(self.id, self.epoch);
        }
    }

    /// Retain a layout mark and request a frame.
    ///
    /// # Errors
    /// Returns [`SendError::OwnerGone`] after detach or owner release.
    pub fn mark_needs_layout(&self) -> Result<(), SendError> {
        self.mark(DirtyKind::Layout)
    }

    /// Retain a paint mark and request a frame.
    ///
    /// # Errors
    /// Returns [`SendError::OwnerGone`] after detach or owner release.
    pub fn mark_needs_paint(&self) -> Result<(), SendError> {
        self.mark(DirtyKind::Paint)
    }

    /// Retain an effect-layer update and request a frame.
    ///
    /// # Errors
    /// Returns [`SendError::OwnerGone`] after detach or owner release.
    pub fn mark_needs_composited_layer_update(&self) -> Result<(), SendError> {
        self.mark(DirtyKind::CompositedLayerUpdate)
    }

    /// Retain a semantics mark and request a frame.
    ///
    /// # Errors
    /// Returns [`SendError::OwnerGone`] after detach or owner release.
    pub fn mark_needs_semantics(&self) -> Result<(), SendError> {
        self.mark(DirtyKind::Semantics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nodes a full drain finds marked.
    fn drained(inbox: &LocalDirtyInbox) -> Vec<RenderId> {
        let mut drained = Vec::new();
        inbox.drain_into(&mut drained);
        drained.iter().map(|marks| marks.id).collect()
    }

    /// Nodes that leave with their marks undrained take the marks with them: the inbox asks for no
    /// frame once none is left, delivers those that stayed once each, and keeps no list of the gone.
    #[test]
    fn a_crowd_that_leaves_with_its_marks_leaves_nothing_to_drain() {
        const NODES: usize = 1_000;
        let inbox = LocalDirtyInbox::new(SharedNotifier::default());
        let handles: Vec<_> = (1..=NODES)
            .map(|raw| inbox.bind(RenderId::new(raw), AttachmentEpoch::FIRST))
            .collect();
        for handle in &handles {
            handle.mark_needs_paint().expect("an attached node");
        }

        let (stays, leaves) = handles.split_at(100);
        for (gone, handle) in leaves.iter().enumerate() {
            handle.withdraw();
            let left = NODES - gone - 1;
            let listed = inbox.pending.borrow().len();
            assert!(
                listed <= 2 * left,
                "{listed} ids are listed for {left} marked"
            );
        }
        assert!(inbox.has_pending());
        // A node back under a new epoch is found by its new mark alone.
        let back = leaves[0].id;
        let again = inbox.bind(back, AttachmentEpoch::FIRST.next());
        again.mark_needs_paint().expect("an attached node");
        let mut found = drained(&inbox);
        found.sort_unstable();
        let mut expected: Vec<_> = stays.iter().map(|handle| handle.id).collect();
        expected.push(back);
        expected.sort_unstable();
        assert_eq!(found, expected);

        for handle in stays {
            handle.mark_needs_paint().expect("an attached node");
        }
        for (gone, handle) in stays.iter().enumerate() {
            assert!(
                inbox.has_pending(),
                "{} are marked still",
                stays.len() - gone
            );
            handle.withdraw();
        }
        assert!(!inbox.has_pending());
        assert_eq!(drained(&inbox), [] as [RenderId; 0]);
    }
}
