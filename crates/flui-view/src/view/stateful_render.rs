//! A render view with persistent state (ADR-0322 §4).

use flui_rendering::RenderUpdateImpact;

use super::render::{RenderObjectContext, RenderUpdate};
use super::view::ChildViews;
use crate::Child;
use crate::context::{BuildContext, LifecycleContext};

/// A view whose element owns one render object and a state that outlives
/// rebuilds.
///
/// It is the form for a widget that would otherwise be a [`StatefulView`]
/// building exactly one [`RenderView`]: the two elements become one. The
/// view creates the render object, and the state configures it, publishes
/// values to the subtree and builds the child or the children.
///
/// The first build runs `init_state` and then creates the render object from
/// the view and the state, configured in full: no `update_render_object`
/// follows in that build (ADR-0494). A state that fails to initialize leaves
/// no render object behind.
///
/// [`impl_stateful_render_view!`](crate::impl_stateful_render_view) writes
/// the `View` implementation.
///
/// [`StatefulView`]: crate::StatefulView
/// [`RenderView`]: crate::RenderView
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `StatefulRenderView`",
    label = "missing `impl StatefulRenderView for {Self}`"
)]
pub trait StatefulRenderView: Clone + 'static + Sized {
    /// The layout protocol of the render object.
    type Protocol: flui_rendering::protocol::Protocol;

    /// The render object the element owns.
    type RenderObject: flui_rendering::traits::RenderObject<Self::Protocol> + 'static;

    /// The state the element keeps across rebuilds.
    type State: RenderViewState<Self>;

    /// Creates the state, once, at the element's first build and right
    /// before `init_state`, from the view the element holds then. `ctx` is
    /// the context `init_state` receives: the state's signals and the
    /// capabilities it keeps are created here, as in
    /// [`StatefulView::create_state`](crate::StatefulView::create_state). A
    /// panic here or in `init_state` drops the state and releases its
    /// signals; the next build creates it again.
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State;

    /// Creates the render object in the element's first build, after
    /// `init_state`, with everything the view and `state` configure: the
    /// state's
    /// [`update_render_object`](RenderViewState::update_render_object) runs
    /// from the second build on. An object the `ParentDataView` above could
    /// not place is released, and the next build creates another.
    fn create_render_object(
        &self,
        state: &Self::State,
        ctx: &RenderObjectContext<'_>,
    ) -> Self::RenderObject;

    /// Releases what the render object holds in the owner's runtime, such as
    /// the targets registered for it, before it is removed from the render
    /// tree. It runs once for each render object that stood in the tree: after
    /// the state's `dispose` as the element leaves, and without it where the
    /// `ParentDataView` above could not place a created object. That element
    /// keeps its state, and its next build creates another object.
    fn did_unmount_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) {
    }
}

/// The state of a [`StatefulRenderView`].
///
/// # Order of the hooks
///
/// 1. `create_state` and `init_state`, once, at the first build, from the
///    view the element holds then.
/// 2. At every build: the view's `create_render_object` while the element owns
///    no render object, which is its first build, and `update_render_object`
///    in the others, then `provide` and `children`.
/// 3. `did_update_view` when the parent gives a new view, and
///    `did_change_dependencies` when an inherited value read in a lifecycle
///    hook changed; each is followed by a build.
/// 4. `deactivate` and `activate` around a move by `GlobalKey`.
/// 5. `dispose`, once, before the last render object is released and removed, and only if
///    `init_state` ran.
///
/// A change of the state that the render object must see schedules the
/// element through the rebuild handle taken in `init_state`. A change that
/// only repaints goes to the render object directly, through a handle the
/// object was created with, and schedules no element.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not the state type of the render view `{V}`",
    label = "missing `impl RenderViewState<{V}> for {Self}`"
)]
pub trait RenderViewState<V: StatefulRenderView>: 'static {
    /// Called once, at the element's first build. Presentation capabilities
    /// are acquired here or in `did_change_dependencies` (ADR-0078).
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {}

    /// Called when an inherited value this state read in a lifecycle hook
    /// changed.
    fn did_change_dependencies(&mut self, _ctx: &dyn LifecycleContext) {}

    /// Called when the parent replaced the view.
    fn did_update_view(&mut self, _old: &V, _new: &V) {}

    /// Pushes the view's and the state's configuration into the render
    /// object, and returns what the change invalidates. Called in every build
    /// but the first, which created the object with that configuration.
    fn update_render_object(
        &self,
        view: &V,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut V::RenderObject,
    ) -> RenderUpdateImpact;

    /// Lends this update to `apply`, which runs it once on the render object. The element updates
    /// through this method.
    ///
    /// A state whose render object is written as its configuration
    /// ([`Mounted`](flui_rendering::layout::Mounted)) answers it as well: it holds the next
    /// configuration here, on the stack, and with it what the update replaced. That is dropped once
    /// `apply` has returned, with the render object back in its tree and the impact applied, as after
    /// the update of a [`ConfiguredView`](crate::ConfiguredView).
    #[doc(hidden)]
    fn lend_update(&self, view: &V, apply: &mut dyn FnMut(&mut RenderUpdate<'_, V::RenderObject>)) {
        apply(&mut |ctx, render_object| self.update_render_object(view, ctx, render_object));
    }

    /// Publishes values to the subtree, as [`ViewState::provide`] does.
    ///
    /// [`ViewState::provide`]: crate::ViewState::provide
    fn provide(&self, view: &V, ctx: &dyn BuildContext, values: &mut crate::ProvidedSlot<'_>) {
        let _ = (view, ctx, values);
    }

    /// Builds the render object's only child: a view, an `Option` of one, or a
    /// [`Child`]. A render object that takes no child leaves this out, and the
    /// state of one that takes several answers [`children`](Self::children) instead.
    fn child(&self, view: &V, ctx: &dyn BuildContext) -> impl Into<Child> {
        let _ = (view, ctx);
        Child::empty()
    }

    /// The render object's children, mounted in order: the one [`child`](Self::child) builds,
    /// unless the state answers this hook, as one whose render object takes several does. The
    /// element asks this one.
    ///
    /// A [`BoxedView`](crate::BoxedView) the view holds is handed over shared, so the reconciler
    /// mounts or updates the child with that very allocation.
    fn children(&self, view: &V, ctx: &dyn BuildContext) -> ChildViews {
        let child: Child = self.child(view, ctx).into();
        child.into()
    }

    /// Called when the element leaves the tree and may return in the same
    /// frame.
    fn deactivate(&mut self) {}

    /// Called when a deactivated element returns to the tree.
    fn activate(&mut self) {}

    /// Called once before the element is removed for good.
    fn dispose(&mut self) {}
}

/// Implements `View` for a [`StatefulRenderView`].
///
/// ```rust,ignore
/// impl_stateful_render_view!(MyControl);
///
/// // A view with a `CreationSite` field reports it through `View::creation_site`:
/// impl_stateful_render_view!(MyControl, site = site);
///
/// // And one with `PartialEq` skips the rebuild of an equal view (ADR-0412):
/// impl_stateful_render_view!(MyControl, site = site, compared);
/// ```
#[macro_export]
macro_rules! impl_stateful_render_view {
    (@compared) => {
        fn should_skip_rebuild(&self, previous: &Self) -> bool {
            self == previous
        }

        fn uncompared(&self) -> Option<&'static str> {
            None
        }
    };
    ($ty:ty $(, site = $field:ident $(, $compared:ident)?)?) => {
        impl $crate::View for $ty {
            $crate::__adopt_element!($crate::element::StatefulRenderElement<Self>);

            fn create_element(self: std::rc::Rc<Self>) -> $crate::element::ElementKind {
                $crate::element::ElementKind::stateful_render(self)
            }

            fn declared_at(&self) -> $crate::__private::CreationSite {
                $crate::__private::CreationSite::here()
            }

            $(
                fn creation_site(&self) -> $crate::__private::CreationSite {
                    self.$field
                }

                $($crate::impl_stateful_render_view!(@$compared);)?
            )?
        }
        $crate::__adopter_entry!($ty, $crate::element::StatefulRenderElement<$ty>);
    };
}
