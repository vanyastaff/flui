//! [`RouterHandle`] and [`RouterError`].

use std::fmt;
use std::rc::Rc;

use flui_foundation::{Listenable, ListenerObserver};
use flui_foundation::{ListenerCallback, MutatedDuringBuild, Subscription};

use super::placement::StartedRuns;
use super::routable::Routable;
use super::router::{Editing, RouterEntry, RouterRetiredValues, RouterShared, clone_routes, paths};
use super::run::{RunPath, Shown};
use crate::navigator::{NavigatorHandle, RouteResult};
use flui_view::navigation::{RouteParseError, RoutePath};

/// An owned, cloneable capability to drive the nearest
/// [`Router<R>`](super::Router), acquired with
/// [`Router::of`](super::Router::of).
///
/// Owner-affine (`!Send`), like [`PageHandle`](crate::PageHandle),
/// and inert once the router unmounts: every edit then answers
/// [`RouterError::Disposed`]. Each edit takes effect on the router's navigator
/// at once; the pages it adds build on the next frame.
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
    shared: Rc<RouterShared<R>>,
}

impl<R: Routable> Clone for RouterHandle<R> {
    fn clone(&self) -> Self {
        Self {
            shared: Rc::clone(&self.shared),
        }
    }
}

impl<R: Routable> fmt::Debug for RouterHandle<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let routes = self.shared.routes();
        f.debug_struct("RouterHandle")
            .field("stack", &paths(routes.0.iter().map(|route| &**route)))
            .field("mounted", &self.shared.mounted.get())
            .finish()
    }
}

impl<R: Routable> RouterHandle<R> {
    pub(super) fn new(shared: Rc<RouterShared<R>>) -> Self {
        Self { shared }
    }

    fn mounted(&self) -> Result<(), RouterError> {
        if self.shared.mounted.get() {
            Ok(())
        } else {
            Err(RouterError::Disposed)
        }
    }

    /// Whether an edit may run now: the router is mounted and its UI runtime
    /// is not building (ADR-0330 §3). A refusal from `build` is reported on
    /// the `flui.signals` target. The edit counts as running while the
    /// returned guard lives.
    pub(super) fn editable(&self) -> Result<Editing<'_>, RouterError> {
        self.mounted()?;
        let building = self.shared.build_phase.is_building();
        MutatedDuringBuild::check(building, "Router").map_err(|_| RouterError::DuringBuild)?;
        Ok(Editing::begin(&self.shared.editing))
    }

    /// Pop the popups above the top page of `navigator`: they belong to it
    /// (ADR-0330 §2).
    fn dismiss_popups(&self, navigator: &NavigatorHandle) {
        navigator.pop_until(|id| self.shared.pages.borrow().contains_key(&id));
    }

    /// Whether a popup is above the top page of `navigator`.
    fn popup_on_top(&self, navigator: &NavigatorHandle) -> bool {
        navigator
            .current()
            .is_some_and(|id| !self.shared.pages.borrow().contains_key(&id))
    }

    /// Push `route` as a new page, with its entrance transition. A value equal
    /// to the current top is pushed again.
    ///
    /// A value that continues the top run (the same `#[nest]` variant with the
    /// same printed prefix) becomes a page of the run's `Outlet`, and the shell
    /// stays. The popups above the shell are popped first: the page would
    /// otherwise open beneath them.
    ///
    /// # Errors
    ///
    /// [`RouterError::Disposed`] once the router has unmounted, and
    /// [`RouterError::DuringBuild`] while its UI runtime builds.
    pub fn push(&self, route: R) -> Result<(), RouterError> {
        self.push_for_result::<()>(route).map(drop)
    }

    /// Push `route` as a new page, as [`push`](Self::push) does, and return
    /// the result the page leaves with.
    ///
    /// The result resolves once the page leaves the stack: to `Ok(Some(value))`
    /// for a [`pop_with`](Self::pop_with) of a `T`, to `Ok(None)` when it
    /// leaves without a value (a plain pop, a [`replace`](Self::replace), a
    /// [`go`](Self::go) that drops it, or the router unmounting), and to
    /// [`RouteResultError::TypeMismatch`](crate::RouteResultError::TypeMismatch)
    /// when it is popped with a value of another type. It stays on the owner
    /// thread: `T` needs no `Send`, and neither the result nor the value
    /// crosses a thread.
    ///
    /// A value that continues the top run is placed by the run's `Outlet`. Pushed
    /// before that `Outlet` has registered (in the frame that pushed the
    /// run's shell), the entry joins the stack with no page, and its result
    /// resolves to `Ok(None)` when it leaves: a [`pop_with`](Self::pop_with)
    /// that takes it delivers no value. A page whose `Outlet` another replaces
    /// resolves to `Ok(None)` at that replacement, though its entry stays.
    ///
    /// # Errors
    ///
    /// [`RouterError::Disposed`] once the router has unmounted, and
    /// [`RouterError::DuringBuild`] while its UI runtime builds.
    pub fn push_for_result<T: 'static>(&self, route: R) -> Result<RouteResult<T>, RouterError> {
        let _editing = self.editable()?;
        let navigator = self.shared.navigator()?;
        let _told = self.shared.announce_on_exit();
        let mut started = StartedRuns::new();
        let mut entry = RouterEntry {
            key: self.shared.keys.entry(),
            route: Rc::new(route),
            runs: RunPath::new(),
        };
        let mut dismissed = false;
        let mut given_back = 0;
        loop {
            // A value whose own code moves the stack each time its page is
            // built starts a run of its own rather than being placed for
            // ever.
            let below = if given_back < 2 {
                self.shared.top_entry()
            } else {
                None
            };
            started.clear();
            entry.runs = self
                .shared
                .runs_for(&entry.route, below.as_ref(), &mut started);
            let continued = below
                .as_ref()
                .and_then(|below| below.runs.first().copied())
                .filter(|run| entry.runs.first() == Some(run));
            // A value that continues the top run is a page of the run's
            // `Outlet`; the shell stays (ADR-0443 §2).
            let Some(run) = continued else {
                break;
            };
            // That page goes under every popup of the Router's: those go
            // first, as `replace` dismisses them. Their observers may
            // navigate, so the top is read again.
            if !dismissed && self.popup_on_top(&navigator) {
                dismissed = true;
                drop(below);
                self.dismiss_popups(&navigator);
                self.mounted()?;
                continue;
            }
            // Given back: the run left, or was covered, while the value's
            // own code ran. It is placed over what the stack holds now.
            entry = match self.shared.push_into_run(run, entry) {
                Ok(result) => return Ok(result),
                Err(entry) => entry,
            };
            given_back += 1;
        }
        let shown = entry
            .runs
            .first()
            .map_or(Shown::Entry(entry.key), |&run| Shown::Shell(run));
        let page = self.shared.outer_page::<T>(shown, &entry.route);
        let ((), result) = navigator.push_page(page, |id| {
            self.shared.pages.borrow_mut().insert(id, shown);
            self.shared.stack.borrow_mut().push(entry);
            self.shared.runs.borrow_mut().extend(started);
        });
        Ok(result)
    }

    /// Replace the top page with `route`, running the entrance transition. Popups
    /// above the top page are popped first.
    ///
    /// The value continues the run of the entry below the one it replaces,
    /// as a [`push`](Self::push) continues the top run. A replaced entry
    /// that was its run's bottom takes its shell with it: the value starts a
    /// run of its own, whose shell is built from it.
    ///
    /// # Errors
    ///
    /// [`RouterError::Disposed`] once the router has unmounted, and
    /// [`RouterError::DuringBuild`] while its UI runtime builds.
    pub fn replace(&self, route: R) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let navigator = self.shared.navigator()?;
        let _told = self.shared.announce_on_exit();
        self.dismiss_popups(&navigator);
        self.mounted()?;
        let entries = self.shared.entries();
        let below = entries
            .0
            .len()
            .checked_sub(2)
            .map(|index| &entries.0[index]);
        let mut started = StartedRuns::new();
        let runs = self.shared.runs_for(&route, below, &mut started);
        let entry = RouterEntry {
            key: self.shared.keys.entry(),
            route: Rc::new(route),
            runs,
        };
        let mut next = RouterRetiredValues(entries.0.clone());
        next.0.pop();
        next.0.push(entry);
        // Every page is built before the commit: user code that panics
        // while one is built leaves the stack and the navigators as they
        // were.
        let mut prepared = self.shared.prepare(&next.0);
        let retired = self.shared.commit(std::mem::take(&mut next.0), started);
        let synced = self.shared.sync(&mut prepared);
        drop(prepared);
        drop(retired);
        drop(entries);
        synced
    }

    /// Pop the top navigator route: a popup above the top page if there is
    /// one, on the Router's navigator or on the `Outlet`'s that shows the
    /// top entry, else the top page.
    ///
    /// Answers `Ok(false)` and changes nothing when the only thing left is one
    /// page: a Router always has a location, so it never empties the stack.
    ///
    /// # Errors
    ///
    /// [`RouterError::Disposed`] once the router has unmounted, and
    /// [`RouterError::DuringBuild`] while its UI runtime builds.
    pub fn pop(&self) -> Result<bool, RouterError> {
        self.pop_top(NavigatorHandle::pop)
    }

    /// Pop with `pop` on the navigator that shows the top: a popup above
    /// the outer navigator's top page, else the `Outlet` that shows the top
    /// entry while a popup is above its top page or its run holds another
    /// page, else the outer navigator's top page, unless it is the last.
    fn pop_top(&self, pop: impl FnOnce(&NavigatorHandle) -> bool) -> Result<bool, RouterError> {
        let _editing = self.editable()?;
        let navigator = self.shared.navigator()?;
        if self.popup_on_top(&navigator) {
            return Ok(pop(&navigator));
        }
        if let Some(inner) = self.shared.inner_pop_target() {
            return Ok(pop(&inner));
        }
        if self.shared.stack.borrow().len() <= 1 {
            return Ok(false);
        }
        if let Some(retired) = self.shared.take_unplaced_top() {
            let _told = self.shared.announce_on_exit();
            drop(retired);
            return Ok(true);
        }
        Ok(pop(&navigator))
    }

    /// Pop the top navigator route, as [`pop`](Self::pop) does, delivering
    /// `value` as its result.
    ///
    /// A page pushed with [`push_for_result::<T>`](Self::push_for_result)
    /// resolves to `Ok(Some(value))`; a page whose result is of another type
    /// still pops, and its result resolves to
    /// [`RouteResultError::TypeMismatch`](crate::RouteResultError::TypeMismatch).
    /// Answers `Ok(false)` and changes nothing when the only thing left is one
    /// page; `value` is then dropped.
    ///
    /// # Errors
    ///
    /// [`RouterError::Disposed`] once the router has unmounted, and
    /// [`RouterError::DuringBuild`] while its UI runtime builds.
    pub fn pop_with<T: 'static>(&self, value: T) -> Result<bool, RouterError> {
        self.pop_top(move |navigator| navigator.pop_with(value))
    }

    /// Navigate to `location`: derive its stack with
    /// [`Routable::back_stack`] and reconcile the current stack to it.
    ///
    /// The pages both stacks share from the bottom stay mounted with their
    /// state. When the new stack is a prefix of the current one, the pages
    /// above it pop with their exit transitions. Otherwise the pages above the
    /// shared part are removed, the new pages beneath the new top are added
    /// without a transition, and only the new top runs its entrance. A page below the point where the stacks diverge is
    /// rebuilt from scratch, so its state is not kept.
    ///
    /// # Errors
    ///
    /// [`RouterError::Parse`] when `location` does not parse or matches no
    /// route — the stack is then unchanged — [`RouterError::Disposed`] once
    /// the router has unmounted, and [`RouterError::DuringBuild`] while its UI
    /// runtime builds.
    pub fn go(&self, location: &str) -> Result<(), RouterError> {
        let editing = self.editable()?;
        let path = RoutePath::parse(location)?;
        self.go_within(editing, &path)
    }

    /// [`go`](Self::go) to a location already parsed: how an inbound URL
    /// reaches the router.
    pub(super) fn go_path(&self, path: &RoutePath) -> Result<(), RouterError> {
        let editing = self.editable()?;
        self.go_within(editing, path)
    }

    fn go_within(&self, _editing: Editing<'_>, path: &RoutePath) -> Result<(), RouterError> {
        let _told = self.shared.announce_on_exit();
        let navigator = self.shared.navigator()?;
        // Parsed values can own arbitrary destructors, including values in the
        // retained prefix. Protect them before popup dismissal delivers effects.
        let mut target = RouterRetiredValues(R::back_stack(path)?);
        if target.0.is_empty() {
            return Err(RouterError::Parse(RouteParseError::NoMatch {
                path: path.clone(),
            }));
        }
        // The routes' `==` runs on a snapshot, outside the stack's borrow, and
        // may navigate: only the matching entries still in place are kept.
        let common_prefix = || {
            let entries = self.shared.entries();
            let equal = entries
                .0
                .iter()
                .zip(&target.0)
                .take_while(|(entry, target)| *entry.route == **target)
                .count();
            let stack = self.shared.stack.borrow();
            let shared_len = stack
                .iter()
                .zip(&entries.0[..equal])
                .take_while(|(entry, kept)| entry.key == kept.key)
                .count();
            (shared_len, stack.len())
        };
        let mut prefix = common_prefix();
        if prefix.0 != target.0.len() {
            self.dismiss_popups(&navigator);
            self.mounted()?;
            // Popup observers may have navigated again. No cached index or
            // kept-entry identity survives that user-effect boundary.
            prefix = common_prefix();
        }
        let (shared_len, current_len) = prefix;
        if shared_len == target.0.len() && shared_len == current_len {
            return Ok(());
        }
        let mut next = RouterRetiredValues(self.shared.stack.borrow()[..shared_len].to_vec());
        // The admitted values move into entries one at a time, the rest
        // staying in a guard, so an unwind retires them instead of dropping
        // them.
        let mut added = RouterRetiredValues(target.0.split_off(shared_len));
        added.0.reverse();
        let mut started = StartedRuns::new();
        while let Some(route) = added.0.pop() {
            let runs = self.shared.runs_for(&route, next.0.last(), &mut started);
            next.0.push(RouterEntry {
                key: self.shared.keys.entry(),
                route: Rc::new(route),
                runs,
            });
        }
        // Every page is built before the commit: user code that panics
        // while one is built leaves the stack and the navigators as they
        // were.
        let mut prepared = self.shared.prepare(&next.0);
        let retired = self.shared.commit(std::mem::take(&mut next.0), started);
        let synced = self.shared.sync(&mut prepared);
        drop(prepared);
        drop(retired);
        synced
    }

    /// The current location: the top route's path.
    #[must_use]
    pub fn location(&self) -> RoutePath {
        self.shared
            .location()
            .expect("BUG: a Router's stack always holds a page once it is built")
    }

    /// The top route. Its `Clone` runs after the router's stack is released,
    /// so it may drive this router.
    #[must_use]
    pub fn current(&self) -> R {
        let routes = self.shared.routes();
        let top = routes
            .0
            .last()
            .expect("BUG: a Router's stack always holds a page once it is built");
        R::clone(top)
    }

    /// The route stack, bottom to top, as every committed edit left it: what
    /// an application saves to reopen with
    /// [`Router::from_stack`](super::Router::from_stack).
    ///
    /// Popups are not on it: they belong to the page beneath them. The routes
    /// are cloned after the router's stack is released, so a route's `Clone`
    /// may drive this router; the result is the stack as it was when read.
    #[must_use]
    pub fn stack(&self) -> Vec<R> {
        let routes = self.shared.routes();
        clone_routes(routes.0.iter().map(|route| &**route))
    }

    /// Whether a [`pop`](Self::pop) would remove a page: more than one page is
    /// on the stack.
    #[must_use]
    pub fn can_pop(&self) -> bool {
        self.shared.stack.borrow().len() > 1
    }
}

impl<R: Routable> Listenable for RouterHandle<R> {
    /// Once the router has unmounted the listener is dropped, not kept: it
    /// would never be told, and one holding this handle would keep the
    /// router's state alive.
    fn listen(&self, listener: ListenerCallback) -> flui_foundation::Subscription {
        let notifier = &self.shared.announcer.notifier;
        let subscription = notifier.listen(listener);
        if !self.shared.mounted.get() {
            // Unmounted: the listener would never be told — drop it and hand
            // the caller the inert form.
            drop(subscription);
            return Subscription::inert();
        }
        subscription
    }
    fn listen_with_recovery(&self, relay: ListenerObserver) -> flui_foundation::Subscription {
        let notifier = &self.shared.announcer.notifier;
        let subscription = notifier.listen_with_recovery(relay);
        if !self.shared.mounted.get() {
            // Unmounted: the relay would never be told — drop it and hand
            // the caller the inert form.
            drop(subscription);
            return Subscription::inert();
        }
        subscription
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
    /// The Router this handle names has unmounted.
    #[error("the Router this handle names has been disposed")]
    Disposed,
    /// The location did not produce a route.
    #[error(transparent)]
    Parse(#[from] RouteParseError),
    /// A router was asked to open on an empty stack; it needs a page.
    #[error("a Router cannot open on an empty stack")]
    EmptyStack,
    /// The edit was made while the router's UI runtime was building, and
    /// refused: `build` describes the tree and drives nothing (ADR-0330 §3).
    /// Navigate from an event callback, a lifecycle hook or a post-frame
    /// callback.
    #[error("a Router was edited during build")]
    DuringBuild,
}
