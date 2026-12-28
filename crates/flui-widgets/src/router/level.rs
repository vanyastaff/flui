//! One level of a Router's typed stack, whatever the route type of the
//! Router (ADR-0443 §2).
//!
//! An entry holds one value of the Router's own type `R`; a run of a
//! `#[nest]` variant shows the part of it that is the variant's child, and a
//! run inside that run the child's child. No code names `R` and the type at
//! depth three together, so the values cross levels erased, as a
//! [`RouteValue`]: a [`LevelHost`] knows how to reach the value at its own
//! level in one, and each level builds the host of the next from its own.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::{ListenerCallback, ListenerObserver, Subscription};
use flui_view::BuildContext;
use flui_view::navigation::RoutePath;
use rustc_hash::FxHashMap;

use super::blocker::{BlockerCallback, BlockerId, BlockerPredicate};
use super::guard::{NavigationCause, Redirects};
use super::handle::RouterError;
use super::parked::ParkedRoutes;
use super::recheck::Recheck;
use super::routable::Routable;
use super::router::{Editing, RouterRetiredValues, RouterShared};
use super::run::{EntryKey, PageContent, RecordId, RunKey, RunPlacement, RunRecord, Slot};
use super::stack_core::StackCore;
use crate::navigator::awaited_result::AwaitedResult;
use crate::navigator::page_stack::PageStack;
use crate::navigator::pop_scope::PartScopes;
use crate::navigator::route::AnyResult;
use crate::navigator::{NavigatorObserver, PageHandle};

/// The route value of an entry, of the Router's own type `R`, erased: an
/// `Rc<R>`.
pub(super) type RouteValue = Rc<dyn Any>;

/// Where a level of the route type `P` finds its values in the Router's.
pub(super) trait LevelHost<P: Routable> {
    /// The value at this level of `route`, a value of the Router's own type;
    /// `None` when `route` is of another variant above this level.
    fn value<'a>(&self, route: &'a dyn Any) -> Option<&'a P>;

    /// `like` with `value` at this level: every variant above, and its prefix
    /// parameters, stay those of `like`.
    fn with_value(&self, like: &dyn Any, value: P) -> Option<RouteValue>;

    /// The Router.
    fn router(&self) -> Weak<dyn RunRouter>;
}

/// The Router's own level: its values are the entries'.
pub(super) struct RootLevel<R: Routable>(pub(super) Weak<RouterShared<R>>);

impl<R: Routable> LevelHost<R> for RootLevel<R> {
    fn value<'a>(&self, route: &'a dyn Any) -> Option<&'a R> {
        route.downcast_ref()
    }

    fn with_value(&self, _like: &dyn Any, value: R) -> Option<RouteValue> {
        Some(Rc::new(value))
    }

    fn router(&self) -> Weak<dyn RunRouter> {
        self.0.clone()
    }
}

/// The Router that owns a run, as the run's level drives it: everything the
/// level needs that is addressed by the run's key and not by a route type.
pub(super) trait RunRouter {
    fn runs(&self) -> &RefCell<FxHashMap<RunKey, RunRecord>>;

    /// The route of each entry of `run`, bottom to top, parked ones included.
    fn routes_in(&self, run: RunKey) -> Vec<RouteValue>;

    /// See [`RouterShared::parked_routes`].
    fn parked_in(&self, run: RunKey) -> (Vec<ParkedRoutes>, usize);

    /// The route of the bottom entry of `run`, a parked one included.
    fn bottom_of(&self, run: RunKey) -> Option<RouteValue>;

    /// A cloned route value for `key` if its revision differs from `seen_rev`,
    /// so in-place `#[query]` updates refresh the page without aliasing
    /// `RouterEntry::route`'s `Rc` (ADR-0281).
    fn updated_entry_route(&self, key: EntryKey, seen_rev: u64) -> Option<(u64, RouteValue)>;

    /// The key of each entry of `run`, bottom to top, parked ones included.
    fn keys_in(&self, run: RunKey) -> Vec<(EntryKey, u64)>;

    /// See [`RouterShared::editable`].
    fn begin_edit(&self) -> Result<Editing<'_>, RouterError>;

    /// See [`RouterShared::require_current`].
    fn require_current(&self, run: RunKey) -> Result<(), RouterError>;

    /// Whether the whole stack holds an entry to go back to.
    fn can_pop(&self) -> bool;

    fn push_in(
        &self,
        run: RunKey,
        route: RouteValue,
        result: Option<Box<dyn AwaitedResult>>,
    ) -> Result<(), RouterError>;

    fn replace_in(&self, run: RunKey, route: RouteValue) -> Result<(), RouterError>;

    fn pop_in(&self, run: RunKey, result: &mut Option<AnyResult>) -> Result<bool, RouterError>;

    /// Reconcile the entries of `run` to `target`, derived from `path`.
    fn go_in(
        &self,
        run: RunKey,
        target: RouterRetiredValues<RouteValue>,
        path: &RoutePath,
    ) -> Result<(), RouterError>;

    /// See [`RouterShared::recheck`].
    fn recheck(&self) -> Result<Recheck, RouterError>;

    fn listen(&self, listener: ListenerCallback) -> Subscription;

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription;

    fn watch(&self, ctx: &dyn BuildContext);

    fn register_blocker(
        &self,
        predicate: Rc<RefCell<BlockerPredicate>>,
        on_blocked: Rc<RefCell<Option<BlockerCallback>>>,
        page: Rc<RefCell<Option<PageHandle>>>,
        hidden: Rc<Cell<bool>>,
    ) -> BlockerId;

    fn unregister_blocker(&self, id: BlockerId);

    /// See [`RouterShared::observer`].
    fn observer(&self) -> Rc<dyn NavigatorObserver>;

    /// See [`RouterShared::page_stack`].
    fn page_stack(&self) -> Weak<dyn PageStack>;

    /// See [`RouterShared::sync_run`].
    fn sync_run(&self, run: RunKey);

    /// See [`RouterShared::seed_run`].
    fn seed_run(&self, run: RunKey);

    /// The slots of `run`, as its `Branches` builds from them: a sync that
    /// finds the same asks for no build.
    fn slots_built(&self, run: RunKey) -> Vec<Slot>;

    /// See [`RouterShared::slot_content`].
    fn slot_content(&self, within: RunKey, run: RunKey) -> Option<PageContent>;

    /// Keep the scopes of the shells the `Branches` that shows `run` mounts.
    fn keep_parts(&self, run: RunKey, parts: Vec<(RecordId, Weak<PartScopes>)>);

    /// See [`RouterShared::release_placement`].
    fn release_placement(&self, placement: &dyn RunPlacement);
}

/// A route a level of this Router composed, as its own type.
fn own<R: Routable>(route: RouteValue) -> Rc<R> {
    route
        .downcast()
        .expect("BUG: a level composes values of its own Router's route type")
}

impl<R: Routable> RunRouter for RouterShared<R> {
    fn runs(&self) -> &RefCell<FxHashMap<RunKey, RunRecord>> {
        &self.runs
    }

    fn routes_in(&self, run: RunKey) -> Vec<RouteValue> {
        let held = self.entries_in(run).into_iter();
        held.map(|entry| entry.route as RouteValue).collect()
    }

    fn parked_in(&self, run: RunKey) -> (Vec<ParkedRoutes>, usize) {
        self.parked_routes(Some(run))
    }

    fn bottom_of(&self, run: RunKey) -> Option<RouteValue> {
        let bottom = {
            let stack = self.stack.borrow();
            let bottom = stack.iter().find(|entry| entry.runs.contains(&run));
            bottom.map(|bottom| Rc::clone(&bottom.route))
        };
        let bottom = bottom.or_else(|| Some(self.entries_in(run).into_iter().next()?.route));
        Some(bottom? as RouteValue)
    }

    fn updated_entry_route(&self, key: EntryKey, seen_rev: u64) -> Option<(u64, RouteValue)> {
        let found = self
            .stack
            .borrow()
            .iter()
            .find(|entry| entry.key == key)
            .filter(|entry| entry.revision != seen_rev)
            .map(|entry| (entry.revision, Rc::clone(&entry.route)))
            .or_else(|| {
                self.parked
                    .borrow()
                    .iter()
                    .flat_map(|run| &run.entries)
                    .find(|entry| entry.key == key)
                    .filter(|entry| entry.revision != seen_rev)
                    .map(|entry| (entry.revision, Rc::clone(&entry.route)))
            });
        let (rev, route) = found?;
        Some((rev, Rc::new((*route).clone()) as RouteValue))
    }

    fn keys_in(&self, run: RunKey) -> Vec<(EntryKey, u64)> {
        let held = self.entries_in(run).into_iter();
        held.map(|entry| (entry.key, entry.revision)).collect()
    }

    fn begin_edit(&self) -> Result<Editing<'_>, RouterError> {
        self.editable()
    }

    fn require_current(&self, run: RunKey) -> Result<(), RouterError> {
        Self::require_current(self, Some(run))
    }

    fn can_pop(&self) -> bool {
        StackCore::can_pop(self)
    }

    fn push_in(
        &self,
        run: RunKey,
        route: RouteValue,
        result: Option<Box<dyn AwaitedResult>>,
    ) -> Result<(), RouterError> {
        self.push(own(route), Some(run), result)
    }

    fn replace_in(&self, run: RunKey, route: RouteValue) -> Result<(), RouterError> {
        self.replace(own(route), Some(run))
    }

    fn pop_in(&self, run: RunKey, result: &mut Option<AnyResult>) -> Result<bool, RouterError> {
        self.pop_top(Some(run), result)
    }

    fn go_in(
        &self,
        run: RunKey,
        mut target: RouterRetiredValues<RouteValue>,
        path: &RoutePath,
    ) -> Result<(), RouterError> {
        let target = std::mem::take(&mut target.0).into_iter().map(own).collect();
        self.go_to(
            RouterRetiredValues(target),
            path,
            Some(run),
            NavigationCause::Go,
            Redirects::default(),
        )
    }

    fn recheck(&self) -> Result<Recheck, RouterError> {
        Self::recheck(self)
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        StackCore::listen(self, listener)
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        StackCore::listen_with_recovery(self, relay)
    }

    fn watch(&self, ctx: &dyn BuildContext) {
        StackCore::watch(self, ctx);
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

    fn observer(&self) -> Rc<dyn NavigatorObserver> {
        Self::observer(self)
    }

    fn page_stack(&self) -> Weak<dyn PageStack> {
        Self::page_stack(self)
    }

    fn sync_run(&self, run: RunKey) {
        Self::sync_run(self, run);
    }

    fn seed_run(&self, run: RunKey) {
        Self::seed_run(self, run);
    }

    fn slots_built(&self, run: RunKey) -> Vec<Slot> {
        let slots = self.slots_in(run);
        if let Some(record) = self.runs.borrow_mut().get_mut(&run) {
            record.slots.clone_from(&slots);
        }
        slots
    }

    fn slot_content(&self, within: RunKey, run: RunKey) -> Option<PageContent> {
        Self::slot_content(self, within, run)
    }

    fn keep_parts(&self, run: RunKey, parts: Vec<(RecordId, Weak<PartScopes>)>) {
        if let Some(record) = self.runs.borrow_mut().get_mut(&run) {
            record.parts = parts;
        }
    }

    fn release_placement(&self, placement: &dyn RunPlacement) {
        Self::release_placement(self, placement);
    }
}

/// A route value of some level, walked from the Router's own type down
/// without naming the types: which runs an entry is held by.
pub(super) trait NestedValue {
    fn as_any(&self) -> &dyn Any;

    /// The child, when this value is of a `#[nest]` variant.
    fn child(&self) -> Option<&dyn NestedValue>;

    /// Whether `other`, a value of the same level, continues a run this value
    /// is in: both are one `#[nest]` variant with one printed prefix. A
    /// prefix with parameters is printed; one without is not.
    fn continues(&self, other: &dyn NestedValue) -> bool;

    /// The branch the child is of, when this value's variant keeps a stack per
    /// branch.
    fn branch(&self) -> Option<usize>;

    /// Whether this value's location is `/`, with no query.
    fn is_root(&self) -> bool;
}

impl<T: Routable> NestedValue for T {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn child(&self) -> Option<&dyn NestedValue> {
        self.__nest_site().and_then(|site| site.child(self))
    }

    fn continues(&self, other: &dyn NestedValue) -> bool {
        self.__nest_site().is_some_and(|site| {
            other.as_any().downcast_ref::<T>().is_some_and(|other| {
                std::mem::discriminant(other) == site.variant() && site.same_prefix(other, self)
            })
        })
    }

    fn branch(&self) -> Option<usize> {
        self.__nest_site().and_then(|site| site.branch(self))
    }

    fn is_root(&self) -> bool {
        self.__is_root_route() || self.to_path() == RoutePath::root()
    }
}
