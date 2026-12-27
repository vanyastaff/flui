//! [`Outlet`]: where a shell shows the entries of its run (ADR-0443 §2).

use std::any::type_name;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::CreationSite;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{BoxedView, BuildContextExt};

use super::routable::Routable;
use super::run::{ChildPageBuilder, OutletParts, OutletRefusal, RunLevel, RunScope};
use crate::layout::SizedBox;
use crate::navigator::lifecycle::Terminal;
use crate::navigator::{Navigator, NavigatorHandle, RouteAnimation, RouteTransitionsBuilder};

/// Shows the entries of the run its shell page stands for, one page per
/// entry, on a navigator of its own (ADR-0443 §2).
///
/// The outermost [`Router`](super::Router) owns the only stack. Consecutive
/// entries of one `#[nest]` variant with the same printed prefix form a
/// **run**, which the Router's navigator shows as one page, the run's
/// shell, built from the run's bottom entry by the Router's page function.
/// The `Outlet` the shell places shows the run's entries: its page function
/// builds each from the entry's child value. Pushing a value that continues
/// the top run adds a page here and leaves the shell; a pop of one of these
/// pages (its [`PageHandle`](crate::PageHandle), a swipe, Back) takes its
/// entry off the Router's stack.
///
/// A child type with `#[nest]` variants of its own forms runs inside the run:
/// each shows here as one shell page, whose `Outlet` shows that run's entries
/// in turn.
///
/// A `#[nest("/", branches)]` variant keeps a stack for each `#[nest]` variant
/// of its child, a tab each, say. Its run is of one of them at a time: this
/// shows that one's shell, whose own `Outlet` shows its pages. A navigation to
/// another branch keeps the stack it leaves; `go` or `push` to a branch's root
/// brings back the stack it was left with, and to a location inside it opens
/// that location instead, as a `push_for_result` does for its own page. The
/// pages of a branch that comes back are built
/// again.
///
/// `C` is the child route type of the `#[nest]` variant. An `Outlet<C>`
/// mounted under a run of another child type, or under no shell, shows
/// nothing and reports it once with `tracing::error!`, naming both types.
/// A second `Outlet` for one run shows nothing while the first shows the
/// run, and takes the run over when the first leaves.
/// A shell that mounts no `Outlet` by the end of the frame that first lays it
/// out is reported once too, unless one of another child type reported itself:
/// its run stays on the stack with no page shown.
///
/// ```
/// use flui_widgets::prelude::*;
/// use flui_widgets::{Nested, Outlet, Routable, Router, Text};
///
/// #[derive(Routable, Debug, Clone, PartialEq)]
/// enum AppRoute {
///     #[route("/")]
///     Home,
///     #[nest("/settings")]
///     Settings(Nested<SettingsRoute>),
/// }
///
/// #[derive(Routable, Debug, Clone, PartialEq)]
/// enum SettingsRoute {
///     #[route("/")]
///     Index,
///     #[route("/privacy")]
///     Privacy,
/// }
///
/// let router = Router::new(AppRoute::Home, |route: &AppRoute, _ctx| match route {
///     AppRoute::Home => Text::new("Home").boxed(),
///     AppRoute::Settings(_) => Outlet::new(|page: &SettingsRoute, _ctx| match page {
///         SettingsRoute::Index => Text::new("Settings").boxed(),
///         SettingsRoute::Privacy => Text::new("Privacy").boxed(),
///     })
///     .boxed(),
/// });
/// # let _ = router;
/// ```
pub struct Outlet<C: Routable> {
    page: Terminal<ChildPageBuilder<C>>,
    transitions: Option<RouteTransitionsBuilder>,
    transition_duration: Option<Duration>,
    site: CreationSite,
}

impl<C: Routable> Drop for Outlet<C> {
    fn drop(&mut self) {
        let page = self.page.withdraw();
        let transitions = Terminal::new(self.transitions.take());
        drop((page, transitions));
    }
}

impl<C: Routable> Clone for Outlet<C> {
    fn clone(&self) -> Self {
        Self {
            page: Terminal::new(Rc::clone(&self.page)),
            transitions: self.transitions.clone(),
            transition_duration: self.transition_duration,
            site: self.site,
        }
    }
}

impl<C: Routable> fmt::Debug for Outlet<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Outlet")
            .field("route_type", &type_name::<C>())
            .finish_non_exhaustive()
    }
}

impl<C: Routable> Outlet<C> {
    /// An outlet whose `page` builds the page of each entry of its run from
    /// the entry's child value.
    #[must_use]
    #[track_caller]
    pub fn new(page: impl Fn(&C, &dyn BuildContext) -> BoxedView + 'static) -> Self {
        Self {
            page: Terminal::new(Rc::new(page)),
            transitions: None,
            transition_duration: None,
            site: CreationSite::here(),
        }
    }

    /// Wrap each page in its entrance and exit transition, as
    /// [`Router::transitions`](super::Router::transitions) does for the
    /// Router's pages. A parent rebuild with new transitions reaches the
    /// pages placed with transitions.
    #[must_use]
    pub fn transitions(
        mut self,
        transitions: impl Fn(
            &dyn BuildContext,
            &RouteAnimation,
            &RouteAnimation,
            BoxedView,
        ) -> BoxedView
        + 'static,
    ) -> Self {
        self.transitions = Some(Rc::new(transitions));
        self
    }

    /// The transition duration of every page this outlet places. A page
    /// keeps the duration it was placed with.
    #[must_use]
    pub fn transition_duration(mut self, duration: Duration) -> Self {
        self.transition_duration = Some(duration);
        self
    }
}

impl<C: Routable> View for Outlet<C> {
    flui_view::__adopt_element!(flui_view::element::StatefulElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl<C: Routable> StatefulView for Outlet<C> {
    type State = OutletState<C>;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let navigator = NavigatorHandle::addressed(type_name::<C>(), ctx.build_phase());
        let parts = Rc::new(OutletParts {
            navigator: navigator.downgrade(),
            page: Terminal::new(Rc::new(RefCell::new(Rc::clone(&self.page)))),
            transitions: Terminal::new(Rc::new(RefCell::new(self.transitions.clone()))),
            transition_duration: Cell::new(self.transition_duration),
        });
        OutletState {
            navigator: Terminal::new(navigator),
            parts,
            registration: None,
            reported: Cell::new(false),
        }
    }
}

/// Persistent state for [`Outlet`]. Opaque: it is public only because
/// [`StatefulView::State`] names it.
pub struct OutletState<C: Routable> {
    /// The navigator the run's pages live on. The state keeps it; the
    /// Router reaches it through `parts`, which only names it.
    navigator: Terminal<NavigatorHandle>,
    parts: Rc<OutletParts<C>>,
    /// The run it shows or waits for.
    registration: Option<Rc<dyn RunLevel<C>>>,
    /// Whether this outlet has reported that it shows nothing.
    reported: Cell<bool>,
}

impl<C: Routable> fmt::Debug for OutletState<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutletState")
            .field("route_type", &type_name::<C>())
            .field("registered", &self.registration.is_some())
            .finish_non_exhaustive()
    }
}

impl<C: Routable> Drop for OutletState<C> {
    fn drop(&mut self) {
        self.unregister();
        let navigator = self.navigator.withdraw();
        drop(navigator);
    }
}

impl<C: Routable> OutletState<C> {
    fn unregister(&mut self) {
        if let Some(registration) = self.registration.take() {
            registration.unregister(&self.parts);
        }
    }

    /// Register for the run the nearest `RunScope` names, after leaving the
    /// one this outlet was registered for when the scope changed.
    fn attach(&mut self, ctx: &dyn LifecycleContext) {
        let scope = ctx.depend_on::<RunScope, _>(|scope| Rc::clone(&scope.data));
        let Some(scope) = scope else {
            self.unregister();
            self.report(format_args!(
                "an `Outlet<{}>` is mounted under no shell of a Router's run, and shows nothing",
                type_name::<C>()
            ));
            return;
        };
        // The level is an `Rc<dyn RunLevel<C>>` only for a run of child type
        // `C`, so the downcast alone decides; the scope's type names serve
        // the report.
        let level = scope.level.downcast_ref::<Rc<dyn RunLevel<C>>>().cloned();
        // The run is asked, not compared by key: the runs of two Routers may
        // have equal keys.
        if self.registration.is_some() && level.as_ref().is_some_and(|run| run.knows(&self.parts)) {
            return;
        }
        self.unregister();
        let Some(level) = level else {
            scope.mismatched.set(true);
            self.report(format_args!(
                "an `Outlet<{}>` is mounted under a run of `{}` (variant `{}`), and shows nothing",
                type_name::<C>(),
                scope.child_name,
                scope.variant
            ));
            return;
        };
        // Recorded before the run places anything: a page's code that panics
        // in it leaves an outlet that still hands the run back. Waiting
        // counts as registered, since the run hands itself to this outlet
        // when the one that shows it leaves.
        self.registration = Some(Rc::clone(&level));
        match level.register(&self.parts, ctx.rebuild_handle()) {
            Ok(()) => {}
            Err(OutletRefusal::Waiting) => {
                tracing::debug!(
                    outlet = type_name::<C>(),
                    variant = scope.variant,
                    "another `Outlet` shows this run; this one shows nothing until that one leaves"
                );
            }
            Err(OutletRefusal::NoRun) => self.registration = None,
        }
    }

    /// Report once why this outlet shows nothing.
    fn report(&self, reason: fmt::Arguments<'_>) {
        if self.reported.replace(true) {
            return;
        }
        tracing::error!(outlet = type_name::<C>(), "{reason}");
    }
}

impl<C: Routable> ViewState<Outlet<C>> for OutletState<C> {
    /// Find the run through the shell's scope and register for it: the
    /// build that follows seeds the run's pages on this outlet's navigator as
    /// it mounts, so a deep link opens every level in one frame.
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.attach(ctx);
    }

    /// Follow the scope if the outlet moved under another shell.
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.attach(ctx);
    }

    fn build(&self, _view: &Outlet<C>, _ctx: &dyn BuildContext) -> impl IntoView {
        let Some(registration) = self
            .registration
            .as_ref()
            .filter(|registration| registration.holds(&self.parts))
        else {
            return SizedBox::shrink().boxed();
        };
        registration.seed();
        crate::navigator::back_root::activation_bounds(
            &self.navigator,
            Navigator::new(NavigatorHandle::clone(&self.navigator)).boxed(),
        )
    }

    /// Take the new page function and transitions, and rebuild every page,
    /// as a Router does for its own.
    fn did_update_view(&mut self, _old_view: &Outlet<C>, new_view: &Outlet<C>) {
        // The replaced closures' captures are dropped with nothing borrowed.
        let page = self.parts.page.replace(Rc::clone(&new_view.page));
        let transitions = self.parts.transitions.replace(new_view.transitions.clone());
        let replaced = (Terminal::new(page), Terminal::new(transitions));
        self.parts
            .transition_duration
            .set(new_view.transition_duration);
        self.navigator.rebuild_pages();
        drop(replaced);
    }

    fn dispose(&mut self) {
        self.unregister();
    }
}
