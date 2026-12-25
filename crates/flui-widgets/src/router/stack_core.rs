//! [`StackCore`]: what a [`RouterHandle`](super::RouterHandle) of any level
//! drives, and its two forms, the Router's own stack and one run of it
//! (ADR-0443 §2).

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::{ListenerCallback, ListenerObserver, Subscription};
use flui_view::navigation::RoutePath;

use super::__derive::Nest;
use super::edit::Within;
use super::handle::RouterError;
use super::routable::Routable;
use super::router::{RouterRetiredValues, RouterShared, clone_routes, paths};
use super::run::{NestLevel, PushedPage};
use crate::navigator::NavigatorHandle;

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

    /// The top route.
    fn current(&self) -> R;

    /// The top route's path.
    fn location(&self) -> RoutePath;

    /// Whether a pop would remove a page.
    fn can_pop(&self) -> bool;

    /// Push `route`, placing its page through `pushed`.
    fn push(&self, route: R, pushed: &mut dyn PushedPage) -> Result<(), RouterError>;

    /// Replace the top route with `route`.
    fn replace(&self, route: R) -> Result<(), RouterError>;

    /// Pop the top with `pop`, called at most once with the navigator that
    /// shows it.
    fn pop(&self, pop: &mut dyn FnMut(&NavigatorHandle) -> bool) -> Result<bool, RouterError>;

    /// Reconcile to the stack `location` derives.
    fn go(&self, location: &str) -> Result<(), RouterError>;

    /// Tell `listener` of each change of the stack.
    fn listen(&self, listener: ListenerCallback) -> Subscription;

    /// Tell `relay` of each change of the stack, inside the delivery's
    /// recovery scope.
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription;
}

const HOLDS_A_PAGE: &str = "BUG: a Router's stack always holds a page once it is built";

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

    fn current(&self) -> R {
        R::clone(self.routes().0.last().expect(HOLDS_A_PAGE))
    }

    fn location(&self) -> RoutePath {
        self.top_location().expect(HOLDS_A_PAGE)
    }

    fn can_pop(&self) -> bool {
        self.stack.borrow().len() > 1
    }

    fn push(&self, route: R, pushed: &mut dyn PushedPage) -> Result<(), RouterError> {
        RouterShared::push(self, route, None, pushed)
    }

    fn replace(&self, route: R) -> Result<(), RouterError> {
        RouterShared::replace(self, route, None)
    }

    fn pop(&self, pop: &mut dyn FnMut(&NavigatorHandle) -> bool) -> Result<bool, RouterError> {
        self.pop_top(None, pop)
    }

    fn go(&self, location: &str) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        self.go_path(&RoutePath::parse(location)?)
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.subscribed(self.announcer.notifier.listen(listener))
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.subscribed(self.announcer.notifier.listen_with_recovery(relay))
    }
}

/// The child `route` holds, `route` being an entry of a run of the
/// `#[nest]` variant whose marker is `M`.
fn child<R: Nest<M>, M>(route: &R) -> &R::Child {
    route
        .child()
        .expect("BUG: every entry of a run is the run's `#[nest]` variant")
}

impl<R: Nest<M>, M: 'static> NestLevel<R, M> {
    /// The run's routes, bottom to top. Once the run has left, the one its
    /// shell was last built from: a page of it may still run its exit.
    fn routes(&self) -> RouterRetiredValues<Rc<R>> {
        let mut routes: Vec<Rc<R>> = self.shared.upgrade().map_or_else(Vec::new, |shared| {
            shared
                .stack
                .borrow()
                .iter()
                .filter(|entry| entry.runs.first() == Some(&self.run))
                .map(|entry| Rc::clone(&entry.route))
                .collect()
        });
        if routes.is_empty() {
            routes.push(self.shell.route());
        }
        RouterRetiredValues(routes)
    }

    fn within(&self) -> Within<'_, R> {
        Within {
            run: self.run,
            shell: &self.shell,
        }
    }

    /// The Router's state, while the run is on its mounted stack.
    fn live_owner(&self) -> Option<Rc<RouterShared<R>>> {
        self.shared.upgrade().filter(|shared| {
            !matches!(
                shared.require_current(Some(self.within())),
                Err(RouterError::Disposed)
            )
        })
    }

    /// Run `edit` on the Router's state when an edit of the run may run, as
    /// one edit of the Router: the route code that wraps a child included.
    fn edit<O>(
        &self,
        edit: impl FnOnce(&RouterShared<R>, Option<Within<'_, R>>) -> Result<O, RouterError>,
    ) -> Result<O, RouterError> {
        let shared = self.shared.upgrade().ok_or(RouterError::Disposed)?;
        let _editing = shared.editable()?;
        let within = Some(self.within());
        shared.require_current(within)?;
        edit(&shared, within)
    }

    /// `children` as entries of this run: the variant with the run's prefix
    /// parameters around each.
    fn wrap(&self, children: Vec<R::Child>) -> RouterRetiredValues<R> {
        let like = self.shell.route();
        RouterRetiredValues(
            children
                .into_iter()
                .map(|child| {
                    like.with_child(child)
                        .expect("BUG: a run's shell route is the run's `#[nest]` variant")
                })
                .collect(),
        )
    }

    fn wrap_one(&self, route: R::Child) -> R {
        let like = self.shell.route();
        like.with_child(route)
            .expect("BUG: a run's shell route is the run's `#[nest]` variant")
    }

    /// Whether the run's entries changed since it last answered, or since it
    /// was made: the Router tells its listeners of every change of its stack.
    fn changes(&self) -> impl Fn() -> bool + 'static {
        let (shared, run) = (self.shared.clone(), self.run);
        let keys = move || -> Vec<_> {
            shared.upgrade().map_or_else(Vec::new, |shared| {
                shared
                    .stack
                    .borrow()
                    .iter()
                    .filter(|entry| entry.runs.first() == Some(&run))
                    .map(|entry| entry.key)
                    .collect()
            })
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

impl<R: Nest<M>, M: 'static> StackCore<R::Child> for NestLevel<R, M> {
    fn is_live(&self) -> bool {
        self.live_owner().is_some()
    }

    fn paths(&self) -> Vec<String> {
        paths(self.routes().0.iter().map(|route| child::<R, M>(route)))
    }

    fn stack(&self) -> Vec<R::Child> {
        clone_routes(self.routes().0.iter().map(|route| child::<R, M>(route)))
    }

    fn current(&self) -> R::Child {
        child::<R, M>(self.routes().0.last().expect(HOLDS_A_PAGE)).clone()
    }

    fn location(&self) -> RoutePath {
        child::<R, M>(self.routes().0.last().expect(HOLDS_A_PAGE)).to_path()
    }

    fn can_pop(&self) -> bool {
        self.shared.upgrade().is_some_and(|shared| {
            shared.require_current(Some(self.within())).is_ok() && shared.stack.borrow().len() > 1
        })
    }

    fn push(&self, route: R::Child, pushed: &mut dyn PushedPage) -> Result<(), RouterError> {
        self.edit(|shared, within| shared.push(self.wrap_one(route), within, pushed))
    }

    fn replace(&self, route: R::Child) -> Result<(), RouterError> {
        self.edit(|shared, within| shared.replace(self.wrap_one(route), within))
    }

    fn pop(&self, pop: &mut dyn FnMut(&NavigatorHandle) -> bool) -> Result<bool, RouterError> {
        self.edit(|shared, within| shared.pop_top(within, pop))
    }

    fn go(&self, location: &str) -> Result<(), RouterError> {
        self.edit(|shared, within| {
            let path = RoutePath::parse(location)?;
            let target = self.wrap(<R::Child as Routable>::back_stack(&path)?);
            shared.go_to(target, &path, within)
        })
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        let Some(shared) = self.live_owner() else {
            return Subscription::inert();
        };
        let changed = self.changes();
        StackCore::listen(
            &*shared,
            Rc::new(move || {
                if changed() {
                    listener();
                }
            }),
        )
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        let Some(shared) = self.live_owner() else {
            return Subscription::inert();
        };
        let changed = self.changes();
        StackCore::listen_with_recovery(
            &*shared,
            Rc::new(move |scope| {
                if changed() {
                    relay(scope);
                }
            }),
        )
    }
}
