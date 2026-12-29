//! [`PageRoute`] and [`PopupRoute`] — the two public route shapes.
//!
//! These are the first routes with an animation that an app author
//! can construct, and the API sign-off gate that lets them out.
//!
//! # Closures, not subclasses
//!
//! Rust has no subclassing, and this crate declines to export
//! `TransitionRoute` / `ModalRoute` as extensible bases until a trait shape is
//! designed and signed off. So [`PageRoute`] takes a
//! [`RoutePageBuilder`] and an optional [`RouteTransitionsBuilder`], and every
//! property is a builder method.
//!
//! One consequence, stated rather than hidden: **`PageRoute` is not extensible.**
//! An app cannot today write a route with custom page-building *state*. Closures
//! cover the cases that matter now; the trait shape is a problem for a later pass.
//!
//! # What these two fix that `ModalRoute` alone cannot
//!
//! `opaque` and the transition family. A [`PageRoute`] is `opaque` — once its
//! entrance transition completes, the routes beneath it leave the widget tree
//! unless they set `maintain_state` (`RenderTheater`'s skip-count work). A
//! [`PopupRoute`] is not: the page under a dialog stays visible.
//!
//! And `PageRoute` coordinates its secondary animation only with other
//! `PageRoute`s, expressed as a
//! [`TransitionGroup`] travelling with the published peer — a popup opening over a
//! page must not slide the page away.
//!
//! # Not implemented, inherited from the private layers
//!
//! The limits `modal_route.rs` records hold for both, and predictive back is
//! absent. Plus, here: no fullscreen-dialog flag, no snapshotting, no backdrop
//! filter. None of these is claimed. A [`PopupRoute`]'s dismissible barrier
//! is a button for assistive technology, named by the localized "Dismiss"
//! (a menu's "Dismiss menu"); a [`PageRoute`] covers its barrier with its
//! page, so the barrier publishes nothing and has no label.
//!
//! [`RouteTransitionsBuilder`]: super::overlay_route::RouteTransitionsBuilder

use std::any::Any;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Rect;
use flui_painting::styling::Color;
use flui_platform::popup::PopupPlacement;
use flui_view::{BoxedView, BuildContext};

use super::anchored_page::{AnchorRect, PageAnchor};
use super::binding::{RouteBindingSlot, TransitionGroup};
use super::modal_route::{BarrierName, ModalRoute};
use super::overlay_route::{
    NavigatorRoute, RouteAnimation, RouteContentBuilder, RoutePageBuilder, RouteTransitionsBuilder,
};
use super::page_transitions::{PageTransitionBuilder, chrome_of, transitions_of};
use super::pop_scope::PopOutcome;
use super::route::{PushCompletion, Route, RouteId, RouteSettings};

/// The default transition duration for both route shapes.
const DEFAULT_TRANSITION_DURATION: Duration = Duration::from_millis(300);

/// Erase a page closure into a [`RoutePageBuilder`].
fn page_builder<F>(page: F) -> RoutePageBuilder
where
    F: Fn(&dyn BuildContext, &RouteAnimation, &RouteAnimation) -> BoxedView + 'static,
{
    Rc::new(page)
}

/// Configure `modal` from `builder`: its transition and both durations, all
/// explicit, so no ambient hook replaces them, and the page chrome it carries.
fn with_builder<T: 'static>(
    modal: ModalRoute<T>,
    builder: Rc<dyn PageTransitionBuilder>,
) -> ModalRoute<T> {
    let duration = builder.duration();
    let reverse = builder.reverse_duration();
    let chrome = chrome_of(&*builder);
    modal
        .transitions(transitions_of(builder))
        .duration(duration)
        .reverse_duration(reverse)
        .chrome(chrome)
}

/// Generate `Route` + `NavigatorRoute` for a newtype that wraps a [`ModalRoute`].
///
/// Rust has no `extends`, and these two routes differ only in the values they set
/// on the modal beneath them. Fifteen forwarding methods, written once.
macro_rules! delegate_modal_route {
    ($ty:ident) => {
        impl<T: 'static> Route for $ty<T> {
            type Output = T;

            fn settings(&self) -> &RouteSettings {
                self.modal.settings()
            }

            fn current_result(&mut self) -> Option<T> {
                self.modal.current_result()
            }

            fn finished_when_popped(&self) -> bool {
                self.modal.finished_when_popped()
            }

            fn will_handle_pop_internally(&self) -> bool {
                self.modal.will_handle_pop_internally()
            }

            fn vetoes_pop(&self) -> bool {
                self.modal.vetoes_pop()
            }

            fn predictive_back_controller(&self) -> Option<flui_animation::AnimationController> {
                self.modal.predictive_back_controller()
            }

            fn install(&mut self) {
                self.modal.install();
            }

            fn did_push(&mut self) -> PushCompletion {
                self.modal.did_push()
            }

            fn did_add(&mut self) {
                self.modal.did_add();
            }

            fn did_replace(&mut self, previous: Option<RouteId>) {
                self.modal.did_replace(previous);
            }

            fn did_pop(&mut self) -> bool {
                self.modal.did_pop()
            }

            fn did_complete(&mut self, result: Option<&T>) {
                self.modal.did_complete(result);
            }

            fn did_pop_next(&mut self, popped: RouteId) {
                self.modal.did_pop_next(popped);
            }

            fn did_change_next(&mut self, next: Option<RouteId>) {
                self.modal.did_change_next(next);
            }

            fn did_change_previous(&mut self, previous: Option<RouteId>) {
                self.modal.did_change_previous(previous);
            }

            fn on_pop_invoked(&mut self, outcome: PopOutcome, result: Option<&dyn Any>) {
                self.modal.on_pop_invoked(outcome, result);
            }

            fn dispose(&mut self) {
                self.modal.dispose();
            }
        }

        impl<T: 'static> NavigatorRoute for $ty<T> {
            fn content_builder(&self) -> RouteContentBuilder {
                self.modal.content_builder()
            }

            fn binding_slot(&self) -> Option<&RouteBindingSlot> {
                self.modal.binding_slot()
            }

            fn is_modal(&self) -> bool {
                self.modal.is_modal()
            }
        }

        impl<T: 'static> fmt::Debug for $ty<T> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($ty))
                    .field("name", &self.modal.settings().name.as_deref())
                    .finish_non_exhaustive()
            }
        }
    };
}

// ============================================================================
// PageRoute
// ============================================================================

/// A modal route that replaces the entire screen.
///
/// `opaque` is `true`, so once the entrance transition completes the routes below
/// are dropped from the widget tree — unless they set `maintain_state`.
///
/// # Example
///
/// ```
/// use std::sync::Arc;
///
/// use flui_widgets::prelude::*;
/// use flui_widgets::{PageRoute, Text};
///
/// let route = PageRoute::<()>::new(|_ctx, _animation, _secondary| {
///     Text::new("Details").into_view().boxed()
/// })
/// .named("/details");
///
/// // `navigator.push(route)` returns a `RouteResult<()>` that resolves on pop.
/// # let _ = route;
/// ```
///
/// # Transitions
///
/// The default is a jump cut, unless the navigator that installs the route has a
/// [`PageTransitions`](super::PageTransitions) page builder in scope: a route given
/// no transitions adopts that builder and its durations once, at install. Supply
/// one with [`transitions`](Self::transitions) or
/// [`transition_builder`](Self::transition_builder) to opt out; the
/// `animation` argument drives this route's entrance and exit, and
/// `secondary_animation` drives it while *another* `PageRoute` covers it.
pub struct PageRoute<T> {
    modal: ModalRoute<T>,
}

impl<T: 'static> PageRoute<T> {
    /// A page route showing `page`, with a 300 ms jump-cut transition.
    #[must_use]
    pub fn new<F>(page: F) -> Self
    where
        F: Fn(&dyn BuildContext, &RouteAnimation, &RouteAnimation) -> BoxedView + 'static,
    {
        Self::from_builders(page_builder(page), None)
    }

    /// [`new`](Self::new) and [`transitions`](Self::transitions) from closures
    /// already erased: the Router builds a page before it knows the page's
    /// result type.
    pub(crate) fn from_builders(
        page: RoutePageBuilder,
        transitions: Option<RouteTransitionsBuilder>,
    ) -> Self {
        let mut modal = ModalRoute::new(DEFAULT_TRANSITION_DURATION, page)
            .opaque(true)
            // Coordinates transitions only with other `PageRoute`s.
            .group(TransitionGroup::Page);
        if let Some(transitions) = transitions {
            modal = modal.transitions(transitions);
        }
        modal.let_traversal_leave();
        Self { modal }
    }

    /// The page shows what is on the page around its navigator, for a widget
    /// that puts a navigator around its content to open popups over it.
    /// [`PageHandle::of`](crate::PageHandle::of) in the content gives the page
    /// the widget is on, and a `PopScope`, a local history entry and a hero
    /// there are that page's. When the content is on top again, as a popup
    /// over it closed, `regain` is asked to place the focus; where it answers
    /// `false`, the focus goes where it was last in the content.
    #[must_use]
    pub(crate) fn showing_host(self, regain: impl Fn() -> bool + 'static) -> Self {
        self.modal.show_host(Rc::new(regain));
        self
    }

    /// Wrap the page in its entrance and exit animation.
    #[must_use]
    pub fn transitions<F>(mut self, transitions: F) -> Self
    where
        F: Fn(&dyn BuildContext, &RouteAnimation, &RouteAnimation, BoxedView) -> BoxedView
            + 'static,
    {
        self.modal = self.modal.transitions(Rc::new(transitions));
        self
    }

    /// Wrap the page in `builder`'s transition and take its durations. A later
    /// [`transition_duration`](Self::transition_duration) still overrides them.
    #[must_use]
    pub fn transition_builder(mut self, builder: Rc<dyn PageTransitionBuilder>) -> Self {
        self.modal = with_builder(self.modal, builder);
        self
    }

    /// The route's name.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.modal = self.modal.named(name);
        self
    }

    /// The entrance duration. Defaults to 300 ms, or to the adopted
    /// [`PageTransitions`](super::PageTransitions) builder's.
    #[must_use]
    pub fn transition_duration(mut self, duration: Duration) -> Self {
        self.modal = self.modal.duration(duration);
        self
    }

    /// The exit duration; defaults to
    /// [`transition_duration`](Self::transition_duration).
    #[must_use]
    pub fn reverse_transition_duration(mut self, duration: Duration) -> Self {
        self.modal = self.modal.reverse_duration(duration);
        self
    }

    /// Whether the route keeps its state while covered; default `true`.
    ///
    /// `false` lets an opaque route above this one destroy its subtree, and rebuild
    /// it fresh when uncovered — cheaper, but the page loses its state.
    #[must_use]
    pub fn maintain_state(mut self, maintain_state: bool) -> Self {
        self.modal = self.modal.maintain_state(maintain_state);
        self
    }

    /// Whether tapping the barrier dismisses the route; default `false`.
    ///
    /// A page route's barrier is invisible and covers the whole screen, so this is
    /// mostly useful for full-screen dialogs.
    #[must_use]
    pub fn barrier_dismissible(mut self, dismissible: bool) -> Self {
        self.modal = self.modal.barrier_dismissible(dismissible);
        self
    }

    /// The barrier colour. Absent, the barrier is invisible — but still
    /// absorbs pointers once this route's entry transition has covered the
    /// routes below (the route is `opaque`). Set here, it wins over the colour
    /// the route's transition builder carries
    /// ([`PageTransitionBuilder::barrier_color`]), as Cupertino's page dim does.
    ///
    /// The colour fades in along the route's entrance and back out along its
    /// exit, so it dims the page below only while this one slides over it.
    #[must_use]
    pub fn barrier_color(mut self, color: Color) -> Self {
        self.modal = self.modal.barrier_color(color);
        self
    }

    /// The `result ?? current_result` fallback: what a `pop()` with no value
    /// delivers.
    #[must_use]
    pub fn with_current_result(mut self, result: T) -> Self {
        self.modal = self.modal.with_current_result(result);
        self
    }

    /// Whether the page route below runs its covered transition while this one
    /// enters and leaves; default `true`.
    ///
    /// `false` keeps the page below still, for a transition that owns the whole
    /// scene: a container transform measures its source on the page below and
    /// must grow from, and shrink back to, where the source actually sits.
    #[must_use]
    pub fn animates_route_below(mut self, animates: bool) -> Self {
        self.modal = self.modal.can_transition_from(animates);
        self
    }

    /// Whether the page pops on a drag from its leading edge, as an iOS page
    /// does. Set here, it wins over what the route's transition builder carries
    /// ([`PageTransitionBuilder::back_gesture`]); otherwise the route takes the
    /// builder's, `false` without one. The shared
    /// [`ParallaxPageTransition`](super::ParallaxPageTransition) carries it.
    ///
    /// **Not a mid-life toggle.** Set it once, before pushing the route:
    /// `ModalScopeState::build` reads the flag on every build to decide
    /// whether to wrap the page in the detector, and flipping it after the
    /// route is live would change the page subtree's identity out from under
    /// any `StatefulView` inside it, discarding its state (a cancelled
    /// mid-gesture drag must not do this).
    #[must_use]
    pub fn back_gesture(mut self, enabled: bool) -> Self {
        self.modal = self.modal.back_gesture(enabled);
        self
    }
}

impl<T: 'static> PageRoute<T> {
    /// The modal handle, whose `set_offstage` is the seam `HeroController` drives
    /// to measure a route's final hero geometry. Test-facing
    /// until `HeroController` gives it a production caller; read through
    /// `crate::__test_access::RouteProbe`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn modal_handle(&self) -> super::modal_route::ModalHandle {
        self.modal.handle()
    }

    /// The animation handle, for driving a transition by hand. Test-facing: a
    /// test drives the transition with `set_value` through this handle
    /// rather than awaiting the `AnimationRunFuture` `did_push` returns, which needs a
    /// real `Vsync`. Read through `crate::__test_access::RouteProbe`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn transition_handle(&self) -> super::transition_route::TransitionHandle {
        self.modal.transition_handle()
    }
}

delegate_modal_route!(PageRoute);

// ============================================================================
// PopupRoute
// ============================================================================

/// A modal route that shows over the current page — a dialog, a menu, a sheet.
///
/// `opaque` is `false` and `maintain_state` is `true`, so the route below stays
/// built **and** visible.
///
/// # Example
///
/// ```
/// use flui_painting::styling::Color;
/// use flui_widgets::prelude::*;
/// use flui_widgets::{PopupRoute, Text};
///
/// let route = PopupRoute::<bool>::new(|_ctx, _animation, _secondary| {
///     Text::new("Delete this?").into_view().boxed()
/// })
/// .barrier_color(Color::rgba(0, 0, 0, 128))
/// .barrier_dismissible(true);
/// # let _ = route;
/// ```
///
/// A dismissible barrier pops the route with no value, so `RouteResult<bool>`
/// resolves to `None`.
///
/// A popup given no transitions adopts the [`PageTransitions`](super::PageTransitions)
/// popup builder in scope where its navigator is mounted, as a [`PageRoute`] adopts
/// the page builder; with none it jump-cuts.
pub struct PopupRoute<T> {
    modal: ModalRoute<T>,
}

impl<T: 'static> PopupRoute<T> {
    /// A popup showing `page`, with a 300 ms jump-cut transition, an invisible
    /// non-dismissible barrier, and `maintain_state = true`.
    #[must_use]
    pub fn new<F>(page: F) -> Self
    where
        F: Fn(&dyn BuildContext, &RouteAnimation, &RouteAnimation) -> BoxedView + 'static,
    {
        Self {
            // Not opaque, and keeps its state; `TransitionGroup::Default`
            // coordinates with any transition route.
            modal: ModalRoute::new(DEFAULT_TRANSITION_DURATION, page_builder(page))
                .opaque(false)
                .maintain_state(true),
        }
    }

    /// Wrap the page in its entrance and exit animation.
    #[must_use]
    pub fn transitions<F>(mut self, transitions: F) -> Self
    where
        F: Fn(&dyn BuildContext, &RouteAnimation, &RouteAnimation, BoxedView) -> BoxedView
            + 'static,
    {
        self.modal = self.modal.transitions(Rc::new(transitions));
        self
    }

    /// Wrap the page in `builder`'s transition and take its durations. A later
    /// [`transition_duration`](Self::transition_duration) still overrides them.
    #[must_use]
    pub fn transition_builder(mut self, builder: Rc<dyn PageTransitionBuilder>) -> Self {
        self.modal = with_builder(self.modal, builder);
        self
    }

    /// The route's name.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.modal = self.modal.named(name);
        self
    }

    /// The entrance duration. Defaults to 300 ms, or to the adopted
    /// [`PageTransitions`](super::PageTransitions) builder's.
    #[must_use]
    pub fn transition_duration(mut self, duration: Duration) -> Self {
        self.modal = self.modal.duration(duration);
        self
    }

    /// The exit duration; defaults to the entrance duration.
    #[must_use]
    pub fn reverse_transition_duration(mut self, duration: Duration) -> Self {
        self.modal = self.modal.reverse_duration(duration);
        self
    }

    /// Whether tapping the barrier dismisses the route; default `false`.
    ///
    /// When `true`, a tap on the barrier pops this route with no value, and on
    /// Android, iOS and macOS the barrier is also a button for assistive
    /// technology, after the page in reading order, whose click pops the route
    /// the same way. The button is named by the localized "Dismiss"
    /// ([`WidgetsLocalizations::modal_barrier_dismiss_label`]).
    ///
    /// When `false`, the popup has to be answered: a tap on the barrier plays
    /// the system's alert where the system has one and the application
    /// registers its sounds
    /// ([`SystemSounds`](flui_platform::sound::SystemSounds)). A popup that
    /// asks nothing replaces the barrier with a silent one through
    /// [`barrier_builder`](Self::barrier_builder).
    ///
    /// [`WidgetsLocalizations::modal_barrier_dismiss_label`]: crate::WidgetsLocalizations::modal_barrier_dismiss_label
    #[must_use]
    pub fn barrier_dismissible(mut self, dismissible: bool) -> Self {
        self.modal = self.modal.barrier_dismissible(dismissible);
        self
    }

    /// Hang the page from `anchor`, a rectangle in the coordinates of the
    /// navigator's overlay, by `placement`, whose sides follow `direction`.
    ///
    /// Where the window can show the page past its edge, the page is on a popup
    /// of its own, placed on the monitor the anchor is on, or by the window
    /// system where that places popups itself, the page being shown once it
    /// did. Elsewhere it stays
    /// in the overlay, placed clear of the keyboard and the safe area. Its
    /// theme, its focus and its semantics are the window's in both. A popup
    /// goes with its route, and a route with its popup: a window that moves, is
    /// resized or hidden, or a system that takes the popup away, removes the
    /// route with no value and no exit transition.
    ///
    /// ```
    /// use flui_foundation::TextDirection;
    /// use flui_foundation::geometry::Rect;
    /// use flui_widgets::prelude::*;
    /// use flui_widgets::{PlacementSide, PopupPlacement, PopupRoute, Text};
    ///
    /// let button = Rect::from_ltwh(16.0, 40.0, 96.0, 32.0);
    /// let route = PopupRoute::<()>::new(|_ctx, _animation, _secondary| {
    ///     Text::new("Saved").into_view().boxed()
    /// })
    /// .anchored(
    ///     button,
    ///     PopupPlacement::new(PlacementSide::Below).fallback(PlacementSide::Above),
    ///     TextDirection::Ltr,
    /// );
    /// # let _ = route;
    /// ```
    #[must_use]
    pub fn anchored(
        self,
        anchor: Rect,
        placement: PopupPlacement,
        direction: TextDirection,
    ) -> Self {
        let anchor = AnchorRect::new(anchor);
        self.hung_from(PageAnchor::new(anchor, placement, direction))
    }

    /// [`anchored`](Self::anchored), by a rectangle the caller moves.
    #[must_use]
    pub(crate) fn hung_from(mut self, anchor: PageAnchor) -> Self {
        self.modal = self.modal.anchored(anchor);
        self
    }

    /// Keep an [`anchored`](Self::anchored) page in the overlay, inside the
    /// window, though the window shows popups past its edge. A page that is
    /// not anchored is in the overlay anyway.
    #[must_use]
    pub fn inside_window(mut self) -> Self {
        self.modal = self.modal.inside_window();
        self
    }

    /// Name a dismissible barrier by another string of the
    /// [`WidgetsLocalizations`](crate::WidgetsLocalizations) in scope where it
    /// is built, as a menu's "Dismiss menu".
    #[must_use]
    pub(crate) fn barrier_name(mut self, name: BarrierName) -> Self {
        self.modal = self.modal.barrier_name(name);
        self
    }

    /// Wrap or replace the barrier, as a blur behind a dialog.
    ///
    /// `builder` gets the route's primary animation, which runs from 0 to 1
    /// as the popup enters and back as it leaves, and the barrier the popup
    /// built from [`barrier_color`](Self::barrier_color) and
    /// [`barrier_dismissible`](Self::barrier_dismissible), and returns the
    /// barrier to show. Returning a view that holds the given barrier keeps
    /// its dismissal, its semantics and its alert; one that drops it drops
    /// them too.
    /// While the popup is offstage the builder is not called and the barrier
    /// lets pointers through.
    ///
    /// ```
    /// use flui_widgets::prelude::*;
    /// use flui_widgets::{Padding, PopupRoute, Text};
    ///
    /// let route = PopupRoute::<()>::new(|_ctx, _animation, _secondary| {
    ///     Text::new("Saved").into_view().boxed()
    /// })
    /// .barrier_dismissible(true)
    /// .barrier_builder(|_ctx, _animation, barrier| {
    ///     Padding::all(8.0).child(barrier).into_view().boxed()
    /// });
    /// # let _ = route;
    /// ```
    #[must_use]
    pub fn barrier_builder<F>(mut self, builder: F) -> Self
    where
        F: Fn(&dyn BuildContext, &RouteAnimation, BoxedView) -> BoxedView + 'static,
    {
        self.modal = self.modal.barrier_builder(Rc::new(builder));
        self
    }

    /// The barrier colour. Absent, the barrier is invisible —
    /// but it still absorbs pointers.
    ///
    /// The colour fades in along the route's entrance and out along its exit.
    #[must_use]
    pub fn barrier_color(mut self, color: Color) -> Self {
        self.modal = self.modal.barrier_color(color);
        self
    }

    /// Whether the route keeps its state while covered; default `true`.
    #[must_use]
    pub fn maintain_state(mut self, maintain_state: bool) -> Self {
        self.modal = self.modal.maintain_state(maintain_state);
        self
    }

    /// The `result ?? current_result` fallback.
    #[must_use]
    pub fn with_current_result(mut self, result: T) -> Self {
        self.modal = self.modal.with_current_result(result);
        self
    }

    /// Replay `themes` around this popup's route subtree.
    #[must_use]
    pub(crate) fn with_captured_themes(
        mut self,
        themes: super::inherited_theme::CapturedThemes,
    ) -> Self {
        self.modal = self.modal.captured_themes(themes);
        self
    }
}

impl<T: 'static> PopupRoute<T> {
    /// See [`PageRoute::transition_handle`].
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn transition_handle(&self) -> super::transition_route::TransitionHandle {
        self.modal.transition_handle()
    }

    /// See [`PageRoute::modal_handle`].
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn modal_handle(&self) -> super::modal_route::ModalHandle {
        self.modal.handle()
    }
}

delegate_modal_route!(PopupRoute);
