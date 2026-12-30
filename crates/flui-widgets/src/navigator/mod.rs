//! The route stack. **Private, and pure data.**
//!
//! There is no `Navigator` here, and no widget. This module is the layer beneath
//! one: a `Vec<RouteEntry>`, the lifecycle state machine, the flush algorithm,
//! the observer queues, and the pop-result channel. The central
//! observation is that all of it is a pure function over route entries —
//! the flush never touches the element tree, and its only tree-visible effect
//! is the overlay rearrange at the very end, which the `Navigator` view
//! performs. So this layer is testable with no element tree, no build owner, no
//! render pipeline, and no overlay.
//!
//! The `Navigator` view, `NavigatorState` and the owned
//! `NavigatorHandle` sit on top: the `navigator` and `overlay_route` modules are the
//! only files here that may touch the widget tree or the overlay.
//!
//! The pure route-stack internals stay private, and the `Box<dyn Any>`
//! pop-result boundary remains an implementation detail behind typed public
//! methods (`pop_with`, `remove_route_with`, `maybe_pop_with`).
//!
//! A page an application navigates to is a value of its `Router`'s route type
//! (ADR-0330): there are no named routes, and the stack a location opens with
//! is `Routable::back_stack`. Restoration is the Router's (ADR-0262 §6);
//! `LocalHistoryRoute` stays `pub(crate)` (the doc-hidden, temporary
//! `__test_access` names its handles for tests, ADR-0083 §4), and there is no
//! per-route focus scope.

// The Router holds what `awaited_result` defines.
pub(crate) mod awaited_result;
// `pub(crate)` only so `crate::__test_access` can re-export the items the
// integration tests still reach (ADR-0083 §4); nothing here is public.
pub(crate) mod anchored_page;
pub(crate) mod back_gesture;
pub(crate) mod back_root;
pub(crate) mod binding;
pub(crate) mod flight_seat;
pub(crate) mod hero;
pub(crate) mod hero_controller;
mod hero_controller_scope;
pub(crate) mod hero_flight;
mod hero_tags;
mod history;
mod inherited_theme;
pub(crate) mod lifecycle;
pub(crate) mod local_history;
pub(crate) mod maybe_pop;
pub(crate) mod modal_route;
#[expect(
    clippy::module_inception,
    reason = "`navigator::navigator` follows the one-type family module naming of the catalog"
)]
pub(crate) mod navigator;
pub(crate) mod observer;
pub(crate) mod overlay_route;
mod page_handle;
mod page_route;
pub(crate) mod page_stack;
mod page_transitions;
mod parallax_transition;
pub(crate) mod pop_scope;
mod refused_tap;
pub(crate) mod result;
pub(crate) mod route;
mod route_keys;
pub(crate) mod subtree;
pub(crate) mod transition_route;

pub use binding::RouteBindingSlot;
pub use hero::{Hero, HeroMode};
pub use hero_controller::{FlightDirection, HeroController};
pub use hero_controller_scope::HeroControllerScope;
pub use inherited_theme::{CapturedThemes, InheritedTheme, InheritedThemeCapture};
pub use maybe_pop::{MaybePopped, RefusedPop};
pub(crate) use navigator::{Navigator, NavigatorHandle, WeakNavigatorHandle};
pub(crate) use observer::NavigatorObserver;
pub use overlay_route::{
    RouteAnimation, RouteContentBuilder, RoutePageBuilder, RouteTransitionsBuilder,
};
pub use page_handle::{PageError, PageHandle};
pub use page_route::{PageRoute, PopupRoute};
pub use page_transitions::{PageTransitionBuilder, PageTransitions};
pub use parallax_transition::ParallaxPageTransition;
pub use pop_scope::{PopInvoked, PopOutcome, PopScope};
pub use result::{ResultType, RouteResult};
pub use route::{PushCompletion, Route, RouteId, RouteSettings};

// The harness-driven navigator suites live in `crates/flui-widgets/tests/`
// (ADR-0083 §4); these are the unit tests that need no mounted tree.
#[cfg(test)]
mod tests;
