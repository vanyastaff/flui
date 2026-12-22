//! The scroll offset a viewport holds and the relayout subscription it keeps
//! on it while it is attached: the same for every viewport, whatever it lays
//! out.

use std::{cell::Cell, rc::Rc};

use flui_foundation::panic::FirstPanic;
use flui_rendering::{
    RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle, view::ViewportOffset,
};

/// A registered [`ViewportOffset`] listener [`Rc`], wrapped so the viewports'
/// `#[derive(Debug)]` doesn't need a hand-written `Debug` impl for a value that
/// is fundamentally an opaque closure: `Debug` just reports that a listener is
/// registered, not what it does.
struct OffsetListener<O> {
    callback: Rc<dyn Fn()>,
    active: Rc<Cell<bool>>,
    cancel: fn(&O, &Rc<dyn Fn()>),
}

impl<O> std::fmt::Debug for OffsetListener<O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OffsetListener(..)")
    }
}

/// Builds the render-side [`ViewportOffset`] listener that
/// [`SubscribedOffset::attach`] (and any later [`SubscribedOffset::replace`]
/// re-registration) installs: a self-mark that requests a re-layout of the node
/// bound to `handle` whenever the offset's `pixels` changes out-of-band: a
/// write of its `ScrollOffsetWriter` (a gesture, a `ScrollController::jump_to`),
/// or the post-frame content-dimension flush.
///
/// `apply_viewport_dimension`/`apply_content_dimensions`/`correct_by` never
/// notify synchronously, by `ViewportOffset`'s own contract (see the
/// `scroll_position` module docs), so this listener can only ever fire from
/// OUTSIDE `perform_layout`; there is no synchronous mark-during-layout
/// re-entrancy to guard against here.
fn offset_relayout_listener(
    handle: LocalRenderInvalidationHandle,
    active: Rc<Cell<bool>>,
) -> Rc<dyn Fn()> {
    Rc::new(move || {
        // Local admission is independent of external channel capacity.
        // A withdrawn attachment has no remaining viewport work to deliver.
        if active.get() {
            let _ = handle.mark_needs_layout();
        }
    })
}

/// Removes `*listener` (if any) from `offset`, via the trait's ptr-eq removal
/// contract, using the callback that was registered. The cancellation function
/// is installed when the offset's trait is known, so owner Drop needs no extra
/// public bound or second owner of the offset.
fn unregister_offset_listener<O>(
    offset: &O,
    listener: &mut Option<OffsetListener<O>>,
    failure: &mut FirstPanic,
) {
    if let Some(listener) = listener.take() {
        listener.active.set(false);
        failure.contain(|| (listener.cancel)(offset, &listener.callback));
        failure.retire(listener);
    }
}

/// Registers a fresh [`offset_relayout_listener`] on `offset`, bound to
/// `handle`.
fn register_offset_listener<O: ViewportOffset>(
    offset: &O,
    handle: LocalRenderInvalidationHandle,
    failure: &mut FirstPanic,
) -> Option<OffsetListener<O>> {
    let active = Rc::new(Cell::new(true));
    let callback = offset_relayout_listener(handle, active.clone());
    let registered = failure.contain(|| offset.add_listener(callback.clone()));
    if registered.is_some() {
        Some(OffsetListener {
            callback,
            active,
            cancel: |offset, callback| offset.remove_listener(callback),
        })
    } else {
        active.set(false);
        // Pointer identity is already a cancellation capability even when
        // admission panics before acknowledging whether it installed it.
        failure.contain(|| offset.remove_listener(&callback));
        failure.retire(callback);
        None
    }
}

/// A viewport's offset and its relayout subscription.
///
/// The subscription lives from [`attach`](Self::attach) to
/// [`detach`](Self::detach), moves with the offset when the offset is
/// [replaced](Self::replace), and is cancelled by `Drop`, so a viewport
/// releases its offset callback with its render owner (flui-objects
/// `ARCHITECTURE.md`, "Animation and viewport subscriptions end with their
/// render owner").
#[derive(Debug)]
pub(super) struct SubscribedOffset<O> {
    pub(super) offset: O,
    /// The invalidation handle the node was bound to in [`attach`](Self::attach),
    /// `None` before attach and after [`detach`](Self::detach).
    /// [`replace`](Self::replace) clones it to subscribe to a swapped-in
    /// offset while the node is live in a pipeline.
    handle: Option<LocalRenderInvalidationHandle>,
    /// The listener registered on `offset`, retained so it is removed as the
    /// SAME `Rc` through [`ViewportOffset::remove_listener`]'s ptr-eq contract.
    listener: Option<OffsetListener<O>>,
}

impl<O> SubscribedOffset<O> {
    /// `offset` with no subscription yet.
    pub(super) const fn new(offset: O) -> Self {
        Self {
            offset,
            handle: None,
            listener: None,
        }
    }

    /// Unbinds the node and cancels its offset subscription.
    pub(super) fn detach(&mut self) {
        self.handle = None;
        let mut failure = FirstPanic::new();
        unregister_offset_listener(&self.offset, &mut self.listener, &mut failure);
        failure.resume();
    }
}

impl<O: ViewportOffset + 'static> SubscribedOffset<O> {
    /// Replaces the offset, moving the relayout subscription to it when the
    /// node is attached: the new offset is committed first, then the outgoing
    /// callback is revoked and cancelled, a fresh one is registered on the new
    /// offset even if cancellation failed, and the outgoing offset is retired,
    /// each under one [`FirstPanic`]. After a failure the node is still marked
    /// for layout before the first failure resumes.
    pub(super) fn replace(&mut self, offset: O) -> RenderUpdateImpact {
        let outgoing = std::mem::replace(&mut self.offset, offset);
        let mut listener = self.listener.take();
        let mut failure = FirstPanic::new();
        unregister_offset_listener(&outgoing, &mut listener, &mut failure);
        if let Some(handle) = self.handle.clone() {
            self.listener = register_offset_listener(&self.offset, handle, &mut failure);
        }
        failure.retire(outgoing);
        if failure.is_held()
            && let Some(handle) = &self.handle
        {
            failure.contain(|| {
                let _ = handle.mark_needs_layout();
            });
        }
        failure.resume();
        RenderUpdateImpact::LAYOUT
    }

    /// Binds the node to `handle` and subscribes to the offset, after
    /// dropping any earlier subscription. See [`offset_relayout_listener`] for
    /// what fires the mark and why it can never re-enter `perform_layout`.
    pub(super) fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.detach();
        self.handle = Some(handle.clone());
        let mut failure = FirstPanic::new();
        self.listener = register_offset_listener(&self.offset, handle, &mut failure);
        failure.resume();
    }
}

impl<O> Drop for SubscribedOffset<O> {
    fn drop(&mut self) {
        self.handle = None;
        let mut failure = FirstPanic::new();
        unregister_offset_listener(&self.offset, &mut self.listener, &mut failure);
        failure.resume();
    }
}
