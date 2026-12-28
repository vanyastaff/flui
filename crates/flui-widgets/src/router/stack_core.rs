//! [`StackCore`]: what a [`RouterHandle`](super::RouterHandle) of any level
//! drives, and its two forms, the Router's own stack and one run of it
//! (ADR-0443 §2).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::{ListenerCallback, ListenerObserver, Subscription};
use flui_view::BuildContext;
use flui_view::navigation::RoutePath;

use super::__derive::Nest;
use super::blocker::{BlockerCallback, BlockerId, BlockerPredicate};
use super::guard::NavigationCause;
use super::handle::RouterError;
use super::level::{LevelHost, RouteValue, RunRouter};
use super::level_routes::LevelRoutes;
use super::placement::OWN_TYPE;
use super::recheck::Recheck;
use super::restore::Restore;
use super::routable::Routable;
use super::router::{RouterRetiredValues, RouterShared, clone_routes, paths};
use super::run::NestLevel;
use crate::navigator::PageHandle;
use crate::navigator::awaited_result::AwaitedResult;
use crate::navigator::route::AnyResult;

/// The stack a handle of `R` reads and edits, whatever the route type of the
/// Router that owns it.
pub(super) trait StackCore<R: Routable> {
    /// Whether edits still reach a stack: the Router is mounted, and a run's
    /// is on its stack.
    fn is_live(&self) -> bool;

    /// The printed path of each route, bottom to top, for `Debug`.
    fn paths(&self) -> Vec<String>;

    /// The routes, bottom to top.
    fn stack(&self) -> Vec<R>;

    /// The routes, with the stacks of the branches their runs do not show.
    fn save(&self) -> Restore<R>;

    /// The top route; `None` for a stack that holds none.
    fn current(&self) -> Option<R>;

    /// The top route's path.
    fn location(&self) -> Option<RoutePath>;

    /// Whether a pop would remove a page.
    fn can_pop(&self) -> bool;

    /// Push `route`, whose entry owns `result`.
    fn push(&self, route: R, result: Option<Box<dyn AwaitedResult>>) -> Result<(), RouterError>;

    /// Replace the top route with `route`.
    fn replace(&self, route: R) -> Result<(), RouterError>;

    /// Pop the top, with the value taken out of `result` when it goes.
    fn pop(&self, result: &mut Option<AnyResult>) -> Result<bool, RouterError>;

    /// Reconcile to the stack `location` derives.
    fn go(&self, location: &str) -> Result<(), RouterError>;

    /// Ask the guard about the whole stack of the Router again.
    fn recheck(&self) -> Result<Recheck, RouterError>;

    /// Tell `listener` of each change of the stack.
    fn listen(&self, listener: ListenerCallback) -> Subscription;

    /// Tell `relay` of each change of the stack, inside the delivery's
    /// recovery scope.
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription;

    /// Subscribe `ctx` to rebuild whenever the stack commits a change.
    fn watch(&self, ctx: &dyn BuildContext);

    /// Register a mounted [`NavigationBlocker`](super::NavigationBlocker) on
    /// this router.
    fn register_blocker(
        &self,
        predicate: Rc<RefCell<BlockerPredicate>>,
        on_blocked: Rc<RefCell<Option<BlockerCallback>>>,
        page: Rc<RefCell<Option<PageHandle>>>,
        hidden: Rc<Cell<bool>>,
    ) -> BlockerId;

    /// Unregister a previously registered [`NavigationBlocker`](super::NavigationBlocker).
    fn unregister_blocker(&self, id: BlockerId);
}

impl<R: Routable> RouterShared<R> {
    /// `subscription`, or, once the router has unmounted, an inert one: the
    /// listener would never be told, and one holding a handle would keep the
    /// router's state alive.
    fn subscribed(&self, subscription: Subscription) -> Subscription {
        if self.mounted.get() {
            return subscription;
        }
        drop(subscription);
        Subscription::inert()
    }
}

impl<R: Routable> StackCore<R> for RouterShared<R> {
    fn is_live(&self) -> bool {
        self.mounted.get()
    }

    fn paths(&self) -> Vec<String> {
        paths(self.routes().0.iter().map(|route| &**route))
    }

    fn stack(&self) -> Vec<R> {
        clone_routes(self.routes().0.iter().map(|route| &**route))
    }

    fn save(&self) -> Restore<R> {
        let (level, above) = self.level_routes(None);
        let route = |route: &RouteValue| {
            let route = route.downcast_ref::<R>();
            route.expect(OWN_TYPE).clone()
        };
        Restore::saved(level.read(above, &route))
    }

    fn current(&self) -> Option<R> {
        self.routes().0.last().map(|route| R::clone(route))
    }

    fn location(&self) -> Option<RoutePath> {
        self.top_location()
    }

    fn can_pop(&self) -> bool {
        self.stack.borrow().len() > 1
    }

    fn push(&self, route: R, result: Option<Box<dyn AwaitedResult>>) -> Result<(), RouterError> {
        RouterShared::push(self, Rc::new(route), None, result)
    }

    fn replace(&self, route: R) -> Result<(), RouterError> {
        RouterShared::replace(self, Rc::new(route), None)
    }

    fn pop(&self, result: &mut Option<AnyResult>) -> Result<bool, RouterError> {
        self.pop_top(None, result)
    }

    fn go(&self, location: &str) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        self.go_path(&RoutePath::parse(location)?, NavigationCause::Go)
    }

    fn recheck(&self) -> Result<Recheck, RouterError> {
        RouterShared::recheck(self)
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.subscribed(self.announcer.notifier.listen(listener))
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.subscribed(self.announcer.notifier.listen_with_recovery(relay))
    }

    fn watch(&self, ctx: &dyn BuildContext) {
        if let Some(signal) = self.stack_signal {
            let _ = signal.get(ctx);
        }
    }

    fn register_blocker(
        &self,
        predicate: Rc<RefCell<BlockerPredicate>>,
        on_blocked: Rc<RefCell<Option<BlockerCallback>>>,
        page: Rc<RefCell<Option<PageHandle>>>,
        hidden: Rc<Cell<bool>>,
    ) -> BlockerId {
        RouterShared::register_blocker(self, predicate, on_blocked, page, hidden)
    }

    fn unregister_blocker(&self, id: BlockerId) {
        RouterShared::unregister_blocker(self, id);
    }
}

impl<P: Nest<M>, M: 'static> NestLevel<P, M> {
    /// The run's routes, bottom to top. Once the run has left, the one its
    /// shell was last built from: a page of it may still run its exit.
    fn routes(&self) -> RouterRetiredValues<RouteValue> {
        let router = self.host.router().upgrade();
        let mut routes = router.map_or_else(Vec::new, |router| router.routes_in(self.run));
        if routes.is_empty() {
            routes.push(self.shell.route());
        }
        RouterRetiredValues(routes)
    }

    /// The value at this level of `route`, an entry of the run.
    fn child<'a>(&self, route: &'a RouteValue) -> &'a P::Child {
        self.value(&**route)
            .expect("BUG: every entry of a run is the run's `#[nest]` variant")
    }

    /// The Router's state, while the run is on its mounted stack.
    fn live_owner(&self) -> Option<Rc<dyn RunRouter>> {
        self.host.router().upgrade().filter(|router| {
            !matches!(router.require_current(self.run), Err(RouterError::Disposed))
        })
    }

    /// Run `edit` on the Router's state when an edit of the run may run, as
    /// one edit of the Router: the route code that wraps a child included.
    fn edit<O>(
        &self,
        edit: impl FnOnce(&dyn RunRouter) -> Result<O, RouterError>,
    ) -> Result<O, RouterError> {
        let router = self.host.router().upgrade().ok_or(RouterError::Disposed)?;
        let _editing = router.begin_edit()?;
        router.require_current(self.run)?;
        edit(&*router)
    }

    /// `child` as an entry of this run: the variants above it, with the
    /// run's prefix parameters, around it.
    fn wrap(&self, child: P::Child) -> RouteValue {
        self.with_value(&*self.shell.route(), child)
            .expect("BUG: a run's shell route is the run's `#[nest]` variant")
    }

    /// Whether the run's entries changed since it last answered, or since it
    /// was made: the Router tells its listeners of every change of its stack.
    fn changes(&self) -> impl Fn() -> bool + 'static {
        let (router, run) = (self.host.router(), self.run);
        let keys = move || {
            let router = router.upgrade();
            router.map_or_else(Vec::new, |router| router.keys_in(run))
        };
        let told = RefCell::new(keys());
        move || {
            let now = keys();
            let changed = *told.borrow() != now;
            told.replace(now);
            changed
        }
    }
}

impl<P: Nest<M>, M: 'static> StackCore<P::Child> for NestLevel<P, M> {
    fn is_live(&self) -> bool {
        self.live_owner().is_some()
    }

    fn paths(&self) -> Vec<String> {
        paths(self.routes().0.iter().map(|route| self.child(route)))
    }

    fn stack(&self) -> Vec<P::Child> {
        clone_routes(self.routes().0.iter().map(|route| self.child(route)))
    }

    fn save(&self) -> Restore<P::Child> {
        let router = self.host.router().upgrade();
        let level = router.map(|router| router.level_in(self.run));
        let (level, above) = level
            .filter(|(level, _)| !level.is_empty())
            .unwrap_or_else(|| {
                let mut routes = self.routes();
                (LevelRoutes::left(std::mem::take(&mut routes.0)), 0)
            });
        Restore::saved(level.read(above, &|route| self.child(route).clone()))
    }

    fn current(&self) -> Option<P::Child> {
        let routes = self.routes();
        routes.0.last().map(|route| self.child(route).clone())
    }

    fn location(&self) -> Option<RoutePath> {
        let routes = self.routes();
        routes.0.last().map(|route| self.child(route).to_path())
    }

    fn can_pop(&self) -> bool {
        self.host
            .router()
            .upgrade()
            .is_some_and(|router| router.require_current(self.run).is_ok() && router.can_pop())
    }

    fn push(
        &self,
        route: P::Child,
        result: Option<Box<dyn AwaitedResult>>,
    ) -> Result<(), RouterError> {
        self.edit(|router| router.push_in(self.run, self.wrap(route), result))
    }

    fn replace(&self, route: P::Child) -> Result<(), RouterError> {
        self.edit(|router| router.replace_in(self.run, self.wrap(route)))
    }

    fn pop(&self, result: &mut Option<AnyResult>) -> Result<bool, RouterError> {
        self.edit(|router| router.pop_in(self.run, result))
    }

    fn go(&self, location: &str) -> Result<(), RouterError> {
        self.edit(|router| {
            let path = RoutePath::parse(location)?;
            let children = <P::Child as Routable>::back_stack(&path)?;
            let target = children.into_iter().map(|child| self.wrap(child));
            router.go_in(self.run, RouterRetiredValues(target.collect()), &path)
        })
    }

    fn recheck(&self) -> Result<Recheck, RouterError> {
        self.live_owner().ok_or(RouterError::Disposed)?.recheck()
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        let Some(router) = self.live_owner() else {
            return Subscription::inert();
        };
        let changed = self.changes();
        router.listen(Rc::new(move || {
            if changed() {
                listener();
            }
        }))
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        let Some(router) = self.live_owner() else {
            return Subscription::inert();
        };
        let changed = self.changes();
        router.listen_with_recovery(Rc::new(move |scope| {
            if changed() {
                relay(scope);
            }
        }))
    }

    fn watch(&self, ctx: &dyn BuildContext) {
        if let Some(router) = self.host.router().upgrade() {
            router.watch(ctx);
        }
    }

    fn register_blocker(
        &self,
        predicate: Rc<RefCell<BlockerPredicate>>,
        on_blocked: Rc<RefCell<Option<BlockerCallback>>>,
        page: Rc<RefCell<Option<PageHandle>>>,
        hidden: Rc<Cell<bool>>,
    ) -> BlockerId {
        if let Some(router) = self.host.router().upgrade() {
            router.register_blocker(predicate, on_blocked, page, hidden)
        } else {
            BlockerId::new(std::num::NonZeroU64::MIN)
        }
    }

    fn unregister_blocker(&self, id: BlockerId) {
        if let Some(router) = self.host.router().upgrade() {
            router.unregister_blocker(id);
        }
    }
}
