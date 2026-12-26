//! Per-child containment: undo a fresh mount / `GlobalKey` retake / update
//! that a user lifecycle-hook panic interrupted, and substitute the
//! registered `ErrorView` in its place.
//!
//! [`ChildHookPanic`] is the typed-error handoff between the fallible cores
//! in the `element_tree` module (`ElementTree::try_insert_with_provisional_order`,
//! `ElementTree::try_update`, and the two `GlobalKey` retakes) and the two
//! substituting primitives defined here —
//! [`ElementTree::mount_or_substitute`] / [`ElementTree::update_or_substitute`].
//! Neither `ChildHookPanic` nor its containment window ever crosses this
//! crate's boundary: the two primitives consume it, and the infallible
//! public `ElementTree::insert` / `update` resume the unwind from its payload
//! instead — unchanged behavior for every caller that does not opt into
//! substitution.

use std::any::TypeId;

use flui_foundation::ElementId;
use flui_foundation::panic::{CaughtPanic, FirstPanic, payload_text};

use crate::owner::{LifecycleHook, RecoveredAt, RecoveredPanic, StagedRecoveredPanic};
use crate::view::{ErrorView, FailureSubstitute, NoErrorViewAbove, View, recovery_view_for};

use super::element_tree::{ElementNode, ElementTree, InsertedChild};
use super::{ChildPlace, ProvisionalOrder, SubtreeRemoval};

/// A lifecycle-hook panic caught inside a per-child containment window —
/// the typed-error half of [`ElementTree::mount_or_substitute`] /
/// [`ElementTree::update_or_substitute`]'s undo-then-substitute machinery.
///
/// # The region a containment window covers
///
/// A fresh mount's window runs from `View::create_element()`, which is user
/// code, through the end of `mount`. `ViewState::init_state` and
/// `RenderView::create_render_object` are not inside this window: they run in
/// the first build of the element, which has a seam of its own
/// (`BuildOwner::replace_failed_lifecycle_element`). A `GlobalKey` retake's
/// window is split in
/// two: `activate_subtree` alone, then (separately) the retake's own
/// `update`. Everything ELSE (the debug-only eager duplicate-`GlobalKey`
/// rejection, the retake preflight, `recompute_subtree_ancestry` before
/// `activate_subtree`, and between a retake's two windows
/// `reset_ancestor_parent_data`,
/// `synchronize_destination_render_children_for_relocation`,
/// `mark_render_reorder_needed_for`, and `attach_render_relocation`) is
/// framework code, not user code, and propagates. This is a permanent boundary
/// invariant: the eager duplicate-`GlobalKey` rejection panics outside
/// every window and is never swallowed by a containment catch.
///
/// Inside a window or outside, a failed insert takes back what it put in the
/// tree before its panic goes on (`ElementTree::withdraw_insert`), so whoever
/// catches it has nothing to undo.
pub(crate) struct ChildHookPanic {
    /// The element the failed insert put in the tree and took out again: the
    /// post-mortem identity of the record. `None` when `View::create_element()`
    /// panicked, before there was one, and for a panic of
    /// `ElementTree::update`'s window, whose caller names the live element.
    pub(crate) withdrawn: Option<ElementId>,
    /// Which lifecycle hook was running when the panic happened.
    pub(crate) hook: LifecycleHook,
    /// Exact behavior-attributed diagnostic staged by the innermost catch.
    ///
    /// The immediate `activate_subtree` catch consumes the owner's transient
    /// handoff and carries the owned token here. It is published only after
    /// substitute mount succeeds; any earlier unwind drops it automatically.
    pub(crate) staged: Option<StagedRecoveredPanic>,
    /// The caught panic, unconverted: the primitive builds the
    /// `FrameworkError`/`RecoveredPanic` from it exactly once.
    pub(crate) payload: CaughtPanic,
}

impl ChildHookPanic {
    /// Go on with the caught panic, for a caller that puts nothing in the
    /// place of the element.
    pub(super) fn resume(self) -> ! {
        self.payload.raise()
    }
}

/// Run one containment window: its value, or the payload of the panic that
/// interrupted it, for the [`ChildHookPanic`] the window reports.
pub(super) fn contain_window<R>(window: impl FnOnce() -> R) -> Result<R, CaughtPanic> {
    let mut caught = FirstPanic::new();
    let finished = caught.contain(window);
    finished.ok_or_else(move || {
        caught
            .into_caught()
            .expect("BUG: a window that returned nothing holds its panic")
    })
}

/// Run the cleanup that follows a failure. The failure stays the first one: a
/// panic of `cleanup`, which runs destructors of the application, is logged and
/// destroyed.
#[cold]
pub(crate) fn contain_cleanup(cleanup: impl FnOnce()) {
    let mut second = FirstPanic::new();
    if second.contain(cleanup).is_none() {
        let message = second.held().and_then(payload_text).map(str::to_owned);
        drop(second);
        // A subscriber is the application's code too.
        FirstPanic::new().contain(|| {
            tracing::error!(
                panic = message.as_deref().unwrap_or("not a string"),
                "a destructor panicked while a failed element was taken out of the tree"
            );
        });
    }
}

impl ElementTree {
    /// The error view that `id` is or stands below, in the place of a child
    /// that failed: the [`FailureSubstitute`] around an application's, or the
    /// framework's own [`ErrorView`], which has nothing below it.
    #[cold]
    pub(crate) fn failure_substitute_over(&self, id: ElementId) -> Option<ElementId> {
        let shows = |id: ElementId, view: TypeId| {
            // An element that is being built is out of its slot, and neither
            // view fails in its own build.
            self.get(id)
                .and_then(ElementNode::element_opt)
                .is_some_and(|element| element.view_type_id() == view)
        };
        std::iter::successors(Some(id), |&id| self.get(id)?.parent())
            .find(|&id| shows(id, TypeId::of::<FailureSubstitute>()))
            .or_else(|| shows(id, TypeId::of::<ErrorView>()).then_some(id))
    }

    /// Mount `view` under `parent` at `at`, substituting the registered
    /// `ErrorView` when a user lifecycle hook inside the containment window
    /// panics (see [`ChildHookPanic`]).
    ///
    /// On success this behaves exactly like [`insert`](Self::insert). On a
    /// caught panic the insert has taken its element out again; this mounts
    /// the substitute unbounded at the same place through
    /// the same insert path, then records at most one [`RecoveredPanic`]
    /// through `owner`. A staged exact behavior record is committed only after
    /// the substitute mounts; otherwise this window creates its own coarser
    /// record after that same commit. A panicking
    /// substitute factory is deliberately left to propagate, naming a
    /// broken factory instead of hiding it.
    ///
    /// Below an error view there is no substitute: the panic goes on, to the
    /// caller that takes the whole error view out of the tree
    /// (`BuildOwner::withdraw_error_view`).
    ///
    /// The pushed record's subject is a post-mortem identity: by the time
    /// a later drain reads it, the element it names has already been
    /// discarded or removed. For a panic before any element existed
    /// (`create_element` itself), the substitute mounted here is the only
    /// live handle a consumer can look at, and the record names it
    /// instead.
    ///
    /// Never writes `parent`'s `child_ids` — same contract as
    /// [`insert`](Self::insert); its caller owns the child collection.
    ///
    /// `context` becomes the `FrameworkError`/`RecoveredPanic` breadcrumb
    /// (e.g. `"mounting lazy sliver child 3"`) — never user data.
    #[must_use = "a substitute mount re-points whatever id the caller was tracking"]
    pub(crate) fn mount_or_substitute(
        &mut self,
        view: &crate::BoxedView,
        parent: ElementId,
        at: ChildPlace,
        owner: &mut crate::ElementOwner<'_>,
        order: ProvisionalOrder<'_>,
        context: impl Into<String>,
    ) -> InsertedChild {
        match self.try_insert_with_provisional_order(view, parent, at, owner, order) {
            Ok(inserted) => inserted,
            Err(panic) => {
                let Some(place) = NoErrorViewAbove::over(self, parent) else {
                    panic.resume()
                };
                let ChildHookPanic {
                    withdrawn,
                    hook,
                    staged,
                    payload,
                } = panic;
                // Build the FrameworkError ONCE: it renders the substitute
                // view below, and — when this window turns out to be the
                // one staging the panic — is reused for the committed
                // record too (`RecoveredPanic::with_error`), never
                // re-derived from the payload a second time.
                let error = crate::view::FrameworkError::from_panic(payload.payload(), context);
                let substitute_view =
                    recovery_view_for(&error, owner.capabilities.error_view_builder, place);
                // Deliberately unbounded: if the registered error-view
                // factory panics on mount too, there is nothing left to
                // substitute, and the crash names a broken factory instead
                // of hiding it.
                let substitute = self
                    .try_insert_with_provisional_order(&substitute_view, parent, at, owner, order)
                    .unwrap_or_else(|substitute_panic| substitute_panic.resume());

                // An inner seam (e.g. `StatefulBehavior::on_activate`)
                // staged this exact panic under its own accurate identity
                // and re-raised it. Commit that token only now that the
                // undo-and-substitute transaction succeeded.
                if let Some(staged) = staged {
                    owner.commit_staged_lifecycle_panic(staged);
                } else {
                    let panic = RecoveredPanic::with_error(
                        RecoveredAt::Substituted {
                            element: withdrawn,
                            substitute: substitute.id(),
                            parent,
                            slot: at.tree_slot(),
                            lazy_slot: at.lazy_slot(),
                        },
                        view.view_type_id(),
                        hook,
                        payload.payload(),
                        payload.location(),
                        error,
                    )
                    .with_site(view.creation_site());
                    owner.push_recovered_panic(panic);
                }
                // Dropping a caught panic destroys its payload under containment.
                drop(payload);
                substitute
            }
        }
    }

    /// Update the element at `id` with `view`, substituting the registered
    /// `ErrorView` at the resident's parent and `at` when the update's
    /// containment window (`try_update`) catches a panic (see
    /// [`ChildHookPanic`]).
    ///
    /// Returns `id` unchanged on success, or the substitute's id when it had
    /// to recover — the caller re-points whatever tracked `id` at the return
    /// value.
    ///
    /// On a caught panic the element is removed outright via
    /// [`remove_subtree`](Self::remove_subtree) under [`SubtreeRemoval::Finalize`]
    /// rather than kept: a half-applied `update_render_object` can leave the
    /// render object carrying part of a new configuration that nothing
    /// marked dirty, so a silently stale subtree is the one outcome worse
    /// than a visible error. At most one [`RecoveredPanic`] is published
    /// through `owner`: an owned staged token is committed only after the
    /// substitute mounts, otherwise this seam constructs the one coarser
    /// record after that same commit. `context` becomes its `FrameworkError`
    /// breadcrumb.
    ///
    /// Below an error view the panic goes on and the element stays, for the
    /// caller that takes the whole error view out of the tree, as in
    /// [`mount_or_substitute`](Self::mount_or_substitute).
    #[must_use = "a substitute mount re-points whatever id the caller was tracking"]
    #[inline]
    pub(crate) fn update_or_substitute(
        &mut self,
        id: ElementId,
        view: &dyn View,
        at: ChildPlace,
        owner: &mut crate::ElementOwner<'_>,
        context: impl Into<String>,
    ) -> ElementId {
        let Err(panic) = self.try_update(id, view, owner) else {
            return id;
        };
        self.recover_update_panic(id, view, at, owner, context, panic)
    }

    #[cold]
    #[inline(never)]
    fn recover_update_panic(
        &mut self,
        id: ElementId,
        view: &dyn View,
        at: ChildPlace,
        owner: &mut crate::ElementOwner<'_>,
        context: impl Into<String>,
        panic: ChildHookPanic,
    ) -> ElementId {
        let Some(place) = NoErrorViewAbove::over(self, id) else {
            panic.resume()
        };
        let ChildHookPanic {
            hook,
            mut staged,
            payload,
            ..
        } = panic;
        if let Some(staged) = staged.as_mut() {
            staged.locate_in(self);
        }
        // Read the parent BEFORE `remove_subtree` wipes the node —
        // there is nowhere else left to ask once it is gone. The
        // caller supplies the authoritative target slot because a
        // dense phase-4 or phase-5a update can move an old resident
        // before the final slot is stamped onto the node.
        let parent = self
            .get(id)
            .map(super::element_tree::ElementNode::parent)
            .expect("BUG: a node try_update just touched must still resolve before removal");
        let parent = parent.expect(
            "BUG: update_or_substitute's target must be a parented child; the root \
             never calls this primitive",
        );

        contain_cleanup(|| self.remove_subtree(id, owner, SubtreeRemoval::Finalize));

        let error = crate::view::FrameworkError::from_panic(payload.payload(), context);
        let substitute_view =
            recovery_view_for(&error, owner.capabilities.error_view_builder, place);
        let substitute_id = self
            .try_insert_with_provisional_order(
                &substitute_view,
                parent,
                at,
                owner,
                ProvisionalOrder::NONE,
            )
            .unwrap_or_else(|substitute_panic| substitute_panic.resume())
            .id();

        if let Some(staged) = staged {
            owner.commit_staged_lifecycle_panic(staged);
        } else {
            let panic = RecoveredPanic::with_error(
                RecoveredAt::Substituted {
                    element: Some(id),
                    substitute: substitute_id,
                    parent,
                    slot: at.tree_slot(),
                    lazy_slot: at.lazy_slot(),
                },
                view.view_type_id(),
                hook,
                payload.payload(),
                payload.location(),
                error,
            )
            .with_site(view.creation_site());
            owner.push_recovered_panic(panic);
        }
        // Dropping a caught panic destroys its payload under containment.
        drop(payload);
        substitute_id
    }
}
