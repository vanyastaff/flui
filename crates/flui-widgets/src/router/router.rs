//! [`Router`], [`RouterState`], and the state they share with a
//! [`RouterHandle`].

use flui_foundation::panic::{FirstPanic, catch};
use std::any::type_name;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::{BuildPhase, ChangeNotifier, CreationSite, IdMint};
use flui_scheduler::{AsyncDriver, FrameTiming, PostFrameHandle, TaskToken};
use flui_view::__runtime::{UrlOwnerRegistration, UrlOwnerSlot};
use flui_view::element::ElementKind;
use flui_view::navigation::{
    NavigationIntent, NavigationOp, NavigationRefused, RouteParseError, RoutePath, UrlOwner,
};
use flui_view::prelude::*;
use flui_view::{BoxedView, BuildContextExt, Signal, WriterSource};
use smallvec::SmallVec;

use crate::navigator::lifecycle::{RetiredValues, Terminal};
use crate::navigator::page_stack::{PageStack, PagesOf};

use super::blocker::{
    BlockedNavigation, BlockerCallback, BlockerCause, BlockerDecision, BlockerId, BlockerPredicate,
    RegisteredBlocker,
};
use super::guard::{Guard, GuardFn, Navigation, NavigationCause};
use super::handle::{RouterError, RouterHandle};
use super::level::{LevelHost, RootLevel, RouteValue};
use super::opening::{OpenedEntry, Opening, OpeningRoute};
use super::parked::ParkedEntries;
use super::placement::{EntryPage, Follows, OWN_TYPE, PagesInside, StartedRuns, entry_page};
use super::restore::Restore;
use super::routable::Routable;
use super::run::{EntryKey, EntryRoute, Keys, PageContents, RunKey, RunPath, RunRecord};
use super::stack_core::StackCore;
use crate::SizedBox;
use crate::navigator::awaited_result::AwaitedResult;
use crate::navigator::{
    Navigator, NavigatorHandle, NavigatorObserver, PageHandle, PageRoute, RouteAnimation, RouteId,
    RouteTransitionsBuilder, WeakNavigatorHandle,
};
use rustc_hash::FxHashMap;

/// Builds the page for one route value.
type PageBuilder<R> = Rc<dyn Fn(&R, &dyn BuildContext) -> BoxedView>;

/// Hears an inbound path no route matches.
type UnknownHook = Rc<dyn Fn(&RoutePath)>;

/// Navigation state as a value: a stack of `R`, whose top, printed through
/// [`Routable::to_path`], is the current location.
///
/// A `Router` builds a [`Navigator`] and places one [`PageRoute`] on it per
/// value in no run of its stack, and one per run of a `#[nest]` variant, whose
/// [`Outlet`](super::Outlet) shows the run's values (ADR-0443 §2), so page
/// transitions, heroes, `PopScope` and local
/// history work as they do on any navigator. Only `R` values enter that
/// navigator as pages; a dialog or menu is a pageless popup a page pushes
/// through its [`PageHandle`] (ADR-0330 §2).
///
/// Drive it with the [`RouterHandle`] that [`Router::of`] returns from a
/// descendant's build context.
///
/// ```
/// use flui_widgets::prelude::*;
/// use flui_view::navigation::{RouteParseError, RoutePath};
/// use flui_widgets::{Routable, Router, Text};
///
/// #[derive(Clone, PartialEq)]
/// enum AppRoute { Home, About }
///
/// impl Routable for AppRoute {
///     fn to_path(&self) -> RoutePath {
///         match self {
///             Self::Home => RoutePath::root(),
///             Self::About => RoutePath::root().join("about"),
///         }
///     }
///     fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
///         match path.as_str() {
///             "/" => Ok(Self::Home),
///             "/about" => Ok(Self::About),
///             _ => Err(RouteParseError::NoMatch { path: path.clone() }),
///         }
///     }
/// }
///
/// let router = Router::new(AppRoute::Home, |route: &AppRoute, _ctx| match route {
///     AppRoute::Home => Text::new("Home").into_view().boxed(),
///     AppRoute::About => Text::new("About").into_view().boxed(),
/// });
/// # let _ = router;
/// ```
///
/// # The presentation's URL
///
/// The outermost `Router` of a presentation's tree owns its URL (ADR-0330
/// §5): a location addressed to the presentation from outside its widgets,
/// such as a URL the platform opens for its window, is parsed with
/// [`Routable::from_path`] and applied to this stack, as Flutter's Router
/// applies what its route information provider reports. A path no route
/// matches is reported to [`on_unknown`](Self::on_unknown) and leaves the
/// stack unchanged. A `Router` inside another's page owns no URL: its stack
/// belongs to that page.
///
/// # Links
///
/// A link opens a page when the application declares what it opens in its
/// manifest, which `#[flui::main]` reads and `flui build` writes into each
/// platform's own manifest (ADR-0307):
///
/// ```toml
/// [package.metadata.flui.declares]
/// schema = 3
/// url-schemes = ["myapp"]
/// associated-domains = ["notes.example.com"]
/// ```
///
/// The page is the link's path, as Flutter and go_router read `uri.path`:
/// `myapp:///note/3` and `https://notes.example.com/note/3` open `/note/3`,
/// while `myapp://note/3` opens `/3`, its `note` being the host. A link that
/// launches the application opens this stack on it before the first frame,
/// with the pages below that [`Routable::back_stack`] gives; one that
/// reaches the running application goes to the window the system names,
/// else the one focused last, as a
/// [`RouterHandle::go`]. A scheme or domain the application did not declare
/// opens nothing.
pub struct Router<R: Routable> {
    /// The value the router opens on when nothing else is given, with the
    /// pages below it that its path derives.
    floor: Terminal<Rc<R>>,
    /// What it opens on instead.
    restore: Option<Restore<R>>,
    page: Terminal<PageBuilder<R>>,
    transitions: Option<RouteTransitionsBuilder>,
    transition_duration: Option<Duration>,
    on_unknown: Option<UnknownHook>,
    guard: Option<GuardFn<R>>,
    site: CreationSite,
}

impl<R: Routable> Drop for Router<R> {
    fn drop(&mut self) {
        let floor = self.floor.take_value();
        let others = (
            self.restore.take(),
            self.page.withdraw(),
            Terminal::new(self.transitions.take()),
            Terminal::new(self.on_unknown.take()),
            Terminal::new(self.guard.take()),
        );
        // Contained, so a floor whose destructor panics while a panic unwinds
        // does not abort (ADR-0281).
        let mut first = FirstPanic::new();
        first.contain(|| drop(floor));
        first.contain(|| drop(others));
        first.resume();
    }
}

impl<R: Routable> Clone for Router<R> {
    fn clone(&self) -> Self {
        Self {
            floor: Terminal::new(Rc::clone(&self.floor)),
            restore: self.restore.clone(),
            page: Terminal::new(Rc::clone(&self.page)),
            transitions: self.transitions.clone(),
            transition_duration: self.transition_duration,
            on_unknown: self.on_unknown.clone(),
            guard: self.guard.clone(),
            site: self.site,
        }
    }
}

/// Clones of `routes`, in order. A clone that panics retires the clones
/// already made instead of unwind-dropping them.
pub(super) fn clone_routes<'a, R: Clone + 'a>(
    routes: impl ExactSizeIterator<Item = &'a R>,
) -> Vec<R> {
    let mut cloned = RetiredValues(Vec::with_capacity(routes.len()));
    for route in routes {
        cloned.0.push(route.clone());
    }
    std::mem::take(&mut cloned.0)
}

/// `route` with the pages below it that its path derives, bottom to top:
/// `route` alone when the path does not parse back to it.
pub(super) fn stack_of<R: Routable>(route: &R) -> Vec<R> {
    let derived = R::back_stack(&route.to_path()).map(RetiredValues);
    if let Ok(mut stack) = derived
        && stack.0.last() == Some(route)
    {
        // The application's own value opens, not the one its path parses to:
        // it may hold what the path does not print.
        stack.0.push(route.clone());
        let parsed = stack.0.len() - 2;
        drop(stack.0.swap_remove(parsed));
        return std::mem::take(&mut stack.0);
    }
    vec![route.clone()]
}

/// The printed path of each of `routes`, in order: how `Debug` shows a stack.
pub(super) fn paths<'a, R: Routable + 'a>(routes: impl Iterator<Item = &'a R>) -> Vec<String> {
    routes.map(|route| route.to_path().to_string()).collect()
}

impl<R: Routable> fmt::Debug for Router<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Router")
            .field("route_type", &type_name::<R>())
            .field("floor", &self.floor.to_path().to_string())
            .field("restore", &self.restore)
            .finish_non_exhaustive()
    }
}

impl<R: Routable> Router<R> {
    /// A router opening on `floor`; `page` builds each route's page.
    ///
    /// It opens with the pages below `floor` that [`Routable::back_stack`]
    /// derives from its path, or on `floor` alone when that path does not
    /// parse back to it. A [`restore`](Self::restore) or a URL that launches
    /// the application replaces that stack, never the floor.
    ///
    /// The pages below are built and Back reaches them. A page a user may not
    /// see yet is kept off the stack by a [`guard`](Self::guard), whatever
    /// opens the router.
    #[must_use]
    #[track_caller]
    pub fn new(floor: R, page: impl Fn(&R, &dyn BuildContext) -> BoxedView + 'static) -> Self {
        Self {
            floor: Terminal::new(Rc::new(floor)),
            restore: None,
            page: Terminal::new(Rc::new(page)),
            transitions: None,
            transition_duration: None,
            on_unknown: None,
            guard: None,
            site: CreationSite::here(),
        }
    }

    /// A router opening at `location`, with the back-stack
    /// [`Routable::back_stack`] derives from it, so `/note/1` opens on `Home`
    /// with `Note 1` above it. Its floor is the bottom route of that stack.
    ///
    /// # Errors
    ///
    /// The [`RouteParseError`] `location` produced; no router is built.
    #[track_caller]
    pub fn from_location(
        location: &str,
        page: impl Fn(&R, &dyn BuildContext) -> BoxedView + 'static,
    ) -> Result<Self, RouteParseError> {
        let page: Terminal<PageBuilder<R>> = Terminal::new(Rc::new(page));
        let parsed = RoutePath::parse(location)?;
        let stack = Restore::new(R::back_stack(&parsed)?);
        let Some(floor) = stack.stack().first().cloned() else {
            return Err(RouteParseError::NoMatch { path: parsed });
        };
        Ok(Self {
            floor: Terminal::new(Rc::new(floor)),
            restore: Some(stack),
            page,
            transitions: None,
            transition_duration: None,
            on_unknown: None,
            guard: None,
            site: CreationSite::here(),
        })
    }

    /// Open on what `restore` holds, in place of the floor's stack: what
    /// [`RouterHandle::save`] read when the application last ran, so Back leads
    /// through the same pages it did then, and the branches not shown come back
    /// with their stacks. An empty stack changes nothing.
    ///
    /// Every route becomes a page, bottom to top, without a transition; the
    /// top is the location the router opens at.
    ///
    /// The cost grows with the stack: the first frame builds all `N` pages,
    /// those of the branches [`Branches`](super::Branches) keeps mounted
    /// included,
    /// and every covered page then stays mounted with its state, since a
    /// router's pages keep their state while covered
    /// ([`PageRoute::maintain_state`](crate::PageRoute::maintain_state)). An application that saves deep
    /// stacks may trim what it restores.
    #[must_use]
    pub fn restore(mut self, restore: Restore<R>) -> Self {
        if !restore.stack().is_empty() {
            let replaced = self.restore.replace(restore);
            drop(replaced);
        }
        self
    }

    /// The stack the router opens on, bottom to top; never empty.
    fn opening(&self) -> Opening<R> {
        match &self.restore {
            Some(restore) => restore.opening(),
            None => Opening::unrestored(stack_of(&**self.floor)),
        }
    }

    /// Wrap each page in its entrance and exit transition — the
    /// [`PageRoute::transitions`](crate::PageRoute::transitions) of every page on this router's stack. A
    /// parent rebuild with new transitions reaches the pages placed with
    /// transitions. Without them, a page adopts the ambient
    /// [`PageTransitions`](crate::PageTransitions) page builder, and keeps it.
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

    /// The [`PageRoute::transition_duration`](crate::PageRoute::transition_duration) of every page this router places.
    /// A page keeps the duration it was placed with: a parent rebuild with a
    /// new one reaches only the pages placed after it.
    #[must_use]
    pub fn transition_duration(mut self, duration: Duration) -> Self {
        self.transition_duration = Some(duration);
        self
    }

    /// Hear an inbound path no route matches: a URL the platform opened for
    /// the presentation whose URL this router owns. The stack is left as it
    /// is and the navigation is refused; the hook may navigate itself, to a
    /// not-found page for example. A parent rebuild with a new hook replaces
    /// it.
    #[must_use]
    pub fn on_unknown(mut self, hook: impl Fn(&RoutePath) + 'static) -> Self {
        self.on_unknown = Some(Rc::new(hook));
        self
    }

    /// Ask `guard` about each entry an edit adds, before the edit moves the
    /// stack (ADR-0443 §5): a push, a replacement, a [`go`](RouterHandle::go),
    /// a URL the platform opened, and the stack the router opens with. A pop
    /// adds none; a [`PopScope`](crate::PopScope) refuses that.
    ///
    /// Entries are asked about bottom to top, so a link to `/admin/users` asks
    /// about each page it opens. An entry that stays is not asked about again,
    /// even once the guard would refuse it, until
    /// [`recheck`](RouterHandle::recheck).
    ///
    /// The page at `/` is below every location. Refused or redirected under
    /// another entry it is left out, and the edit goes on with the rest: a
    /// signed-out application whose guard sends every page to `/login` opens on
    /// the sign-in alone. So a guard that sends `/` to a dashboard leaves the
    /// pages above it with neither below them; a route type that wants the
    /// dashboard there names it in [`Routable::back_stack`].
    ///
    /// An edit any other entry of which is refused moves nothing and answers
    /// [`RouterError::Refused`]; one redirected more than five times, or back
    /// to a location it was at, answers [`RouterError::RedirectLoop`].
    ///
    /// As the router mounts there is no stack to keep. The stack it opens with
    /// is cut below the first entry refused; when nothing is left below, or the
    /// redirects loop, the router opens on its floor, guarded the same way.
    /// A floor that is not admitted leaves the stack empty, over a blank page,
    /// until a navigation is admitted, and is reported.
    /// The stacks of the branches not shown, which a [`Restore`]
    /// brings, are asked about after it, each cut below its first entry not
    /// admitted, the page at `/` included.
    ///
    /// The guard of a router covers every `#[nest]` level under it: hand a
    /// child value to its own function and [`map`](Guard::map) the answer. It
    /// is synchronous and runs inside the edit, so an edit it makes itself is
    /// refused with [`RouterError::InGuard`]. A check that waits redirects to a
    /// page that waits, which calls [`recheck`](RouterHandle::recheck) or
    /// [`go`](RouterHandle::go) once it has the answer. A parent rebuild with a new guard replaces it, for the
    /// edits after it.
    ///
    /// ```
    /// # use std::{cell::Cell, rc::Rc}; use flui_widgets::prelude::*;
    /// # use flui_widgets::{Guard, Router, Text};
    /// #[derive(Routable, Debug, Clone, PartialEq)]
    /// enum AppRoute {
    ///     #[route("/")]
    ///     Home,
    ///     #[route("/login")]
    ///     Login,
    ///     #[route("/admin")]
    ///     Admin,
    /// }
    ///
    /// fn app(signed_in: Rc<Cell<bool>>) -> Router<AppRoute> {
    ///     Router::new(AppRoute::Home, |_, _| Text::new("a page").into_view().boxed()).guard(
    ///         move |navigation| match navigation.to() {
    ///             AppRoute::Admin if !signed_in.get() => Guard::Redirect(AppRoute::Login),
    ///             _ => Guard::Allow,
    ///         },
    ///     )
    /// }
    /// ```
    #[must_use]
    pub fn guard(mut self, guard: impl Fn(&Navigation<'_, R>) -> Guard<R> + 'static) -> Self {
        self.guard = Some(Rc::new(guard));
        self
    }

    /// A handle to the nearest ancestor `Router<R>`, Flutter's
    /// `GoRouter.of(context)` (ADR-0330 §3).
    /// Under the shell of a `#[nest]` variant, `R` being its child type, it is
    /// the handle of the shell's run instead (ADR-0443 §2).
    ///
    /// Call it in `build` and move the handle into the callbacks that
    /// navigate: a callback runs after the build, with no position in the
    /// tree, so it captures the owned handle where a Flutter callback keeps
    /// its context. The lookup registers a dependency on the router, so the
    /// widget rebuilds with the right handle if it moves under another one. A
    /// state that keeps a handle resolves it in `did_change_dependencies`.
    ///
    /// ```
    /// # use flui_widgets::prelude::*; use flui_widgets::{Router, Routable};
    /// fn open<R: Routable>(ctx: &dyn BuildContext, route: R) -> impl Fn() + 'static {
    ///     let router = Router::<R>::of(ctx);
    ///     move || {
    ///         if let Ok(router) = &router {
    ///             let _ = router.push(route.clone());
    ///         }
    ///     }
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`RouterError::NoRouter`] when no `Router<R>` is above `ctx`.
    pub fn of(ctx: &dyn BuildContext) -> Result<RouterHandle<R>, RouterError> {
        ctx.depend_on::<RouterScope<R>, _>(|scope| RouterHandle::new(Rc::clone(&scope.core)))
            .ok_or(RouterError::NoRouter {
                route_type: type_name::<R>(),
            })
    }
}

/// Provides the stack a [`Router::of`] lookup below it drives: a router's
/// own, or, around a shell, its run's (ADR-0443 §2).
pub(super) struct RouterScope<R: Routable> {
    core: Rc<dyn StackCore<R>>,
    child: Terminal<BoxedView>,
}

impl<R: Routable> RouterScope<R> {
    pub(super) fn new(core: Rc<dyn StackCore<R>>, child: BoxedView) -> Self {
        Self {
            core,
            child: Terminal::new(child),
        }
    }

    pub(super) fn core(&self) -> Rc<dyn StackCore<R>> {
        Rc::clone(&self.core)
    }
}

impl<R: Routable> Clone for RouterScope<R> {
    fn clone(&self) -> Self {
        Self::new(Rc::clone(&self.core), self.child.clone())
    }
}

impl<R: Routable> Drop for RouterScope<R> {
    fn drop(&mut self) {
        let child = self.child.withdraw();
        drop(child);
    }
}

impl<R: Routable> InheritedView for RouterScope<R> {
    type Data = Rc<dyn StackCore<R>>;

    fn data(&self) -> &Self::Data {
        &self.core
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    /// A router's element, and a shell page, keep one stack for their life,
    /// so this compares the same one to itself; identity, not structure, is
    /// what a dependent's handle names.
    fn update_should_notify(&self, old: &Self) -> bool {
        !Rc::ptr_eq(&self.core, &old.core)
    }
}

impl<R: Routable> View for RouterScope<R> {
    flui_view::__adopt_element!(flui_view::element::InheritedElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::inherited(self)
    }
}

impl<R: Routable> View for Router<R> {
    flui_view::__adopt_element!(flui_view::element::StatefulElement<Self>);

    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl<R: Routable> StatefulView for Router<R> {
    type State = RouterState<R>;

    /// The state is born with its build phase and, when this is the
    /// presentation's outermost router, its place in the presentation's
    /// URL-owner slot.
    ///
    /// The router that becomes the URL owner first opens on the location of a
    /// URL the platform opened before the first frame, if there is one: the
    /// stack [`Routable::back_stack`] derives from it stands in for the restored
    /// one or the floor's. A location no route matches keeps those and reaches
    /// [`on_unknown`](Router::on_unknown) after the frame, where the hook may
    /// navigate.
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let slot = url_slot(ctx);
        let opened = slot.as_ref().and_then(UrlOwnerSlot::take_initial);
        let given = if self.restore.is_some() {
            NavigationCause::Restore
        } else {
            NavigationCause::Floor
        };
        let (opening, cause, unknown) = match opened.map(|path| (R::back_stack(&path), path)) {
            Some((Ok(stack), _)) if !stack.is_empty() => {
                let opening = Opening::unrestored(stack);
                (opening, NavigationCause::Link, None)
            }
            Some((_, path)) => (self.opening(), given, Some(path)),
            None => (self.opening(), given, None),
        };
        let mut state = RouterState::new(
            self,
            opening,
            ctx.build_phase(),
            slot,
            Some((ctx.signal(0_u64), ctx.writer_source())),
        );
        let given = std::mem::replace(&mut state.opening, Opening::unrestored(Vec::new()));
        let Opening { mut routes, parked } = given;
        let routes = std::mem::take(&mut routes.0);
        state.opening.routes.0 = state
            .shared
            .admit_opening(routes, cause, || stack_of(&**self.floor));
        state.opening.parked = state.shared.admit_parked(parked, &state.opening.routes.0);
        if let Some(path) = unknown {
            state.report_unopened(path, ctx.post_frame_handle());
        }
        state
    }
}

/// The URL-owner slot a router registers into: its presentation's, unless it
/// sits in a page of another router, whose URL is owned already. A page is a
/// route's scope, so the check costs the tree no scope of its own.
fn url_slot(ctx: &dyn LifecycleContext) -> Option<UrlOwnerSlot> {
    if PageHandle::of(ctx).is_some() {
        return None;
    }
    ctx.url_owner()
}

impl<R: Routable> RouterState<R> {
    /// The state of `router`: its shared stack, observer and a copy of its
    /// opening stack, registered as the URL owner of `url_slot` when there
    /// is one.
    fn new(
        router: &Router<R>,
        opening: Opening<R>,
        build_phase: BuildPhase,
        url_slot: Option<UrlOwnerSlot>,
        stack_reactivity: Option<(Signal<u64>, WriterSource)>,
    ) -> Self {
        let (stack_signal, stack_writer) = match stack_reactivity {
            Some((signal, writer)) => (Some(signal), Some(writer)),
            None => (None, None),
        };
        let navigator = NavigatorHandle::addressed(type_name::<R>(), build_phase.clone());
        let shared = Rc::new_cyclic(|this| RouterShared {
            this: Weak::clone(this),
            navigator: navigator.downgrade(),
            stack: RefCell::new(Vec::new()),
            pages: RefCell::new(FxHashMap::default()),
            parked_entries: RefCell::new(Vec::new()),
            runs: RefCell::new(FxHashMap::default()),
            left_inside: RefCell::new(Vec::new()),
            results: RefCell::new(Vec::new()),
            keys: Keys::default(),
            page: Terminal::new(Rc::new(RefCell::new(Rc::clone(&router.page)))),
            transitions: Terminal::new(Rc::new(RefCell::new(router.transitions.clone()))),
            transition_duration: Cell::new(router.transition_duration),
            mounted: Cell::new(false),
            editing: Cell::new(0),
            build_phase,
            announcer: StackAnnouncer::default(),
            stack_signal,
            stack_signal_rev: Cell::new(0),
            signal_told: RefCell::new(Vec::new()),
            stack_writer: Terminal::new(stack_writer),
            blockers: RefCell::new(Vec::new()),
            blocker_ids: IdMint::default(),
            suppress_nav_blocker: Cell::new(0),
            on_unknown: RefCell::new(router.on_unknown.clone()),
            floor: Terminal::new(Rc::clone(&router.floor)),
            guard: RefCell::new(router.guard.clone()),
            deciding: Cell::new(false),
            unknown_depth: Cell::new(0),
            first_shells_popping: Cell::new(0),
            outer_follows: Cell::new(Follows::InStep),
        });
        let observer = shared.observer();
        let url_owner: Rc<dyn UrlOwner> = Rc::new(RouterUrlOwner {
            shared: Rc::downgrade(&shared),
            published: RefCell::new(None),
        });
        let url = url_slot.map(|slot| slot.register(&url_owner));
        RouterState {
            shared: Terminal::new(shared),
            navigator: Terminal::new(navigator),
            observer: Terminal::new(observer),
            url_owner,
            url,
            opening,
        }
    }
}

/// Tell a router's `on_unknown` hook of a cold-start location no route
/// matched, after the frame that mounted the router.
fn report_unknown<R: Routable>(
    (shared, path): (Weak<RouterShared<R>>, RoutePath),
    _timing: &FrameTiming,
) {
    if let Some(shared) = shared.upgrade() {
        drop(RouterUrlOwner::unknown(&shared, path));
    }
}

/// Persistent state for [`Router`]. Opaque: it is public only because
/// [`StatefulView::State`] names it.
pub struct RouterState<R: Routable> {
    shared: Terminal<Rc<RouterShared<R>>>,
    /// The navigator the pages live on. The state keeps it, and the shared
    /// state only names it: a handle a page or popup captures reaches the
    /// shared state, which the navigator's history must not keep alive.
    navigator: Terminal<NavigatorHandle>,
    observer: Terminal<Rc<dyn NavigatorObserver>>,
    /// What the presentation's URL-owner slot reaches this router through.
    url_owner: Rc<dyn UrlOwner>,
    /// This router's place in its presentation's URL-owner slot; `None` for a
    /// router nested in another's page, or one mounted outside a runtime.
    url: Option<UrlOwnerRegistration>,
    /// Seeded in `init_state`, which receives no view.
    opening: Opening<R>,
}

impl<R: Routable> fmt::Debug for RouterState<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let routes = self.shared.routes();
        f.debug_struct("RouterState")
            .field("stack", &paths(routes.0.iter().map(|route| &**route)))
            .finish_non_exhaustive()
    }
}

impl<R: Routable> Drop for RouterState<R> {
    fn drop(&mut self) {
        let shared = self.shared.withdraw();
        let navigator = self.navigator.withdraw();
        let observer = self.observer.withdraw();
        let opening = std::mem::replace(&mut self.opening, Opening::unrestored(Vec::new()));
        drop((shared, navigator, observer, opening));
    }
}

impl<R: Routable> RouterState<R> {
    /// Report `path`, the location of a URL the platform opened before the
    /// first frame that no route matches, to `on_unknown` after the frame,
    /// where a navigation from the hook is not refused as one from a build.
    fn report_unopened(&self, path: RoutePath, post_frame: Option<PostFrameHandle>) {
        let report = (Rc::downgrade(&*self.shared), path);
        let queued =
            post_frame.map(|handle| handle.schedule_or_return(report, report_unknown::<R>));
        if !matches!(queued, Some(Ok(()))) {
            tracing::warn!(
                "a URL opened before the first frame matches no route, and no frame is left to \
                 tell `on_unknown`"
            );
        }
    }

    /// Seed each value of the opening stack as a page, bottom to top.
    ///
    /// Pages seeded before a failure (a route-identity refusal, a panicking
    /// page builder) stay committed; the value being seeded and the unseeded
    /// tail are destroyed normally by the unwind (ADR-0281).
    ///
    /// A value that continues the run below it gets no page here: the run's
    /// `Outlet` places it when it registers, in the frame that builds the
    /// shell.
    ///
    /// With no value, which is a floor the guard does not admit, a blank page
    /// stands in for the first entry an edit adds.
    fn seed_opening_pages(&mut self) {
        let Opening { mut routes, parked } =
            std::mem::replace(&mut self.opening, Opening::unrestored(Vec::new()));
        if routes.0.is_empty() {
            let id = self.navigator.seed_page(blank_route());
            self.shared
                .pages
                .borrow_mut()
                .insert(id, PageContents::Blank);
            return;
        }
        let mut opened: Vec<OpenedEntry<R>> = Vec::with_capacity(routes.0.len());
        for OpeningRoute { route, at, starts } in std::mem::take(&mut routes.0) {
            let below = self.shared.top_entry();
            let mut started = StartedRuns::new();
            let runs = self
                .shared
                .runs_for(&route, below.as_ref(), &[], starts, &mut started);
            let entry = RouterEntry {
                key: self.shared.keys.entry(),
                route: Rc::new(route),
                runs,
                revision: 0,
            };
            let continues = below
                .as_ref()
                .is_some_and(|below| entry.shared_depth(below) > 0);
            let page = (!continues).then(|| {
                let page_contents = entry.page_at(0);
                let page = self.shared.level_page(None, page_contents, &entry.route);
                (page_contents, page)
            });
            if let Some((page_contents, page)) = page {
                let id = self.navigator.seed_page(page);
                self.shared.pages.borrow_mut().insert(id, page_contents);
            }
            self.shared.stack.borrow_mut().push(entry.clone());
            opened.push((at, entry));
            self.shared.runs.borrow_mut().extend(started);
        }
        self.shared.park_opening(parked, &opened);
    }
}

/// The page the outer navigator shows while the stack is empty. It takes no
/// time to cover what was there.
pub(super) fn blank_route() -> EntryPage {
    let blank = Rc::new(|_: &dyn BuildContext, _: &_, _: &_| SizedBox::shrink().boxed());
    PageRoute::from_builders(blank, None).transition_duration(Duration::ZERO)
}

impl<R: Routable> ViewState<Router<R>> for RouterState<R> {
    /// Observe the navigator before it mounts, so every pop it makes — from
    /// this router's handle, the facade, a back gesture or a barrier — reaches
    /// the stack; then seed the opening pages, which the navigator flushes
    /// once when it mounts.
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.shared.mounted.set(true);
        self.navigator.add_observer(Rc::clone(&self.observer));
        self.navigator
            .set_pages_of(PagesOf::Stack(self.shared.page_stack()));
        self.seed_opening_pages();
        self.shared.refresh_first_shell();
        // The stack it opens on is not a change.
        let initial_keys = self.shared.entry_keys();
        self.shared
            .signal_told
            .borrow_mut()
            .clone_from(&initial_keys);
        let announcer = &self.shared.announcer;
        *announcer.driver.borrow_mut() = ctx.async_driver();
        *announcer.told.borrow_mut() = initial_keys;
        // An unmounted router tells nobody again. Its queued delivery and its
        // listeners go at the unmount, not with the shared state: a listener
        // that holds a handle would keep that state, and so itself, alive.
        // The delivery goes first, so a listener capture's `Drop` that panics
        // leaves nothing queued.
        let shared = Rc::downgrade(&*self.shared);
        ctx.on_unmount(Box::new(move || {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let delivery = shared.announcer.delivery.borrow_mut().take();
            drop(delivery);
            // The concrete owner's clear: the router's listeners go at the
            // unmount, and the channel stays open for a later remount.
            shared.announcer.notifier.remove_all_listeners();
        }))
        .forget();
    }

    /// Follow the presentation's URL-owner slot if the router moved: leave
    /// the old slot, then join the new one.
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let slot = url_slot(ctx);
        let unchanged = match (&self.url, &slot) {
            (Some(registration), Some(slot)) => registration.is_in(slot),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        drop(self.url.take());
        self.url = slot.map(|slot| slot.register(&self.url_owner));
    }

    fn build(&self, _view: &Router<R>, _ctx: &dyn BuildContext) -> impl IntoView {
        let core: Rc<dyn StackCore<R>> = Rc::<RouterShared<R>>::clone(&self.shared);
        RouterScope::new(
            core,
            crate::navigator::back_root::activation_bounds(
                &self.navigator,
                Navigator::new(NavigatorHandle::clone(&self.navigator)).boxed(),
            ),
        )
    }

    /// Take the new page builder and transitions, and rebuild every page so a
    /// parent rebuild or hot reload reaches the pages already on the stack. A
    /// new transition duration reaches only the pages placed afterwards: a
    /// page's animation controller is made with its duration. A new floor or
    /// restored stack is ignored after mount.
    fn did_update_view(&mut self, _old_view: &Router<R>, new_view: &Router<R>) {
        // The replaced closures' captures are dropped with nothing borrowed.
        let page = self.shared.page.replace(Rc::clone(&new_view.page));
        let transitions = self
            .shared
            .transitions
            .replace(new_view.transitions.clone());
        self.shared
            .transition_duration
            .set(new_view.transition_duration);
        let old_hook = self.shared.on_unknown.replace(new_view.on_unknown.clone());
        let guard = self.shared.guard.replace(new_view.guard.clone());
        self.navigator.rebuild_pages();
        drop((
            Terminal::new(page),
            Terminal::new(transitions),
            Terminal::new(old_hook),
            Terminal::new(guard),
        ));
    }

    /// Leave the URL-owner slot with the tree, so a sibling router still
    /// mounted takes the URL at once.
    fn dispose(&mut self) {
        self.shared.mounted.set(false);
        drop(self.url.take());
        self.navigator.remove_observer(&self.observer);
        self.navigator.set_pages_of(PagesOf::Released);
        // The entries stay for a handle to read, but their results end with the
        // tree: no page is left to pop. Held over the drop below, whose panic
        // then loses none of them.
        let results = std::mem::take(&mut *self.shared.results.borrow_mut());
        let _results = RouterRetiredValues(results.into_iter().map(|(_, result)| result).collect());
        // The page and the transition builders, the hook and the guard may hold
        // a handle to this router, which would keep its shared state alive past
        // the unmount; they are retired here, out of their cells, rather than
        // with the shared state.
        let blank: PageBuilder<R> = Rc::new(|_, _| SizedBox::shrink().boxed());
        drop((
            Terminal::new(self.shared.page.replace(blank)),
            Terminal::new(self.shared.transitions.take()),
            Terminal::new(self.shared.on_unknown.take()),
            Terminal::new(self.shared.guard.take()),
        ));
    }
}

/// One entry of the router's stack (ADR-0443 §2).
pub(super) struct RouterEntry<R> {
    pub(super) key: EntryKey,
    /// Shared so a reader can hold the route past the stack's borrow and run
    /// user code on it (`Clone`, `to_path`) there: see
    /// [`RouterShared::routes`].
    pub(super) route: Rc<R>,
    /// The runs that hold this entry, outermost first; empty for an entry
    /// the outer navigator shows as a page of its own.
    pub(super) runs: RunPath,
    /// Incremented on in-place `#[query]` updates so listeners and reactive
    /// watchers observe the updated route even though `key` stays the same.
    pub(super) revision: u64,
}

impl<R> RouterEntry<R> {
    /// What the navigator at `depth` shows for this entry: the shell of the
    /// run that starts there, or the entry itself. The outer navigator is at
    /// depth 0, and the one of an `Outlet` at its run's depth.
    pub(super) fn page_at(&self, depth: usize) -> PageContents {
        self.runs
            .get(depth)
            .map_or(PageContents::Entry(self.key), |&run| {
                PageContents::Shell(run)
            })
    }

    /// How many runs hold both this entry and `other`: those of the levels
    /// above them, outermost first.
    pub(super) fn shared_depth(&self, other: &Self) -> usize {
        self.runs
            .iter()
            .zip(&other.runs)
            .take_while(|(run, other)| run == other)
            .count()
    }
}

impl<R> Clone for RouterEntry<R> {
    /// The same entry: its key, its shared route, its runs, and its revision.
    /// Runs no user code.
    fn clone(&self) -> Self {
        Self {
            key: self.key,
            route: Rc::clone(&self.route),
            runs: self.runs.clone(),
            revision: self.revision,
        }
    }
}

/// Outgoing route values are retired without a stack borrow, each under
/// containment: a failing destructor does not skip the rest, and the first
/// failure is raised (ADR-0281 §3).
pub(super) struct RouterRetiredValues<T>(pub(super) Vec<T>);

impl<T> Drop for RouterRetiredValues<T> {
    fn drop(&mut self) {
        crate::retirement::retire_values(std::mem::take(&mut self.0));
    }
}

/// What a [`RouterState`] and every [`RouterHandle`] to it share.
pub(super) struct RouterShared<R: Routable> {
    /// This state, for the scopes of the shells it builds.
    pub(super) this: Weak<Self>,
    /// The outer navigator, addressed so its facade refuses pages that are
    /// not `R`.
    pub(super) navigator: WeakNavigatorHandle,
    /// The entries, bottom to top. Popups are not here. Empty while mounted
    /// only when the guard admitted nothing to open, and then until an edit
    /// adds the first.
    pub(super) stack: RefCell<Vec<RouterEntry<R>>>,
    /// What each page of this router shows, on the outer navigator and on
    /// every `Outlet`'s: the only record of it. A page leaves it when its
    /// navigator pops or removes it, or when the edit that replaces it
    /// commits.
    pub(super) pages: RefCell<FxHashMap<RouteId, PageContents>>,
    /// The entries of the branches a branched run of the stack does not show.
    pub(super) parked_entries: RefCell<Vec<ParkedEntries<R>>>,
    /// The runs the stack and the parked entries hold, each with the `Outlet`
    /// registered for it.
    pub(super) runs: RefCell<FxHashMap<RunKey, RunRecord>>,
    /// What is inside each shell an edit took every entry from, until an
    /// edit after the shell has left: their scopes hear it with those of the
    /// shell. Weak, as an `Outlet` owns its navigator.
    pub(super) left_inside: RefCell<Vec<(RouteId, PagesInside)>>,
    /// The result each entry pushed for one owns, completed once the entry
    /// has left the stack and is not parked.
    pub(super) results: RefCell<Vec<(EntryKey, Box<dyn AwaitedResult>)>>,
    pub(super) keys: Keys,
    /// Shared with every page's builder, so a new builder reaches pages
    /// already on the stack.
    pub(super) page: Terminal<Rc<RefCell<PageBuilder<R>>>>,
    /// Shared with every page's transitions, as `page` is.
    pub(super) transitions: Terminal<Rc<RefCell<Option<RouteTransitionsBuilder>>>>,
    /// Read when a page is placed; a page keeps the duration it was placed
    /// with.
    pub(super) transition_duration: Cell<Option<Duration>>,
    pub(super) mounted: Cell<bool>,
    /// The UI runtime's build phase, bound when the router's state is born: an edit
    /// made while it builds is refused (ADR-0330 §3).
    pub(super) build_phase: BuildPhase,
    /// How many edits are running: a navigation addressed to the presentation
    /// that arrives inside one is refused as busy rather than nested in it.
    pub(super) editing: Cell<usize>,
    /// Tells the listeners of every [`RouterHandle`] of stack changes.
    pub(super) announcer: StackAnnouncer,
    /// Reactive signal bumped on every committed stack change (including
    /// in-place query updates), read by [`RouterHandle::watch`].
    pub(super) stack_signal: Option<Signal<u64>>,
    stack_signal_rev: Cell<u64>,
    /// Synchronous `(EntryKey, revision)` baseline last published to
    /// `stack_signal`, tracked independently of async `announcer.told`.
    signal_told: RefCell<Vec<(EntryKey, u64)>>,
    stack_writer: Terminal<Option<WriterSource>>,
    /// Active [`NavigationBlocker`](super::NavigationBlocker) registrations.
    pub(super) blockers: RefCell<Vec<RegisteredBlocker>>,
    blocker_ids: IdMint<NonZeroU64>,
    /// Nesting counter suppressing navigator-seam blocker re-checks when a
    /// `RouterHandle` edit already consulted blockers.
    suppress_nav_blocker: Cell<usize>,
    /// Hears an inbound path no route matches.
    on_unknown: RefCell<Option<UnknownHook>>,
    /// Decides the entries an edit adds.
    pub(super) guard: RefCell<Option<GuardFn<R>>>,
    /// The value the router was made with: what a [`recheck`](Self::recheck)
    /// that admits nothing of the stack opens.
    pub(super) floor: Terminal<Rc<R>>,
    /// Whether the guard runs now: an edit is refused inside it.
    pub(super) deciding: Cell<bool>,
    /// Active nesting depth of `on_unknown` hook invocations, bounded so a
    /// hook that redirects to an unknown path cannot recurse indefinitely.
    unknown_depth: Cell<u8>,
    /// How many shells of the bottom entry have an entry to go back to, as the
    /// pages that show them were last told.
    first_shells_popping: Cell<usize>,
    /// How the outer navigator follows the entries, as `RunRecord::follows`
    /// says of a run's.
    pub(super) outer_follows: Cell<Follows>,
}

/// One running edit of a router, counted while it lives: see
/// [`RouterShared::editing`]. It ends on every exit, an unwind included.
pub(super) struct Editing<'a>(&'a Cell<usize>);

impl<'a> Editing<'a> {
    pub(super) fn begin(count: &'a Cell<usize>) -> Self {
        // One count per nested edit on this thread's stack, so it cannot
        // reach `usize::MAX`.
        count.set(count.get() + 1);
        Self(count)
    }
}

impl Drop for Editing<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// What a presentation's URL-owner slot reaches a router through: it parses
/// the intent's path into `R` and applies it as the router's own handle does.
struct RouterUrlOwner<R: Routable> {
    shared: Weak<RouterShared<R>>,
    /// What [`stack`](UrlOwner::stack) answered last, kept so that a frame that moved nowhere
    /// neither runs a route's `to_path` nor allocates.
    published: RefCell<Option<PublishedStack>>,
}

/// The locations a router last published, and the entries they are the locations of. A route
/// prints again only once an entry, or its revision, is another.
struct PublishedStack {
    entries: Vec<(EntryKey, u64)>,
    locations: Rc<[RoutePath]>,
}

impl<R: Routable> RouterUrlOwner<R> {
    /// Tell the router's `on_unknown` hook of `path` and refuse it. The hook
    /// runs with nothing borrowed, so it may navigate up to `MAX_UNKNOWN_REDIRECTS`
    /// nested unknown redirects.
    fn unknown(shared: &RouterShared<R>, path: RoutePath) -> NavigationRefused {
        const MAX_UNKNOWN_REDIRECTS: u8 = 8;
        struct DepthGuard<'a>(&'a Cell<u8>);
        impl Drop for DepthGuard<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get().saturating_sub(1));
            }
        }
        let depth = shared.unknown_depth.get();
        if depth >= MAX_UNKNOWN_REDIRECTS {
            return NavigationRefused::NoMatch(path);
        }
        shared.unknown_depth.set(depth + 1);
        let _guard = DepthGuard(&shared.unknown_depth);
        let hook = shared.on_unknown.borrow().clone();
        if let Some(hook) = hook {
            hook(&path);
        }
        NavigationRefused::NoMatch(path)
    }

    /// The refusal for an edit the handle refused.
    fn refused(
        shared: &RouterShared<R>,
        error: RouterError,
        attempted: Option<RoutePath>,
    ) -> NavigationRefused {
        match error {
            RouterError::DuringBuild | RouterError::InGuard => NavigationRefused::Busy,
            RouterError::Refused { to } => NavigationRefused::Refused(to),
            RouterError::Blocked => NavigationRefused::Refused(
                attempted
                    .or_else(|| shared.top_location())
                    .unwrap_or_else(RoutePath::root),
            ),
            RouterError::RedirectLoop { chain } => NavigationRefused::RedirectLoop(chain),
            // A handle edit parses nothing but `go`'s location, which
            // `navigate` reports as unknown before it gets here; only a run's
            // handle is refused as `NotCurrent`, and only a call that names a
            // type as `ResultType`.
            RouterError::Parse(_)
            | RouterError::Disposed
            | RouterError::NoRouter { .. }
            | RouterError::NotCurrent
            | RouterError::ResultType { .. } => NavigationRefused::NoUrlOwner,
        }
    }
}

/// Why an intent was not applied, before the unknown-path hook is told.
enum Refusal {
    /// No route matches the path: `on_unknown` hears of it.
    Unknown(RoutePath),
    /// The handle refused the edit.
    Edit(RouterError, Option<RoutePath>),
    /// Refused as it stands.
    Refused(NavigationRefused),
}

impl<R: Routable> UrlOwner for RouterUrlOwner<R> {
    fn navigate(&self, intent: NavigationIntent) -> Result<(), NavigationRefused> {
        let Some(shared) = self.shared.upgrade() else {
            return Err(NavigationRefused::NoUrlOwner);
        };
        if shared.editing.get() > 0 {
            return Err(NavigationRefused::Busy);
        }
        let NavigationIntent { op, .. } = intent;
        let applied = {
            // One edit covers the parse and the change, so a parser that
            // navigates again is `Busy`; it ends before `on_unknown` runs, so
            // the hook may redirect.
            let _editing = shared
                .editable()
                .map_err(|err| Self::refused(&shared, err, None))?;
            match op {
                NavigationOp::Push(path) => match R::from_path(&path) {
                    Ok(route) => shared
                        .push(Rc::new(route), None, None)
                        .map_err(|error| Refusal::Edit(error, Some(path))),
                    Err(_) => Err(Refusal::Unknown(path)),
                },
                NavigationOp::Replace(path) => match R::from_path(&path) {
                    Ok(route) => shared
                        .replace(Rc::new(route), None)
                        .map_err(|error| Refusal::Edit(error, Some(path))),
                    Err(_) => Err(Refusal::Unknown(path)),
                },
                NavigationOp::Go(path) => {
                    shared
                        .go_path(&path, NavigationCause::Link)
                        .map_err(|error| match error {
                            RouterError::Parse(_) => Refusal::Unknown(path),
                            other => Refusal::Edit(other, Some(path)),
                        })
                }
                // The Back key's path, the descent from this Back root
                // (ADR-0443 §3): a `PopScope` that refuses keeps its page and
                // the pop counts as handled; the last page is
                // left to the platform.
                NavigationOp::Pop => match shared.navigator() {
                    Ok(navigator) if crate::navigator::back_root::take_back(&navigator, true) => {
                        Ok(())
                    }
                    Ok(_) => Err(Refusal::Refused(NavigationRefused::NothingToPop)),
                    Err(error) => Err(Refusal::Edit(error, None)),
                },
                // An operation added after this router was written has
                // nothing here that applies it.
                _ => Err(Refusal::Refused(NavigationRefused::NoUrlOwner)),
            }
        };
        applied.map_err(|refusal| match refusal {
            Refusal::Unknown(path) => Self::unknown(&shared, path),
            Refusal::Edit(error, attempted) => Self::refused(&shared, error, attempted),
            Refusal::Refused(refused) => refused,
        })
    }

    fn stack(&self) -> Option<Rc<[RoutePath]>> {
        let shared = self.shared.upgrade()?;
        if let Some(published) = &*self.published.borrow()
            && all_keys(&shared.stack.borrow(), &[]).eq(published.entries.iter().copied())
        {
            return Some(Rc::clone(&published.locations));
        }
        // `to_path` is the route's and may drive this router: it runs with nothing borrowed, and
        // what it prints is kept for the entries it was asked of.
        let entries = shared.entries();
        let locations: Rc<[RoutePath]> = entries
            .0
            .iter()
            .map(|entry| entry.route.to_path())
            .collect();
        self.published.replace(Some(PublishedStack {
            entries: all_keys(&entries.0, &[]).collect(),
            locations: Rc::clone(&locations),
        }));
        Some(locations)
    }
}

/// Tells a router's listeners of committed stack changes, one delivery at a
/// time on the UI runtime's tasks.
#[derive(Default)]
pub(super) struct StackAnnouncer {
    pub(super) notifier: ChangeNotifier,
    /// The entries (and their revisions) the listeners were last told of.
    told: RefCell<Vec<(EntryKey, u64)>>,
    /// Whether a delivery is queued and has not started yet.
    queued: Cell<bool>,
    /// Where deliveries run; set when the router mounts.
    driver: RefCell<Option<AsyncDriver>>,
    /// The latest delivery's task.
    delivery: RefCell<Option<TaskToken>>,
}

impl<R: Routable> Drop for RouterShared<R> {
    fn drop(&mut self) {
        self.mounted.set(false);
        let stack = RetiredValues(std::mem::take(self.stack.get_mut()));
        let parked_entries = std::mem::take(self.parked_entries.get_mut()).into_iter();
        let parked = RetiredValues(
            parked_entries
                .flat_map(|run| run.entries)
                .collect::<Vec<_>>(),
        );
        let runs = RetiredValues(
            std::mem::take(self.runs.get_mut())
                .into_values()
                .collect::<Vec<RunRecord>>(),
        );
        let results = RetiredValues(std::mem::take(self.results.get_mut()));
        let page = self.page.withdraw();
        let transitions = self.transitions.withdraw();
        let delivery = self.announcer.delivery.get_mut().take();
        let stack_writer = self.stack_writer.withdraw();
        let blockers = RetiredValues(std::mem::take(self.blockers.get_mut()));
        let on_unknown = Terminal::new(self.on_unknown.get_mut().take());
        let guard = Terminal::new(self.guard.get_mut().take());
        let floor = self.floor.withdraw();
        drop((
            stack,
            parked,
            runs,
            results,
            page,
            transitions,
            delivery,
            stack_writer,
            blockers,
            on_unknown,
            guard,
            floor,
        ));
    }
}

impl<R: Routable> RouterShared<R> {
    /// The navigator the pages live on, while its router state keeps it.
    ///
    /// # Errors
    ///
    /// [`RouterError::Disposed`] once the router state, and with it the
    /// navigator, is gone.
    pub(super) fn navigator(&self) -> Result<NavigatorHandle, RouterError> {
        self.navigator.upgrade().ok_or(RouterError::Disposed)
    }

    /// The page for `route` (`key`) on the outer navigator, built by the
    /// router's page function: refreshes by `key` on in-place `#[query]`
    /// updates without remounting, while keeping an unaliased copy so retiring
    /// a replaced entry destroys its route value immediately (ADR-0281).
    pub(super) fn page(&self, key: EntryKey, route: &R) -> EntryPage {
        let builder = Terminal::new(Rc::clone(&self.page));
        let entry_route = Rc::new(EntryRoute::new(
            self.this.clone(),
            key,
            Rc::new(route.clone()) as RouteValue,
        ));
        let host = RootLevel(self.this.clone());
        let for_build = Rc::clone(&entry_route);
        let for_label = entry_route;
        let label_host = RootLevel(self.this.clone());
        entry_page(
            move |ctx| {
                let page = builder.borrow().clone();
                let current = for_build.show();
                page(host.value(&*current).expect(OWN_TYPE), ctx)
            },
            route.to_path().as_str(),
            move || {
                let current = for_label.route();
                label_host
                    .value(&*current)
                    .expect(OWN_TYPE)
                    .semantics_label()
            },
            &self.transitions,
            self.transition_duration.get(),
        )
    }

    /// Synchronize `stack_signal` against the current committed `(stack, parked)`
    /// keys whenever the router is mounted and outside `build`, independent of
    /// `announcer.told` and safe during an active unwind.
    pub(super) fn sync_stack_signal(&self) {
        if !self.mounted.get() || self.build_phase.is_building() {
            return;
        }
        let (Some(signal), Some(writer)) = (self.stack_signal, (*self.stack_writer).as_ref())
        else {
            return;
        };
        let (Ok(mut signal_told), Ok(stack), Ok(parked_entries)) = (
            self.signal_told.try_borrow_mut(),
            self.stack.try_borrow(),
            self.parked_entries.try_borrow(),
        ) else {
            return;
        };
        if signal_told
            .iter()
            .copied()
            .eq(all_keys(&stack, &parked_entries))
        {
            return;
        }
        let now: Vec<(EntryKey, u64)> = all_keys(&stack, &parked_entries).collect();
        drop((stack, parked_entries));
        *signal_told = now;
        drop(signal_told);
        let next = self.stack_signal_rev.get().wrapping_add(1);
        self.stack_signal_rev.set(next);
        let mut first = FirstPanic::new();
        first.contain(|| {
            let _ = writer.write(|ctx| signal.set(ctx, next));
        });
        first.resume();
    }

    /// Register a mounted [`NavigationBlocker`](super::NavigationBlocker).
    pub(super) fn register_blocker(
        &self,
        predicate: Rc<RefCell<BlockerPredicate>>,
        on_blocked: Rc<RefCell<Option<BlockerCallback>>>,
        page: Rc<RefCell<Option<PageHandle>>>,
        hidden: Rc<Cell<bool>>,
    ) -> BlockerId {
        let raw = self
            .blocker_ids
            .next()
            .expect("BUG: NavigationBlocker identity capacity exhausted");
        let id = BlockerId::new(raw);
        self.blockers.borrow_mut().push(RegisteredBlocker {
            id,
            predicate,
            on_blocked,
            page,
            hidden,
        });
        id
    }

    /// Unregister a previously mounted [`NavigationBlocker`](super::NavigationBlocker).
    pub(super) fn unregister_blocker(&self, id: BlockerId) {
        let removed = {
            let mut blockers = self.blockers.borrow_mut();
            blockers
                .iter()
                .position(|b| b.id == id)
                .map(|pos| blockers.remove(pos))
        };
        drop(removed);
    }

    /// Suppress the navigator-seam blocker re-check while a `RouterHandle`
    /// pop that already consulted blockers executes on the underlying navigator.
    pub(super) fn suppress_nav_blockers(&self) -> SuppressNavBlocker<'_> {
        self.suppress_nav_blocker
            .set(self.suppress_nav_blocker.get() + 1);
        SuppressNavBlocker(&self.suppress_nav_blocker)
    }

    /// Evaluate whether an active [`NavigationBlocker`](super::NavigationBlocker)
    /// would block popping `target_route` (`None` for the active top page),
    /// running predicates only (without firing `on_blocked`).
    pub(super) fn would_block_navigator_pop(&self, target_route: Option<RouteId>) -> bool {
        if self.suppress_nav_blocker.get() > 0 || !self.mounted.get() {
            return false;
        }
        let mut first = FirstPanic::new();
        let res =
            self.check_blockers_with(&mut first, target_route, || None, BlockerCause::Pop, false);
        let had_panic = first.is_held();
        first.resume();
        res.is_err() || had_panic
    }

    /// Consulted by [`PageStack::blocks_pop_into`] on navigator-initiated pops
    /// and dismissals (`PageHandle::pop`, `maybe_pop`, `dismiss`, System Back,
    /// back gestures), capturing any callback panic into `first`.
    pub(super) fn blocks_navigator_pop_into(
        &self,
        target_route: Option<RouteId>,
        first: &mut FirstPanic,
    ) -> bool {
        if self.suppress_nav_blocker.get() > 0 || !self.mounted.get() {
            return false;
        }
        self.check_blockers_with(first, target_route, || None, BlockerCause::Pop, true)
            .is_err()
            || first.is_held()
    }

    /// Consult every active mounted [`NavigationBlocker`](super::NavigationBlocker)
    /// outside all `RefCell` borrows before committing an edit.
    ///
    /// `to` is evaluated lazily only when at least one active blocker is
    /// mounted, avoiding redundant `to_path()` calls and user-code side effects
    /// on unblocked navigations.
    pub(super) fn check_blockers(
        &self,
        to: impl FnOnce() -> Option<RoutePath>,
        cause: BlockerCause,
    ) -> Result<(), RouterError> {
        let mut first = FirstPanic::new();
        let res = self.check_blockers_with(&mut first, None, to, cause, true);
        let had_panic = first.is_held();
        first.resume();
        if had_panic {
            Err(RouterError::Blocked)
        } else {
            res
        }
    }

    pub(super) fn check_blockers_with(
        &self,
        first: &mut FirstPanic,
        target_route: Option<RouteId>,
        to: impl FnOnce() -> Option<RoutePath>,
        cause: BlockerCause,
        fire_on_blocked: bool,
    ) -> Result<(), RouterError> {
        let specific_non_top = target_route.filter(|&id| !self.stands_for_top_for_blocker(id));
        let candidates: Vec<(
            BlockerPredicate,
            Option<BlockerCallback>,
            Option<PageHandle>,
            bool,
        )> = {
            let blockers = self.blockers.borrow();
            if blockers.is_empty() {
                return Ok(());
            }
            blockers
                .iter()
                .map(|b| {
                    (
                        b.predicate.borrow().clone(),
                        if fire_on_blocked {
                            b.on_blocked.borrow().clone()
                        } else {
                            None
                        },
                        b.page.borrow().clone(),
                        b.hidden.get(),
                    )
                })
                .collect()
        };
        let mut snapshot: Vec<(BlockerPredicate, Option<BlockerCallback>)> =
            Vec::with_capacity(candidates.len());
        for (pred, on_blocked, page, hidden) in candidates {
            let active = !hidden
                && match specific_non_top {
                    Some(target) => page
                        .as_ref()
                        .is_none_or(|p| p.is_active_within_route(target)),
                    None => page
                        .as_ref()
                        .is_none_or(PageHandle::is_current_under_popups),
                };
            first.retire(page);
            if active {
                snapshot.push((pred, on_blocked));
            } else {
                first.retire(pred);
                first.retire(on_blocked);
            }
        }
        if snapshot.is_empty() {
            return if first.is_held() {
                Err(RouterError::Blocked)
            } else {
                Ok(())
            };
        }
        let from = first
            .contain(|| match specific_non_top {
                Some(target) => self.location_of(target),
                None => self.top_location(),
            })
            .flatten();
        let to = first.contain(to).flatten();
        let blocked_nav = BlockedNavigation::new(from.as_ref(), to.as_ref(), cause);
        let mut blocked_callbacks: Vec<BlockerCallback> = Vec::new();
        let mut any_blocked = false;
        for (pred, on_blocked) in snapshot {
            let decision = first.contain(|| pred(&blocked_nav));
            first.retire(pred);
            if decision == Some(BlockerDecision::Block) {
                any_blocked = true;
                if let Some(cb) = on_blocked {
                    blocked_callbacks.push(cb);
                }
            } else {
                first.retire(on_blocked);
            }
        }
        if any_blocked && fire_on_blocked {
            for cb in blocked_callbacks {
                first.contain(|| cb(&blocked_nav));
                first.retire(cb);
            }
        } else {
            for cb in blocked_callbacks {
                first.retire(cb);
            }
        }
        if any_blocked || first.is_held() {
            Err(RouterError::Blocked)
        } else {
            Ok(())
        }
    }

    fn stands_for_top_for_blocker(&self, route: RouteId) -> bool {
        let Some(page_contents) = self.pages.borrow().get(&route).copied() else {
            return true;
        };
        let stack = self.stack.borrow();
        let Some(top_idx) = stack.len().checked_sub(1) else {
            return true;
        };
        stack
            .iter()
            .rposition(|entry| page_contents.stands_for(entry))
            .is_some_and(|last| last == top_idx)
    }

    /// The routes on the stack, bottom to top, taken under a borrow that is
    /// released before this returns: a route's `Clone` or `to_path` run on
    /// them may drive this router. Retired without unwind-dropping a route.
    pub(super) fn routes(&self) -> RouterRetiredValues<Rc<R>> {
        RouterRetiredValues(
            self.stack
                .borrow()
                .iter()
                .map(|entry| Rc::clone(&entry.route))
                .collect(),
        )
    }

    /// The entries, bottom to top, taken as [`routes`](Self::routes) takes
    /// the routes.
    pub(super) fn entries(&self) -> RouterRetiredValues<RouterEntry<R>> {
        RouterRetiredValues(self.stack.borrow().clone())
    }

    /// The top entry; `None` for an empty stack.
    pub(super) fn top_entry(&self) -> Option<RouterEntry<R>> {
        self.stack.borrow().last().cloned()
    }

    /// The top route's path; `None` for an empty stack.
    pub(super) fn top_location(&self) -> Option<RoutePath> {
        let routes = self.routes();
        routes.0.last().map(|route| route.to_path())
    }

    /// The path of the topmost entry `route` stands for (on the active stack
    /// or parked in `Branches`); `None` once `route` is no longer mapped.
    fn location_of(&self, route: RouteId) -> Option<RoutePath> {
        let (bottom, top) = self.ends_of(route)?;
        let route_val = Rc::clone(&top.route);
        drop(RouterRetiredValues(vec![bottom, top]));
        let path = route_val.to_path();
        drop(RouterRetiredValues(vec![route_val]));
        Some(path)
    }

    /// Forget what the page `id` showed, if it is one of this router's: its
    /// navigator popped or removed it. A page of an entry forgets that
    /// entry; a shell forgets every entry of its run.
    pub(super) fn forget(&self, id: RouteId) {
        let _told = self.announce_on_exit();
        let Some(page_contents) = self.pages.borrow_mut().remove(&id) else {
            return;
        };
        let (retired, reshelled, within) = {
            let mut stack = self.stack.borrow_mut();
            let mut parked_entries = self.parked_entries.borrow_mut();
            let mut reshelled: SmallVec<[Option<RunKey>; 3]> = SmallVec::new();
            for entry in stack.iter().filter(|e| !page_contents.stands_for(e)) {
                let mut level = None;
                for &run in &entry.runs {
                    let old_bottom = stack.iter().find(|e| e.runs.contains(&run)).map(|e| e.key);
                    let new_bottom = stack
                        .iter()
                        .filter(|e| !page_contents.stands_for(e))
                        .find(|e| e.runs.contains(&run))
                        .map(|e| e.key);
                    if old_bottom.is_some()
                        && old_bottom != new_bottom
                        && !reshelled.contains(&level)
                    {
                        reshelled.push(level);
                    }
                    level = Some(run);
                }
            }
            let mut left: Vec<RouterEntry<R>> = Vec::new();
            for entries in std::iter::once(&mut *stack)
                .chain(parked_entries.iter_mut().map(|branch| &mut branch.entries))
            {
                left.extend(entries.extract_if(.., |entry| page_contents.stands_for(entry)));
            }
            parked_entries.retain(|branch| !branch.entries.is_empty());
            let mut within = RunPath::new();
            for run in left.iter().flat_map(|entry| &entry.runs) {
                if !within.contains(run) {
                    within.push(*run);
                }
            }
            (RouterRetiredValues(left), reshelled, within)
        };
        let mut first = FirstPanic::new();
        for level in reshelled {
            let shows = level.map_or_else(|| self.navigator().ok(), |run| self.outlet_of(run));
            if let Some(navigator) = shows {
                first.contain(|| navigator.rebuild_pages());
            }
        }
        let runs = self.prune(&[]);
        // The shell of a slot is built from its bottom entry.
        for run in within {
            if self.places_slots(run) {
                first.contain(|| self.sync_slots(run));
            }
        }
        first.retire(runs);
        first.retire(retired);
        first.resume();
    }

    /// The keys (and revisions) of the entries, those of the branches not
    /// shown after the stack's.
    fn entry_keys(&self) -> Vec<(EntryKey, u64)> {
        let (stack, parked_entries) = (self.stack.borrow(), self.parked_entries.borrow());
        all_keys(&stack, &parked_entries).collect()
    }

    /// An observer that keeps this router's stack in step with the pops of
    /// the navigator it observes: the outer one or an `Outlet`'s.
    pub(super) fn observer(&self) -> Rc<dyn NavigatorObserver> {
        Rc::new(RouterObserver {
            shared: Weak::clone(&self.this),
        })
    }

    /// This stack, as the navigators that show its pages hold it: weakly,
    /// since their pages are the Router's.
    pub(super) fn page_stack(&self) -> Weak<dyn PageStack> {
        self.this.clone()
    }

    /// Queue a delivery to the listeners if the stack is no longer the one
    /// they were told of and none is queued. Runs no listener: they run in
    /// the delivery, on a later turn of the runtime's tasks.
    ///
    /// It raises only a panic of the frame hook its spawn wakes, and never
    /// while a panic unwinds, so it may run then: a state it cannot read now
    /// is mid-edit, and that edit announces when it ends.
    pub(super) fn announce(&self) {
        self.sync_stack_signal();
        let announcer = &self.announcer;
        if announcer.queued.get() {
            return;
        }
        let (Ok(told), Ok(stack), Ok(parked_entries)) = (
            announcer.told.try_borrow(),
            self.stack.try_borrow(),
            self.parked_entries.try_borrow(),
        ) else {
            return;
        };
        if told.iter().copied().eq(all_keys(&stack, &parked_entries)) {
            return;
        }
        drop((told, stack, parked_entries));
        let Some(driver) = announcer
            .driver
            .try_borrow()
            .ok()
            .and_then(|driver| driver.clone())
        else {
            return;
        };
        let Ok(mut delivery) = announcer.delivery.try_borrow_mut() else {
            return;
        };
        let shared = Weak::clone(&self.this);
        // Spawning wakes the frame hook, which may panic; the task is then
        // cancelled, and nothing stays queued, so the next announcement tries
        // again. While a panic already unwinds, the hook's is discarded, not raised.
        let spawned = catch(|| driver.spawn_local(Box::pin(async move { deliver(&shared) })));
        let token = match spawned {
            Ok(token) => token,
            Err(payload) => {
                drop(delivery);
                // Raised, or discarded behind an unwind already in progress.
                FirstPanic::from(payload).resume();
                return;
            }
        };
        announcer.queued.set(true);
        // The task it replaces has run, or is the delivery running now,
        // whose cancellation is honoured once its poll returns.
        let finished = delivery.replace(token);
        drop(delivery);
        drop(finished);
    }

    /// Build the pages that show the shells of the bottom entry again when one
    /// of them gains or loses a page to go back to: the navigator a shell is on
    /// hears nothing of an entry its run gained, and its back button shows by
    /// it.
    fn refresh_first_shell(&self) {
        let Ok(stack) = self.stack.try_borrow() else {
            return;
        };
        let depth = match &stack[..] {
            [first, second, ..] => first.shared_depth(second),
            _ => 0,
        };
        let runs = stack.first().map(|first| first.runs.clone());
        drop(stack);
        let told = self.first_shells_popping.replace(depth);
        if told == depth {
            return;
        }
        // The shell of the outermost run is on the outer navigator, and each
        // other on that of the run above it.
        if let Ok(outer) = self.navigator() {
            outer.rebuild_pages();
        }
        for run in runs.into_iter().flatten().take(depth.max(told) - 1) {
            if let Some(inner) = self.outlet_of(run) {
                inner.rebuild_pages();
            }
        }
    }

    /// A guard that [announces](Self::announce) the stack when it drops,
    /// whether the edit it covers returns or unwinds: an edit that commits
    /// and then runs user code that panics (an observer, a retired route's
    /// `Drop`) is still told.
    pub(super) fn announce_on_exit(&self) -> AnnounceOnExit<'_, R> {
        AnnounceOnExit(self)
    }
}

/// See [`RouterShared::announce_on_exit`].
pub(super) struct AnnounceOnExit<'a, R: Routable>(&'a RouterShared<R>);

impl<R: Routable> Drop for AnnounceOnExit<'_, R> {
    fn drop(&mut self) {
        self.0.refresh_first_shell();
        self.0.announce();
    }
}

/// RAII guard for [`RouterShared::suppress_nav_blockers`].
pub(super) struct SuppressNavBlocker<'a>(&'a Cell<usize>);

impl Drop for SuppressNavBlocker<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

/// The keys (and revisions) of `stack`, bottom to top, then those of `parked_entries`.
fn all_keys<'a, R>(
    stack: &'a [RouterEntry<R>],
    parked_entries: &'a [ParkedEntries<R>],
) -> impl Iterator<Item = (EntryKey, u64)> + 'a {
    let parked_entries = parked_entries.iter().flat_map(|run| &run.entries);
    stack
        .iter()
        .chain(parked_entries)
        .map(|entry| (entry.key, entry.revision))
}

/// Tell `shared`'s listeners of the stack, if it still differs from the one
/// they were last told of.
fn deliver<R: Routable>(shared: &Weak<RouterShared<R>>) {
    let Some(shared) = shared.upgrade() else {
        return;
    };
    shared.sync_stack_signal();
    let announcer = &shared.announcer;
    announcer.queued.set(false);
    let now = shared.entry_keys();
    let changed = *announcer.told.borrow() != now;
    *announcer.told.borrow_mut() = now;
    // Recorded before the listeners run: a navigation they make queues the
    // next delivery, and a panic in one leaves the next delivery to come.
    if changed && shared.mounted.get() {
        announcer.notifier.notify_listeners();
    }
}

/// Keeps a router's stack in step with every pop its navigator makes.
struct RouterObserver<R: Routable> {
    shared: Weak<RouterShared<R>>,
}

impl<R: Routable> NavigatorObserver for RouterObserver<R> {
    fn did_pop(&self, route: RouteId, _previous: Option<RouteId>) {
        if let Some(shared) = self.shared.upgrade() {
            shared.forget(route);
        }
    }

    fn did_remove(&self, route: RouteId, _previous: Option<RouteId>) {
        if let Some(shared) = self.shared.upgrade() {
            shared.forget(route);
        }
    }
}

#[cfg(test)]
mod seed_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use crate::navigator::RouteId;
    use flui_foundation::testing::child;

    /// A route value that counts its destruction once armed, unless it is the
    /// base page that seeds successfully.
    #[derive(Clone)]
    struct InitialValue {
        index: usize,
        armed: Arc<AtomicBool>,
        drops: Arc<AtomicUsize>,
    }

    impl PartialEq for InitialValue {
        fn eq(&self, other: &Self) -> bool {
            self.index == other.index
        }
    }

    impl Drop for InitialValue {
        fn drop(&mut self) {
            if self.armed.load(Ordering::SeqCst) && self.index > 0 {
                self.drops.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    impl Routable for InitialValue {
        fn to_path(&self) -> RoutePath {
            RoutePath::root().join(self.index)
        }

        fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
            Err(RouteParseError::NoMatch { path: path.clone() })
        }
    }

    /// Route-identity refusal while seeding the opening stack keeps the
    /// pages already seeded, and destroys the value being seeded and the
    /// unseeded tail (ADR-0281).
    #[test]
    fn seeding_refusal_destroys_the_opening_tail() {
        child::of_this_test().run(|| {
            let armed = Arc::new(AtomicBool::new(false));
            let drops = Arc::new(AtomicUsize::new(0));
            let value = |index| InitialValue {
                index,
                armed: Arc::clone(&armed),
                drops: Arc::clone(&drops),
            };
            let router = Router::new(value(0), |_, _| crate::Text::new("page").boxed());
            let router = router.restore(Restore::new(vec![value(0), value(1), value(2)]));
            let mut state =
                RouterState::new(&router, router.opening(), BuildPhase::default(), None, None);
            drop(router);
            RouteId::leave_process_identities(1);
            armed.store(true, Ordering::SeqCst);
            let failure = flui_foundation::panic::catch(|| {
                state.seed_opening_pages();
            })
            .expect_err("the second seed is refused");
            assert_eq!(
                failure.text(),
                Some("BUG: route identity capacity exhausted"),
                "the capacity failure stays authoritative"
            );
            // The refused value, the clone its page holds, and the tail.
            assert_eq!(
                drops.load(Ordering::SeqCst),
                3,
                "the refused value and the tail are destroyed"
            );
            armed.store(false, Ordering::SeqCst);
            assert_eq!(
                state.shared.stack.borrow().len(),
                1,
                "the seeded page stays committed"
            );
            assert_eq!(state.navigator.route_ids().len(), 1);
            drop(state);
        });
    }

    /// A route whose copy fails for the second route of a stack, and counts
    /// the destruction of the copies made before it.
    struct CloneFails {
        second: bool,
        copied: bool,
        copies_dropped: Arc<AtomicUsize>,
    }

    impl Clone for CloneFails {
        fn clone(&self) -> Self {
            assert!(!self.second, "second route clone failure");
            Self {
                second: false,
                copied: true,
                copies_dropped: Arc::clone(&self.copies_dropped),
            }
        }
    }

    impl Drop for CloneFails {
        fn drop(&mut self) {
            if self.copied {
                self.copies_dropped.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    impl PartialEq for CloneFails {
        fn eq(&self, other: &Self) -> bool {
            self.second == other.second
        }
    }

    impl Routable for CloneFails {
        fn to_path(&self) -> RoutePath {
            RoutePath::root()
        }

        fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
            Err(RouteParseError::NoMatch { path: path.clone() })
        }
    }

    /// A copy of the opening stack that fails while the state is made
    /// destroys the copies made before it (ADR-0281), and the router
    /// keeps its own stack.
    #[test]
    fn state_construction_destroys_the_copies_before_a_failing_clone() {
        child::of_this_test().run(|| {
            let copies_dropped = Arc::new(AtomicUsize::new(0));
            let route = |second| CloneFails {
                second,
                copied: false,
                copies_dropped: Arc::clone(&copies_dropped),
            };
            let router = Router::new(route(false), |_, _| crate::Text::new("page").boxed());
            let router = router.restore(Restore::new(vec![route(false), route(true)]));
            let failure = flui_foundation::panic::catch(|| {
                drop(RouterState::new(
                    &router,
                    router.opening(),
                    BuildPhase::default(),
                    None,
                    None,
                ));
            })
            .expect_err("the second route's copy fails");
            assert_eq!(failure.text(), Some("second route clone failure"));
            assert_eq!(
                copies_dropped.load(Ordering::SeqCst),
                1,
                "the copy made before the failing clone is destroyed by its unwind"
            );
            assert_eq!(
                router.restore.as_ref().map(|restore| restore.stack().len()),
                Some(2),
                "the router keeps its own stack"
            );
        });
    }
}
