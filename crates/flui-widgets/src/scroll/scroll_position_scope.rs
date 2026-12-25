//! [`ScrollPositionScope`] — provides the enclosing scrollable's shared
//! [`ScrollPosition`] to its subtree.

use flui_foundation::CreationSite;
use flui_rendering::view::ScrollPosition;
use flui_view::prelude::*;
use flui_view::{BoxedView, InheritedView, impl_inherited_view};

use super::ScrollController;

/// Provides the enclosing [`Scrollable`](super::Scrollable)'s shared
/// [`ScrollPosition`] to descendant widgets.
///
/// `Scrollable` installs this around the viewport its
/// [`new`](super::Scrollable::new) closure builds, so anything
/// living inside the scrolled content — a floating header's snap trigger, a
/// scrollbar, an "is the user scrolling" fade — can reach the SAME position
/// the gestures drive, without threading it through every intermediate
/// widget by hand.
///
/// Carried as inherited data because `Scrollable`'s state is not otherwise
/// reachable from a descendant. The position reads and subscribes; a widget
/// of this crate that must move it (a focusable list reaching an unbuilt
/// row) asks the scope's controller, so the move runs through the
/// scrollable's nested scroll chain (ADR-0209 §3).
///
/// The handle itself is `Rc`-backed and stable for a given controller;
/// [`update_should_notify`](InheritedView::update_should_notify) fires only
/// when a rebuild swaps in a genuinely different position (a controller
/// swap), which is exactly when a dependent must re-subscribe its listeners.
#[derive(Clone)]
pub struct ScrollPositionScope {
    controller: ScrollController,
    position: ScrollPosition,
    child: BoxedView,
    site: CreationSite,
}

impl ScrollPositionScope {
    /// Wrap `child` in a scope providing `controller`'s position to its
    /// descendants.
    #[must_use]
    #[track_caller]
    pub fn new(controller: &ScrollController, child: impl IntoView) -> Self {
        Self {
            controller: controller.clone(),
            position: controller.position(),
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// The shared position this scope provides.
    #[must_use]
    pub fn position(&self) -> &ScrollPosition {
        &self.position
    }

    /// The controller of the nearest enclosing scope, registering a
    /// dependency on it.
    pub(crate) fn controller_of(ctx: &dyn BuildContext) -> Option<ScrollController> {
        ctx.depend_on::<Self, _>(|scope| scope.controller.clone())
    }

    /// The position of the nearest enclosing scope, registering a
    /// dependency on it: the scroll view `ctx` sits in.
    pub(crate) fn position_of(ctx: &dyn BuildContext) -> Option<ScrollPosition> {
        ctx.depend_on::<Self, _>(|scope| scope.position.clone())
    }
}

impl std::fmt::Debug for ScrollPositionScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollPositionScope")
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl InheritedView for ScrollPositionScope {
    type Data = ScrollPosition;

    fn data(&self) -> &Self::Data {
        &self.position
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        // Same underlying position ⇒ dependents' subscriptions stay valid.
        !self.position.ptr_eq(&old.position)
    }
}

impl_inherited_view!(ScrollPositionScope, site = site);
