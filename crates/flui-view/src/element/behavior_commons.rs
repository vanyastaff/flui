//! Shared helpers for [`ElementBehavior`](super::behavior::ElementBehavior)
//! impls.
//!
//! Free functions extracted from the per-behavior `perform_build` /
//! `on_mount` / `on_unmount` / `on_update` bodies so each impl carries
//! only its behavior-specific path.
//!
//! ## Design (locked)
//!
//! These are **free functions**, not inherent methods on
//! `Element<V, A, B>` and not blanket-trait helpers. Rationale:
//!
//! - Inherent methods would inflate `Element<V, A, B>`'s impl block with
//!   helpers that touch only `ElementCore<V, A>` — generic explosion
//!   across three parameters when two suffice.
//! - A blanket impl on `ElementBehavior` would conflict with the
//!   per-behavior overrides we need to keep (mounting a `RenderObject`,
//!   subscribing to a `Listenable`, etc.).
//!
//! Per *Rust for Rustaceans* §"Composition and Helpers" and the crate's
//! rule of no `dyn` by default, free functions taking the minimal
//! slice of state composes cleanly with the existing trait surface.
//!
//! ## Recovery ownership
//!
//! Build recovery classifies the original panic before retaining its opaque
//! payload. Factories keep their own failure authority, and diagnostic failure
//! cannot discard a successful recovery view or its attributed record. Public
//! integration rows exercise these boundaries through actual element builds.

use std::any::TypeId;

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;

use super::{
    arity::ElementArity,
    generic::{CoreState, ElementCore},
};
use crate::{
    owner::{LifecycleHook, RecoveredAt, RecoveredPanic},
    view::{BoxedView, FrameworkError, IntoView, NoErrorViewAbove, recovery_view_for},
};

// ============================================================================
// perform_build helpers
// ============================================================================
/// Guard for a behavior's `perform_build`. Returns `true` if the build
/// body should proceed, `false` if the early-return path was taken.
///
/// Emits the standard `skipped` / `starting` traces shared by every
/// behavior so each impl no longer needs to repeat the trace strings.
///
/// `behavior_name` should be a stable type tag (e.g. `"StatelessBehavior"`)
/// — used solely for tracing.
pub(crate) fn should_build_with_trace<V, A>(
    core: &ElementCore<V, A>,
    behavior_name: &'static str,
) -> bool
where
    V: Clone + 'static,
    A: ElementArity,
{
    should_build_traced(core.state(), behavior_name)
}

fn should_build_traced(state: &CoreState, behavior_name: &'static str) -> bool {
    if state.is_dirty() && state.lifecycle.can_build() {
        tracing::debug!("{}::perform_build starting", behavior_name);
        true
    } else {
        tracing::trace!("{}::perform_build skipped", behavior_name);
        false
    }
}

/// Stamp `render_id`'s node with `SliverMultiBoxAdaptorParentData { index }`
/// so its lazy-sliver parent can map `logical -> dense slot` from parent
/// data alone.
///
/// Two callers, one invariant ("every direct render child of a sparse
/// sliver host carries its logical index"): `render_custody::create`
/// stamps a render object as it attaches, however deep below the sparse
/// child it sits; `SparseChildren::ensure` stamps the first render
/// descendants of a subtree that arrived by GlobalKey relocation, whose
/// render objects exist already.
///
/// A node that already carries `SliverMultiBoxAdaptorParentData` — a
/// relocated child that was laid out under its previous host — has only its
/// `index` rewritten: `layout_offset` is the sliver's own state, and replacing
/// the box would reset it until the next layout recomputed it. A fresh node
/// (no parent data) or one carrying another type gets a new box.
///
/// Keep-alive is deliberately absent from this: a hold lives on the element
/// side, keyed by element identity, so relocation carries it with no help from
/// the stamp (ADR-0056).
pub(crate) fn stamp_sliver_slot(
    owner: &mut flui_rendering::pipeline::PipelineOwner,
    render_id: flui_foundation::RenderId,
    slot: flui_rendering::parent_data::SliverSlot,
) {
    use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
    // The sliver reads the stamp at its next layout; the stamp itself
    // reports no impact, so it marks nothing.
    let _ = owner.update_parent_data(render_id, |parent_data| {
        // Both halves, always together. Writing only the logical index on the
        // update path would leave a stale semantic position beside a fresh
        // logical one, which is the exact drift `SliverSlot` exists to make
        // impossible.
        if let Some(existing) = parent_data.downcast_mut::<SliverMultiBoxAdaptorParentData>() {
            existing.index = slot.logical;
            existing.semantic_index = slot.semantic;
        } else {
            parent_data.set(Box::new(
                SliverMultiBoxAdaptorParentData::with_semantic_index(slot.logical, slot.semantic),
            ));
        }
        flui_rendering::RenderUpdateImpact::NONE
    });
}

/// Run a user `build()` closure under [`std::panic::catch_unwind`] and,
/// on a caught panic, substitute the registered `ErrorView`.
///
/// This is the producer half of the `ErrorView` recovery path — the
/// receiver (`ErrorView` + `FrameworkError` +
/// the owner's error view builder) already exists; this wires the catch that
/// feeds it. The catch wraps `build()` and replaces the built view with the
/// registered error view.
///
/// # Panic-safety boundary
///
/// `build` is the *only* code under the containment (`FirstPanic::contain`). The closure
/// captures just the immutable build inputs (`&V` / `&V::State` /
/// `&BuildContext`) — asserted unwind-safe because a user
/// `build()` is logically pure and a half-finished one leaks no shared
/// state into `core`. The children are mounted or matched by the
/// surrounding `BuildOwner::build_scope` once `build_into_views` has
/// returned, strictly *after* this function, so a panic of `build` never
/// meets a half-changed child list.
///
/// # Recovery on a caught panic
///
/// The element does not own a child graph,
/// so there is no half-built child subtree to tear down here. On a caught
/// panic this returns the substituted `ErrorView` box; the caller
/// (`build_into_views`) returns it as the single child view. In a first build
/// `build_scope` mounts it; on a later one the reconcile replaces the prior
/// child element with a fresh `ErrorElement` (type mismatch: remove the old
/// one, insert the new), so the old child is deactivated and the error view
/// mounted fresh.
///
/// `behavior_name` names what was building (e.g. `"building
/// StatelessElement"`) for the `FrameworkError` breadcrumb.
///
/// # Recording the panic
///
/// A caught panic is also recorded as a [`RecoveredPanic`] through
/// `owner`, so a later drain (`BuildOwner::take_recovered_panics`) can
/// forward it instead of it vanishing into `tracing` alone — see
/// `crate::owner::recovered_panic`. When `core.self_id()` is `None` (a
/// hand-rolled element that bypassed `ElementTree::insert`; test fixtures
/// only), there is no slab id to attach the record to, so the push is
/// skipped and a `tracing::error!` is the only signal.
///
/// `T` is what the build answers: the one child of most behaviors, or a
/// [`Child`](crate::Child) where there may be none. The `ErrorView` of a
/// failed build is a child in either.
pub(crate) fn build_or_recover_begun<V, A, F, T>(
    core: &mut ElementCore<V, A>,
    owner: &mut crate::ElementOwner<'_>,
    behavior_name: &'static str,
    build: F,
) -> T
where
    V: Clone + 'static,
    A: ElementArity,
    F: FnOnce() -> T,
    T: From<BoxedView>,
{
    // Only `build()` is inside the catch — see the panic-safety note.
    // The typed `impl IntoView` from `StatelessView::build` /
    // `ViewState::build` captures the closure-local `&view`/`&ctx`
    // borrows by Rust 2024 RPITIT default, so returning the opaque value
    // across the closure boundary would trip E0515. The fix lives at the
    // call site (see `behavior.rs`): the closure body itself consumes the
    // opaque value via `IntoView::into_view()` + `BoxedView::new`, producing an
    // owned `BoxedView` with no escaping borrows. Authors need no
    // `+ use<…>` annotations on their `build()` impls.
    // ADR-0074: every element kind builds through this one function, so this
    // is where "an element is building" is armed for the ui_runtime's reactive
    // graph — reads re-derive the reader set, writes and slot creations are
    // refused. The caller armed it (`begin_reactive_build`); it is disarmed
    // on both exits: here on success, in `recover_build` on a panic.
    // A build panic is replaced by an ErrorView, not unwound.
    let mut caught = FirstPanic::new();
    match caught.contain(build) {
        Some(child_view) => {
            if let Some(id) = core.self_id() {
                owner.reactive.end_element_build(id, true);
            }
            child_view
        }
        None => T::from(recover_build(
            core.state(),
            owner,
            behavior_name,
            TypeId::of::<V>(),
            caught,
        )),
    }
}

/// The failure half of [`build_or_recover_begun`], compiled once: records the
/// build's panic and builds the `ErrorView` that replaces its child.
#[inline(never)]
#[cold]
fn recover_build(
    state: &CoreState,
    owner: &mut crate::ElementOwner<'_>,
    behavior_name: &'static str,
    view_type: TypeId,
    caught: FirstPanic,
) -> BoxedView {
    let building = state.self_id;
    let payload = caught
        .into_payload()
        .expect("BUG: a build that returned no view holds its panic");
    // Below an error view there is no other to stand in: the failure takes the
    // whole substitute out of the tree, in the seam this panic goes on to.
    let place = match (building, owner.build_view) {
        (Some(element), Some(build_view)) => NoErrorViewAbove::over(build_view.tree, element),
        _ => Some(NoErrorViewAbove::without_a_tree()),
    };
    let Some(place) = place else {
        if let Some(element) = building {
            owner.reactive.end_element_build(element, false);
        }
        std::panic::resume_unwind(payload);
    };
    {
        // Classification borrows the original; retire it before recovery
        // invokes user factories or diagnostics. Opaque aggregate drop glue
        // could otherwise abort even after successful ErrorView substitution.
        let Some(element) = building else {
            let error =
                FrameworkError::from_panic(payload.as_ref(), format!("building {behavior_name}"));
            flui_foundation::panic::discard_payload(payload);
            // A panicking log is contained so ErrorView substitution
            // proceeds.
            FirstPanic::new().contain(|| {
                tracing::error!(
                    behavior_name,
                    panic_message = %error.message,
                    "lifecycle hook panicked outside the slab; substituting ErrorView \
                     (no element id to record)"
                );
            });
            return recovery_view_for(&error, owner.capabilities.error_view_builder, place);
        };
        let panic = RecoveredPanic::from_payload(
            RecoveredAt::Element {
                element,
                parent: None,
            },
            view_type,
            LifecycleHook::Build,
            payload.as_ref(),
            format!("building {behavior_name}"),
        )
        .with_site(state.site);
        flui_foundation::panic::discard_payload(payload);
        owner.reactive.end_element_build(element, false);
        // A recovery factory failure retains its existing authority. No
        // successful recovery record is published until it returns a view.
        let error_view =
            recovery_view_for(&panic.error, owner.capabilities.error_view_builder, place);
        if let Some(flag) = owner.build_recovered {
            flag.set(true);
        }
        owner.push_recovered_panic(panic);
        error_view
    }
}

/// Arm the reactive build phase for `core`'s element (ADR-0074): from here
/// its signal reads are recorded as this build's and writes are refused.
///
/// [`build_or_recover_begun`] disarms it. A caller that runs a hook between
/// the two disarms it itself when that hook fails.
pub(crate) fn begin_reactive_build<V, A>(core: &ElementCore<V, A>, owner: &crate::ElementOwner<'_>)
where
    V: Clone + 'static,
    A: ElementArity,
{
    if let Some(id) = core.self_id() {
        owner.reactive.begin_element_build(id);
    }
}

/// [`build_or_recover_begun`] for a build with no hook before it.
pub(crate) fn build_or_recover<V, A, F>(
    core: &mut ElementCore<V, A>,
    owner: &mut crate::ElementOwner<'_>,
    behavior_name: &'static str,
    build: F,
) -> BoxedView
where
    V: Clone + 'static,
    A: ElementArity,
    F: FnOnce() -> BoxedView,
{
    begin_reactive_build(core, owner);
    build_or_recover_begun(core, owner, behavior_name, build)
}

/// Shared tail for any behavior whose build half produces exactly one
/// child view: normalize it to a boxed `View`, clear the dirty flag, emit
/// the `completed` trace, and return it as `ChildViews::one`.
///
/// Used by `StatelessBehavior`, `StatefulBehavior`, `ProxyBehavior`,
/// `InheritedBehavior`. `RenderBehavior` keeps its `build_into_views`
/// body inline so the tracing strings can interpolate the active
/// `RenderId`.
///
/// The element does not reconcile a child into storage: it just hands the
/// owned child view back. The reconcile against the slab runs in
/// `BuildOwner::build_scope`. `core` is cleared of its dirty flag here
/// because the build half is complete.
//
// Accepts `impl IntoView` from authoring-side callers and
// normalizes via `IntoView::into_view` inside the helper. The generic
// `R` parameter keeps the child type static rather than a `Box<dyn View>`.
#[must_use]
pub(crate) fn single_child_views<V, A, R>(
    core: &mut ElementCore<V, A>,
    child_view: R,
    behavior_name: &'static str,
) -> crate::view::ChildViews
where
    V: Clone + 'static,
    A: ElementArity,
    R: IntoView,
{
    let child = crate::view::ChildViews::one(child_view.into_view());
    finish_child_views(core.state(), behavior_name);
    child
}

/// [`single_child_views`] for a behavior whose build half may produce no
/// child, a render object that takes none.
#[must_use]
pub(crate) fn optional_child_views(
    core: &CoreState,
    child: crate::Child,
    behavior_name: &'static str,
) -> crate::view::ChildViews {
    let child = child
        .into_inner()
        .map_or_else(crate::view::ChildViews::none, crate::view::ChildViews::one);
    finish_child_views(core, behavior_name);
    child
}

/// Clears the dirty flag once a build half is complete, and traces it.
fn finish_child_views(state: &CoreState, behavior_name: &'static str) {
    state.clear_dirty();
    tracing::debug!("{}::build_into_views completed", behavior_name);
}

/// Full `build_into_views` body for behaviors that delegate to a `child()`
/// accessor on the view — i.e. `ProxyBehavior` and `InheritedBehavior`.
///
/// `get_child` abstracts over `ProxyView::child` vs
/// `InheritedView::child`: both return `&BoxedView` but the trait names
/// differ, so each behavior passes its own closure. The body is
/// identical otherwise:
///
/// ```text
///   guard → view.child() → share → clear dirty → one child
/// ```
///
/// Returns `ChildViews::none()` when the guard short-circuits (clean element /
/// non-buildable lifecycle), so `build_scope` reconciles to the same
/// child list the prior frame produced only when a real build ran — a
/// clean proxy contributes no view churn.
#[must_use]
pub(crate) fn proxy_style_views<V, A, F>(
    core: &mut ElementCore<V, A>,
    behavior_name: &'static str,
    get_child: F,
) -> crate::view::ChildViews
where
    V: Clone + 'static,
    A: ElementArity,
    F: FnOnce(&V) -> &crate::BoxedView,
{
    if !should_build_with_trace(core, behavior_name) {
        return crate::view::ChildViews::none();
    }
    let child_view = get_child(core.view());
    let child = crate::view::ChildViews::shared(child_view);
    finish_child_views(core.state(), behavior_name);
    child
}

// ============================================================================
// RenderBehavior helpers
// ============================================================================

/// The removal half of `render_custody::unmount`: remove the associated
/// `RenderObject` from the `RenderTree`. No-op if the behavior never
/// got a `RenderId` (e.g. unmount before mount with no `PipelineOwner`).
#[inline(never)]
pub(crate) fn remove_render_object_from_tree(
    core: &CoreState,
    render_id: Option<RenderId>,
    behavior_name: &'static str,
) {
    if let Some(render_id) = render_id
        && let Some(pipeline_owner) = core.pipeline_owner.as_ref()
    {
        // `remove_render_object` cascades; the non-cascading primitive is
        // `RenderTree::remove_shallow`. Element unmount wants the cascade —
        // when a parent element unmounts, all descendant render objects must
        // come down with it.

        // Dispose protocol: evict dirty entries, free the slots, and drop the
        // removed render objects outside the pipeline borrow.
        let _removed = pipeline_owner.remove_render_object(render_id);
        tracing::debug!(
            "{}::on_unmount removed render_id={:?}",
            behavior_name,
            render_id
        );
    }
}

// ============================================================================
// Tests
// ============================================================================
