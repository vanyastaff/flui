//! [`RouterHandle`] and [`RouterError`].

use std::fmt;
use std::rc::Rc;

use flui_foundation::{Listenable, ListenerCallback, ListenerObserver, Subscription};
use flui_view::navigation::{RouteParseError, RoutePath};

use super::recheck::Recheck;
use super::restore::Restore;
use super::routable::Routable;
use super::stack_core::StackCore;
use crate::navigator::awaited_result::awaited;
use crate::navigator::route::AnyResult;
use crate::navigator::{ResultType, RouteResult};

/// An owned, cloneable capability to drive the nearest
/// [`Router<R>`](super::Router), acquired with
/// [`Router::of`](super::Router::of).
///
/// Owner-affine (`!Send`), like [`PageHandle`](crate::PageHandle),
/// and inert once the router unmounts: every edit then answers
/// [`RouterError::Disposed`]. Each edit takes effect on the router's navigator
/// at once; the pages it adds build on the next frame.
///
/// # Under an `Outlet`
///
/// In a shell and in the pages of its [`Outlet<C>`](super::Outlet),
/// `Router::<C>::of(ctx)` answers a handle of the shell's **run**, the
/// consecutive entries of one `#[nest]` variant with equal prefix parameters
/// (ADR-0443 §2). It reads the run's child values and moves the run's entries
/// and no other: a push stays in the run whatever the outer route type is. An
/// edit the router's [guard](super::Router::guard) redirects is the whole
/// stack's, and may leave the run.
/// While another entry is above the run, or the run is of a branch its shell
/// does not show, every edit answers
/// [`RouterError::NotCurrent`] and moves nothing; once the run has left the
/// stack, [`RouterError::Disposed`], and the reads answer the value its shell
/// was last built from.
///
/// A popup one of these pages opens is built on the outer navigator, above the
/// shell, where `Router::<C>::of` finds no run: move the page's handle into it.
///
/// # Listening
///
/// It is [`Listenable`]: its listeners are told when the [`stack`](Self::stack)
/// changes, by an edit through any handle or a pop the navigator makes itself
/// (a Back key, a back gesture, a barrier). They are told on a later turn of
/// the UI runtime's tasks, before any transition ends and never from inside
/// the navigation, and once for all the edits since they were last told; a
/// popup is not a change, and neither is a stack that stands. A listener may
/// navigate: that is told in the next delivery. A committed edit is told even
/// when user code it runs after the commit panics. The router drops its
/// listeners when it unmounts, so one may hold a handle to its router.
pub struct RouterHandle<R: Routable> {
    core: Rc<dyn StackCore<R>>,
}

impl<R: Routable> Clone for RouterHandle<R> {
    fn clone(&self) -> Self {
        Self {
            core: Rc::clone(&self.core),
        }
    }
}

impl<R: Routable> fmt::Debug for RouterHandle<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouterHandle")
            .field("stack", &self.core.paths())
            .field("mounted", &self.core.is_live())
            .finish()
    }
}

impl<R: Routable> RouterHandle<R> {
    pub(super) fn new(core: Rc<dyn StackCore<R>>) -> Self {
        Self { core }
    }

    /// Push `route` as a new page, with its entrance transition. A value equal
    /// to the current top is pushed again.
    ///
    /// A value that continues the top run (the same `#[nest]` variant with
    /// equal prefix parameters) becomes a page of the run's `Outlet`, and the shell
    /// stays. The popups above the shell are popped first: the page would
    /// otherwise open beneath them.
    ///
    /// # Errors
    ///
    /// [`RouterError::Blocked`] when an active
    /// [`NavigationBlocker`](super::NavigationBlocker) blocks the edit;
    /// [`RouterError::Disposed`] once the router has unmounted or the run has
    /// left, [`RouterError::NotCurrent`] while another entry is above the run,
    /// and [`RouterError::DuringBuild`] while its UI runtime builds.
    /// [`RouterError::Refused`], [`RouterError::RedirectLoop`] and
    /// [`RouterError::InGuard`] come from the router's
    /// [guard](super::Router::guard).
    pub fn push(&self, route: R) -> Result<(), RouterError> {
        self.core.push(route, None)
    }

    /// Push `route` as a new page, as [`push`](Self::push) does, and return
    /// the result the page leaves with.
    ///
    /// `T` is the type `route`'s variant declares with
    /// `#[route("/path", returns = T)]`
    /// ([`Routable::result_type`]); a variant that declares none returns `()`.
    ///
    /// The result resolves once the page leaves the stack: to `Some(value)` for
    /// a [`pop_with`](Self::pop_with), and to `None` when it leaves without a
    /// value (a plain pop, a [`replace`](Self::replace), a [`go`](Self::go)
    /// that drops it, or the router unmounting). It is the entry's, whichever
    /// page shows it: an `Outlet` that places it later, or a second one that
    /// takes the run over, changes nothing. It stays on the owner thread: `T`
    /// needs no `Send`, and neither the result nor the value crosses a thread.
    ///
    /// A push the guard redirects resolves with what the page it is sent to
    /// leaves with, and to `None` when that page returns another type.
    ///
    /// ```
    /// use flui_widgets::{Routable, RouteResult, RouterError, RouterHandle};
    ///
    /// #[derive(Routable, Debug, Clone, PartialEq)]
    /// enum AppRoute {
    ///     #[route("/")]
    ///     Home,
    ///     #[route("/note/:id/colour", returns = u32)]
    ///     Colour { id: u32 },
    /// }
    ///
    /// fn pick(router: &RouterHandle<AppRoute>) -> Result<RouteResult<u32>, RouterError> {
    ///     router.push_for_result::<u32>(AppRoute::Colour { id: 7 })
    /// }
    /// # let _ = pick;
    /// ```
    ///
    /// # Errors
    ///
    /// [`RouterError::ResultType`] when `route` returns another type than `T`;
    /// the guard and blockers are then not asked.
    /// [`RouterError::Blocked`] when an active
    /// [`NavigationBlocker`](super::NavigationBlocker) blocks the edit;
    /// [`RouterError::Disposed`] once the router has unmounted or the run has
    /// left, [`RouterError::NotCurrent`] while another entry is above the run,
    /// and [`RouterError::DuringBuild`] while its UI runtime builds.
    /// [`RouterError::Refused`], [`RouterError::RedirectLoop`] and
    /// [`RouterError::InGuard`] come from the router's
    /// [guard](super::Router::guard).
    pub fn push_for_result<T: 'static>(&self, route: R) -> Result<RouteResult<T>, RouterError> {
        let (declared, asked) = (route.result_type(), ResultType::of::<T>());
        if declared != asked {
            return Err(RouterError::ResultType { declared, asked });
        }
        let (entry, result) = awaited();
        self.core.push(route, Some(entry))?;
        Ok(result)
    }

    /// Replace the top page with `route`, running the entrance transition. Popups
    /// above the top page are popped first.
    ///
    /// The value continues the run of the entry below the one it replaces,
    /// as a [`push`](Self::push) continues the top run. A replaced entry
    /// that was its run's bottom takes its shell with it: the value starts a
    /// run of its own, whose shell is built from it, unless both are of one
    /// `branches` nest, whose shell stays. A handle of a run stays in
    /// it instead: the shell keeps its page and its state, and is built again
    /// from the new bottom entry.
    ///
    /// # Errors
    ///
    /// [`RouterError::Blocked`] when an active
    /// [`NavigationBlocker`](super::NavigationBlocker) blocks the edit;
    /// [`RouterError::Disposed`] once the router has unmounted or the run has
    /// left, [`RouterError::NotCurrent`] while another entry is above the run,
    /// and [`RouterError::DuringBuild`] while its UI runtime builds.
    /// [`RouterError::Refused`], [`RouterError::RedirectLoop`] and
    /// [`RouterError::InGuard`] come from the router's
    /// [guard](super::Router::guard).
    pub fn replace(&self, route: R) -> Result<(), RouterError> {
        self.core.replace(route)
    }

    /// Pop the top navigator route: a popup above the top page if there is
    /// one, on the Router's navigator or on the `Outlet`'s that shows the
    /// top entry, else the top page.
    ///
    /// Answers `Ok(false)` and takes nothing when the only thing left is one
    /// page: a Router keeps its last page.
    ///
    /// # Errors
    ///
    /// [`RouterError::Blocked`] when an active
    /// [`NavigationBlocker`](super::NavigationBlocker) blocks the pop;
    /// [`RouterError::Disposed`] once the router has unmounted or the run has
    /// left, [`RouterError::NotCurrent`] while another entry is above the run,
    /// and [`RouterError::DuringBuild`] while its UI runtime builds,
    /// or [`RouterError::InGuard`] while its guard decides an edit.
    pub fn pop(&self) -> Result<bool, RouterError> {
        self.core.pop(&mut None)
    }

    /// Pop the top navigator route, as [`pop`](Self::pop) does, delivering
    /// `value` as its result.
    ///
    /// `T` is the type what is popped returns: the one the top page's variant
    /// declares ([`Routable::result_type`]), or a popup's own. The value goes
    /// to whoever holds the page's [`RouteResult`], and is dropped when nobody
    /// does.
    /// Answers `Ok(false)` and takes nothing when the only thing left is one
    /// page, or when the route navigated as it was asked its `result_type`; `value` is
    /// then dropped.
    ///
    /// # Errors
    ///
    /// [`RouterError::ResultType`] when what is on top returns another type
    /// than `T`; it stays, and `value` is dropped.
    /// [`RouterError::Blocked`] when an active
    /// [`NavigationBlocker`](super::NavigationBlocker) blocks the pop;
    /// [`RouterError::Disposed`] once the router has unmounted or the run has
    /// left, [`RouterError::NotCurrent`] while another entry is above the run,
    /// and [`RouterError::DuringBuild`] while its UI runtime builds,
    /// or [`RouterError::InGuard`] while its guard decides an edit.
    pub fn pop_with<T: 'static>(&self, value: T) -> Result<bool, RouterError> {
        self.core.pop(&mut Some(AnyResult::new(value)))
    }

    /// Navigate to `location`: derive its stack with
    /// [`Routable::back_stack`] and reconcile the current stack to it.
    ///
    /// The pages both stacks share from the bottom stay mounted with their
    /// state, and entries that match the same page while differing only in
    /// `#[query]` fields update their route value in place without remounting
    /// or running a transition (ADR-0548 §2). When the new stack is a prefix
    /// of the current one, the pages above it pop with their exit transitions.
    /// Otherwise the pages above the shared part are removed, the new pages
    /// beneath the new top are added without a transition, and only the new
    /// top runs its entrance. The popups that belong to a page that leaves go with it, and so do
    /// those under the lowest of them.
    ///
    /// A handle of a run reads `location` as a child location (`/privacy`, not
    /// `/settings/privacy`) and reconciles the run's entries alone, under the
    /// same shell.
    ///
    /// # Errors
    ///
    /// [`RouterError::Parse`] when `location` does not parse or matches no
    /// route (the stack is then unchanged), [`RouterError::Blocked`] when an
    /// active [`NavigationBlocker`](super::NavigationBlocker) blocks a
    /// stack-changing edit, [`RouterError::Disposed`] once the
    /// router has unmounted or the run has left, [`RouterError::NotCurrent`]
    /// while another entry is above the run, and
    /// [`RouterError::DuringBuild`] while its UI runtime builds.
    /// [`RouterError::Refused`], [`RouterError::RedirectLoop`] and
    /// [`RouterError::InGuard`] come from the router's
    /// [guard](super::Router::guard).
    pub fn go(&self, location: &str) -> Result<(), RouterError> {
        self.core.go(location)
    }

    /// Ask the router's [guard](super::Router::guard) about every entry of its
    /// stack again, bottom to top, once what the guard reads has changed: call
    /// it after a sign-out.
    ///
    /// The first entry the guard does not admit leaves with every entry above
    /// it, whatever comes next, and their results resolve to `None`. The popups
    /// of the page that is then on top go too, as in [`go`](Self::go). If the
    /// guard redirects that entry, the router then goes to the target from what
    /// is left. If it is the bottom one, the router opens on its floor, the
    /// value [`Router::new`](super::Router::new) took as it mounted, or shows a blank page
    /// when the guard does not admit that either. A stack the guard admits stays
    /// as it is, its popups included.
    ///
    /// The entries of the branches that a `#[nest("/", branches)]` variant does
    /// not show are asked about next. The first of a branch the guard does not
    /// admit, or redirects, leaves it with those above it. The router goes
    /// nowhere for it, and answers [`Recheck::Cut`] when the stack itself was
    /// left as it is.
    ///
    /// No [`NavigationBlocker`](super::NavigationBlocker) is asked, not of a page
    /// the guard still admits either when a redirect goes on from it: save what
    /// must outlast a sign-out before this.
    ///
    /// A handle of a run asks about the router's whole stack too, and may do so
    /// while another entry is above the run.
    ///
    /// ```
    /// # use std::{cell::Cell, rc::Rc};
    /// # use flui_widgets::{Routable, RouterError, RouterHandle};
    /// fn sign_out<R: Routable>(
    ///     signed_in: &Rc<Cell<bool>>,
    ///     router: &RouterHandle<R>,
    /// ) -> Result<(), RouterError> {
    ///     signed_in.set(false);
    ///     router.recheck().map(drop)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`RouterError::Disposed`] once the router has unmounted or the run has
    /// left, [`RouterError::DuringBuild`] while its UI runtime builds, and
    /// [`RouterError::InGuard`] while the guard decides. What the guard answers
    /// is a [`Recheck`], never an error.
    pub fn recheck(&self) -> Result<Recheck, RouterError> {
        self.core.recheck()
    }

    /// The current location: the top route's path. `None` while the stack is
    /// empty, which it is only when the router's [guard](super::Router::guard) admitted nothing to
    /// open.
    #[must_use]
    pub fn location(&self) -> Option<RoutePath> {
        self.core.location()
    }

    /// The top route; `None` while the stack is empty, as for
    /// [`location`](Self::location). Its `Clone` runs after the router's stack is
    /// released, so it may drive this router.
    #[must_use]
    pub fn current(&self) -> Option<R> {
        self.core.current()
    }

    /// The route stack, bottom to top, as every committed edit left it. What an
    /// application saves to reopen with is [`save`](Self::save).
    ///
    /// Popups are not on it: they belong to the page beneath them. The routes
    /// are cloned after the router's stack is released, so a route's `Clone`
    /// may drive this router; the result is the stack as it was when read.
    #[must_use]
    pub fn stack(&self) -> Vec<R> {
        self.core.stack()
    }

    /// Everything the router opened anew needs to stand as it does now: the
    /// [`stack`](Self::stack), where in it a run starts that the routes alone do
    /// not show, and the stacks of the branches that a `#[nest("…", branches)]`
    /// run of it does not show. [`Router::restore`](super::Router::restore)
    /// takes it as it is; an application that reopens in another process writes
    /// the three down in a form of its own ([`Restore`]).
    ///
    /// A handle of a run answers for its own stack and the runs inside it.
    #[must_use]
    pub fn save(&self) -> Restore<R> {
        self.core.save()
    }

    /// Subscribe `ctx` to rebuild whenever this router's stack commits a
    /// change (including in-place query updates).
    pub fn watch(&self, ctx: &dyn flui_view::BuildContext) {
        self.core.watch(ctx);
    }

    /// Whether a [`pop`](Self::pop) would remove a page: more than one page is
    /// on the stack, the Router's whole stack for a handle of a run too, whose
    /// last entry leaves with its shell. A run that is not current has nothing
    /// to pop.
    #[must_use]
    pub fn can_pop(&self) -> bool {
        self.core.can_pop()
    }
}

impl<R: Routable> Listenable for RouterHandle<R> {
    /// Once the router has unmounted the listener is dropped, not kept: it
    /// would never be told, and one holding this handle would keep the
    /// router's state alive.
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.core.listen(listener)
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.core.listen_with_recovery(relay)
    }
}

/// Why a [`RouterHandle`] could not be acquired or did not act.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RouterError {
    /// No `Router<R>` is above the element that asked.
    #[error("no Router<{route_type}> above this element")]
    NoRouter {
        /// `type_name` of `R`.
        route_type: &'static str,
    },
    /// The Router this handle names has unmounted, or the run it names has left
    /// the stack.
    #[error("the Router or the run this handle names has been disposed")]
    Disposed,
    /// The location did not produce a route.
    #[error(transparent)]
    Parse(#[from] RouteParseError),
    /// The edit was made while the router's UI runtime was building, and
    /// refused: `build` describes the tree and drives nothing (ADR-0330 §3).
    /// Navigate from an event callback, a lifecycle hook or a post-frame
    /// callback.
    #[error("a Router was edited during build")]
    DuringBuild,
    /// The handle is one of a run, and another entry is above the run, or its
    /// shell shows another branch: the
    /// edit would move entries the user does not see. Nothing moved.
    #[error("the run this handle names is not on top of the Router's stack")]
    NotCurrent,
    /// The router's [guard](super::Router::guard) refused an entry the edit
    /// adds. No entry moved.
    #[error("the Router's guard refuses {to}")]
    Refused {
        /// The location of the entry.
        to: RoutePath,
    },
    /// The router's guard redirected the edit more than five times, or back to
    /// a location it was at. No entry moved.
    #[error("the Router's guard redirects in a loop: {}", Chain(chain))]
    RedirectLoop {
        /// The locations the edit was sent to, its own first.
        chain: Vec<RoutePath>,
    },
    /// The edit was made by the router's guard, while it decides another one.
    #[error("a Router was edited by its own guard")]
    InGuard,
    /// The page or popup returns another type than the call's: a push did not
    /// happen, and a pop took nothing off.
    #[error("the page returns `{declared}`, not `{asked}`")]
    ResultType {
        /// The type its route declares.
        declared: ResultType,
        /// The type of the call.
        asked: ResultType,
    },
    /// A mounted [`NavigationBlocker`](super::NavigationBlocker) blocked this
    /// navigation edit. No entry moved.
    #[error("a NavigationBlocker blocked this navigation")]
    Blocked,
}

/// The locations of a [`RouterError::RedirectLoop`], in order.
struct Chain<'a>(&'a [RoutePath]);

impl fmt::Display for Chain<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, path) in self.0.iter().enumerate() {
            let arrow = if at == 0 { "" } else { " -> " };
            write!(f, "{arrow}{path}")?;
        }
        Ok(())
    }
}
