//! The build half of a component element, compiled once for every view type
//! (ADR-0405).
//!
//! A [`StatelessView`](crate::StatelessView) and a
//! [`StatefulView`](crate::StatefulView) build in the same steps: the context,
//! the state's first start, the published values, the contained `build`. What
//! differs per type is what the author wrote, so a behavior hands that over as
//! a [`BuildHooks`] or a [`StateHooks`] and the steps are written here.

use super::{
    behavior::{armed_state_hook, make_build_ctx, publish_provided, start_state},
    build_recovery::{build_or_recover_begun, finish_child_views, should_build_with_trace},
    generic::Building,
    provided::{ProvidedSlot, Publication},
};
use crate::{
    context::{BuildContext, LifecycleContext},
    owner::{ElementOwner, LifecycleHook},
    view::{BoxedView, ChildViews},
};

/// The author's part of a build, over the view an element holds and, for a
/// stateful one, its state.
///
/// Both hooks borrow the element's view, so nothing the author wrote runs
/// between them: the reactive phase [`publish_provided`] arms is always handed
/// to [`build_or_recover_begun`].
pub(super) trait BuildHooks {
    /// Writes the values the element publishes to its subtree.
    fn provide(&self, ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>);

    /// The child view. The opaque `impl IntoView` an author returns may borrow
    /// the view and `ctx`, so it is erased before it leaves this call.
    fn build(&self, ctx: &dyn BuildContext) -> BoxedView;
}

/// [`BuildHooks`] of an element that owns a state.
pub(super) trait StateHooks: BuildHooks {
    /// Whether `create_state` and `init_state` have both returned.
    fn is_started(&self) -> bool;

    /// Creates the state and initializes it. A panic leaves no state.
    fn start(&mut self, ctx: &dyn LifecycleContext);

    /// `ViewState::apply_view` with the view the element holds.
    fn apply_view(&mut self, ctx: &dyn BuildContext);
}

/// The build half of a stateless element.
#[inline(never)]
pub(super) fn build_stateless(
    element: Building<'_>,
    publication: &mut Publication,
    owner: &mut ElementOwner<'_>,
    hooks: &dyn BuildHooks,
) -> ChildViews {
    if !should_build_with_trace(element.core, "StatelessBehavior") {
        return ChildViews::none();
    }
    let ctx = make_build_ctx(element.core, owner);
    let child = provide_and_build(
        element,
        publication,
        owner,
        ctx.as_ctx(),
        "StatelessElement",
        hooks,
    );
    finish_child_views(element.core, "StatelessBehavior");
    child
}

/// The build half of a stateful element.
///
/// `apply_pending` says that the view or the dependencies changed since
/// `apply_view` last ran.
#[inline(never)]
pub(super) fn build_stateful(
    element: Building<'_>,
    publication: &mut Publication,
    apply_pending: &mut bool,
    owner: &mut ElementOwner<'_>,
    hooks: &mut dyn StateHooks,
) -> ChildViews {
    // One context serves the first start and the `build` below; it borrows the
    // tree and the sink, not `owner`.
    let ctx = make_build_ctx(element.core, owner);

    // Before the `should_build` guard, so a freshly mounted element creates and
    // initializes its state exactly once even when it is clean. Both run from
    // the view the element holds now, so an update that reached the element
    // before this build is already in the state.
    if !hooks.is_started() {
        start_state(element, owner, "initializing StatefulElement", &mut || {
            hooks.start(ctx.as_lifecycle_ctx());
        });
    }

    if !should_build_with_trace(element.core, "StatefulBehavior") {
        return ChildViews::none();
    }
    if *apply_pending {
        armed_state_hook(
            element,
            owner,
            LifecycleHook::ApplyView,
            "applying the view to StatefulElement",
            &mut || hooks.apply_view(ctx.as_ctx()),
        );
        *apply_pending = false;
    }
    let child = provide_and_build(
        element,
        publication,
        owner,
        ctx.as_ctx(),
        "StatefulElement",
        hooks,
    );
    finish_child_views(element.core, "StatefulBehavior");
    child
}

/// Publishes what `provide` writes, then runs `build`; the child mounts under
/// what was published. A panicking `build` is replaced by the error view.
fn provide_and_build(
    element: Building<'_>,
    publication: &mut Publication,
    owner: &mut ElementOwner<'_>,
    ctx: &dyn BuildContext,
    element_kind: &'static str,
    hooks: &dyn BuildHooks,
) -> ChildViews {
    publish_provided(publication, element, owner, &mut |values| {
        hooks.provide(ctx, values);
    });
    build_or_recover_begun(element, owner, element_kind, &mut || {
        ChildViews::from(hooks.build(ctx))
    })
}
