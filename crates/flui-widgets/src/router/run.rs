//! Entry and run identity of a Router's stack, the map of the pages that
//! show it, and the scope a shell builds its [`Outlet`](super::Outlet)
//! under (ADR-0443 §2).
//!
//! A **run** is a maximal sequence of consecutive entries that are the same
//! `#[nest]` variant with equal prefix parameters. The outer navigator shows
//! one page per entry in no run and one shell page per run; the shell's
//! `Outlet` shows the run's entries on a navigator of its own, a run inside
//! the run as one shell page again. The Router's
//! state owns the entries, the runs and the map from every page, at every
//! level, to what it shows; an `Outlet` owns only its navigator and its page
//! function.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::IdMint;
use flui_foundation::panic::FirstPanic;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{BoxedView, ObjectKey, RebuildHandle, RebuildReason};
use smallvec::SmallVec;

use super::__derive::Nest;
use super::level::{LevelHost, RouteValue, RunRouter};
use super::placement::{Follows, PagesInside};
use super::routable::Routable;
use super::router::{RouterEntry, RouterScope};
use super::stack_core::StackCore;
use crate::navigator::lifecycle::Terminal;
use crate::navigator::page_stack::PagesOf;
use crate::navigator::pop_scope::PartScopes;
use crate::navigator::{NavigatorHandle, NavigatorObserver, RouteTransitionsBuilder};

/// The identity of one entry of a Router's stack: never a route value, so
/// two equal values are two entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct EntryKey(NonZeroU64);

/// The identity of one run of a Router's stack: two runs of equal values
/// are two runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct RunKey(NonZeroU64);

/// The runs that hold an entry, outermost first. Three levels fit inline;
/// a deeper route type spills to the heap rather than failing.
pub(super) type RunPath = SmallVec<[RunKey; 3]>;

/// What one page of a Router shows, at whichever level its navigator is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PageContents {
    /// One entry of the stack.
    Entry(EntryKey),
    /// The shell of a run, whose `Outlet` shows the run's entries.
    Shell(RunKey),
    /// No entry: the page a Router whose stack is empty shows.
    Blank,
}

impl PageContents {
    /// Whether `entry` leaves the stack with the page that shows this.
    pub(super) fn stands_for<R>(self, entry: &RouterEntry<R>) -> bool {
        match self {
            Self::Entry(key) => entry.key == key,
            Self::Shell(run) => entry.runs.contains(&run),
            Self::Blank => false,
        }
    }
}

/// Which record of a run this is. Route code that navigates can drop a run
/// that the edit it ran for then keeps: the run has a new record, that the
/// `Outlet` registered with the old one is not in.
#[derive(Debug, Clone)]
pub(super) struct RecordId(Rc<()>);

impl RecordId {
    /// What tells the shell of this record from its siblings.
    pub(super) fn key(&self) -> ObjectKey {
        ObjectKey::new(&self.0)
    }
}

impl PartialEq for RecordId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// The shell of a run inside a branched one, which `Branches` mounts beside
/// the others: one is shown.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Slot {
    pub(super) run: RunKey,
    pub(super) record: RecordId,
    /// The entry the shell is built from, and its revision.
    pub(super) bottom: (EntryKey, u64),
    pub(super) shown: bool,
}

/// A Router's mints of entry and run keys (ADR-0313).
#[derive(Debug, Default)]
pub(super) struct Keys {
    entries: IdMint<NonZeroU64>,
    runs: IdMint<NonZeroU64>,
}

impl Keys {
    pub(super) fn entry(&self) -> EntryKey {
        // 2^64 entries are not reached within one Router's life.
        EntryKey(
            self.entries
                .next()
                .expect("BUG: a Router's entry keys are not exhausted"),
        )
    }

    pub(super) fn run(&self) -> RunKey {
        RunKey(
            self.runs
                .next()
                .expect("BUG: a Router's run keys are not exhausted"),
        )
    }
}

/// What a Router keeps of one run of its stack.
pub(super) struct RunRecord {
    /// How many runs hold this one's entries, this one included: 1 for a
    /// run the outer navigator shows as a shell.
    pub(super) depth: usize,
    /// The `Outlet` that shows the run's entries, once one registered.
    pub(super) outlet: Option<Rc<dyn RunPlacement>>,
    /// The `Outlet`s mounted for the run while another held it, oldest
    /// first: when the holder leaves, the run passes to the newest still
    /// mounted. A remounted `Outlet` registers before the one it replaces is
    /// disposed, and takes the run over this way. Bounded by the `Outlet`s
    /// mounted under the run's shell: each withdraws its wait when it leaves.
    pub(super) waiting: Vec<RunWaiter>,
    /// How the `Outlet`'s navigator follows the run's entries.
    pub(super) follows: Follows,
    /// The scope of the shell page that was built and may yet mount no
    /// `Outlet`, until that has been looked for.
    pub(super) awaiting: Option<Rc<RunScopeData>>,
    /// The slots the run's `Branches` was last built from, or is about to be.
    pub(super) slots: Vec<Slot>,
    /// The scopes in the shell of each slot its `Branches` mounts, whose page is
    /// the one around the `Branches`.
    pub(super) parts: Vec<(RecordId, Weak<PartScopes>)>,
    /// What was in the slots an edit popped, for their scopes to hear once
    /// `Branches` follows.
    pub(super) left_slots: PagesInside,
    pub(super) id: RecordId,
}

impl RunRecord {
    /// The record of a run at `depth` that no `Outlet` shows yet.
    pub(super) fn new(depth: usize) -> Self {
        Self {
            depth,
            outlet: None,
            waiting: Vec::new(),
            follows: Follows::InStep,
            awaiting: None,
            slots: Vec::new(),
            parts: Vec::new(),
            left_slots: PagesInside::new(),
            id: RecordId(Rc::new(())),
        }
    }
}

/// An `Outlet` waiting for the run another `Outlet` shows.
pub(super) struct RunWaiter {
    /// The waiting `Outlet`'s parts, an `Rc<OutletParts<C>>` erased; weak,
    /// since its state owns them.
    parts: Weak<dyn Any>,
    /// Rebuilds the waiting `Outlet` once it holds the run.
    rebuild: RebuildHandle,
}

/// The route one shell page is built from: the bottom entry of its run, read
/// from the stack each time, so no edit has a copy to keep in step. While
/// the page runs its exit and no entry of the run is left, it is the one the
/// page was last built from.
pub(super) struct ShellRoute {
    router: Weak<dyn RunRouter>,
    run: RunKey,
    /// The route the page was placed with, then the one last built from.
    shown: Terminal<RefCell<RouteValue>>,
}

impl ShellRoute {
    pub(super) fn new(router: Weak<dyn RunRouter>, run: RunKey, route: RouteValue) -> Self {
        Self {
            router,
            run,
            shown: Terminal::new(RefCell::new(route)),
        }
    }

    pub(super) fn route(&self) -> RouteValue {
        let live = self
            .router
            .upgrade()
            .and_then(|router| router.bottom_of(self.run));
        live.unwrap_or_else(|| Rc::clone(&self.shown.borrow()))
    }

    /// The route the page builds from now, kept for its exit. The one it
    /// replaces is dropped with nothing borrowed.
    pub(super) fn show(&self) -> RouteValue {
        let route = self.route();
        let replaced = self.shown.replace(Rc::clone(&route));
        drop(replaced);
        route
    }
}

/// The live route one entry page builds from, refreshed by [`EntryKey`] when
/// an entry's revision advances on an in-place `#[query]` update. Owns its own
/// `RouteValue` copy rather than aliasing `RouterEntry::route` so retiring a
/// replaced entry destroys its route value immediately (ADR-0281).
pub(super) struct EntryRoute {
    router: Weak<dyn RunRouter>,
    key: EntryKey,
    shown_rev: Cell<u64>,
    shown: Terminal<RefCell<RouteValue>>,
}

impl EntryRoute {
    pub(super) fn new(router: Weak<dyn RunRouter>, key: EntryKey, route: RouteValue) -> Self {
        Self {
            router,
            key,
            shown_rev: Cell::new(0),
            shown: Terminal::new(RefCell::new(route)),
        }
    }

    pub(super) fn route(&self) -> RouteValue {
        if let Some((rev, fresh)) = self
            .router
            .upgrade()
            .and_then(|router| router.updated_entry_route(self.key, self.shown_rev.get()))
        {
            self.shown_rev.set(rev);
            let replaced = self.shown.replace(fresh);
            drop(replaced);
        }
        Rc::clone(&self.shown.borrow())
    }

    pub(super) fn show(&self) -> RouteValue {
        self.route()
    }
}

/// The content of a shell page: the Router's page function, run below the
/// scopes of the shell's run, so its context finds the run's handle.
#[derive(Clone)]
pub(super) struct ShellContent {
    pub(super) build: PageContent,
}

impl StatelessView for ShellContent {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        (self.build)(ctx)
    }
}

impl View for ShellContent {
    flui_view::__adopt_element!(flui_view::element::StatelessElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

/// A registered `Outlet` as the Router that owns its run sees it: where the
/// run's pages go and how each is built.
pub(super) trait RunPlacement {
    /// The `Outlet`'s navigator, while the `Outlet` keeps it.
    fn navigator(&self) -> Option<NavigatorHandle>;

    /// Whether this is `Branches`, which mounts [slots](Slot) and has no
    /// navigator to place pages on.
    fn places_slots(&self) -> bool;

    /// The observer that keeps the Router's stack in step with the pops
    /// this placement's navigator makes.
    fn observer(&self) -> &Rc<dyn NavigatorObserver>;

    /// Build the `Outlet` again: its navigator has not mounted, and the build
    /// that mounts it seeds the run's pages.
    fn rebuild(&self);

    /// Whether `parts` are this placement's.
    fn is(&self, parts: &Rc<dyn Any>) -> bool;

    /// Builds the content of a page for a route of the run with the
    /// `Outlet`'s page function of that moment.
    fn page(&self) -> LevelPage;

    /// The label assistive technology announces for `entry`'s page: that of
    /// its value at this level, read at each build.
    fn entry_label(&self, entry: &Rc<EntryRoute>) -> Box<dyn Fn() -> Option<String>>;

    /// The label announced for the page of `shell`, the shell of a run inside
    /// this one: that of the entry it is built from, read at each build.
    fn shell_label(&self, shell: &Rc<ShellRoute>) -> Box<dyn Fn() -> Option<String>>;

    /// What the shell of `run`, a run inside this one whose bottom entry is
    /// `route`, is built under.
    fn nested_scope(
        &self,
        run: RunKey,
        route: &dyn Any,
        shell: &Rc<ShellRoute>,
    ) -> Rc<RunScopeData>;

    /// The `Outlet`'s transitions, read at each build of its pages.
    fn transitions(&self) -> Rc<RefCell<Option<RouteTransitionsBuilder>>>;

    /// The `Outlet`'s transition duration, read when a page is placed.
    fn transition_duration(&self) -> Option<Duration>;
}

/// Builds the content of a page from a route of the Router's own type.
pub(super) type LevelPage = Rc<dyn Fn(&dyn Any, &dyn BuildContext) -> BoxedView>;

/// The content of one page, built at each build of the page.
pub(super) type PageContent = Rc<dyn Fn(&dyn BuildContext) -> BoxedView>;

/// Builds the page for one child route value.
pub(super) type ChildPageBuilder<C> = Rc<dyn Fn(&C, &dyn BuildContext) -> BoxedView>;

/// What an `Outlet` or a `Branches` lends the Router whose run it shows: its navigator, its
/// page function and its transitions, each read when a page builds.
pub(super) struct OutletParts<C: Routable> {
    /// `None` for `Branches`, which mounts a slot for each run inside its own
    /// and places no pages.
    pub(super) navigator: Option<crate::navigator::WeakNavigatorHandle>,
    pub(super) page: Terminal<Rc<RefCell<ChildPageBuilder<C>>>>,
    pub(super) transitions: Terminal<Rc<RefCell<Option<RouteTransitionsBuilder>>>>,
    pub(super) transition_duration: Cell<Option<Duration>>,
}

impl<C: Routable> Drop for OutletParts<C> {
    fn drop(&mut self) {
        let page = self.page.withdraw();
        let transitions = self.transitions.withdraw();
        drop((page, transitions));
    }
}

/// An `Outlet` registered for a run of the `#[nest]` variant of `P` whose
/// marker is `M`.
struct OutletBinding<P: Routable, M> {
    parts: Rc<dyn Any>,
    rebuild: RebuildHandle,
    /// Keeps the Router's stack in step with the pops this `Outlet`'s
    /// navigator makes.
    observer: Rc<dyn NavigatorObserver>,
    /// The level the pages of the run are at.
    level: Rc<NestLevel<P, M>>,
}

impl<P: Nest<M>, M: 'static> OutletBinding<P, M> {
    fn parts(&self) -> &OutletParts<P::Child> {
        self.parts
            .downcast_ref::<OutletParts<P::Child>>()
            .expect("BUG: a binding holds the parts of its run's child type")
    }
}

const IN_THE_RUN: &str = "BUG: every entry of a run is the run's `#[nest]` variant";

impl<P: Nest<M>, M: 'static> RunPlacement for OutletBinding<P, M> {
    fn navigator(&self) -> Option<NavigatorHandle> {
        self.parts().navigator.as_ref()?.upgrade()
    }

    fn places_slots(&self) -> bool {
        self.parts().navigator.is_none()
    }

    fn observer(&self) -> &Rc<dyn NavigatorObserver> {
        &self.observer
    }

    fn rebuild(&self) {
        self.rebuild.schedule(RebuildReason::StateChange);
    }

    fn is(&self, parts: &Rc<dyn Any>) -> bool {
        Rc::ptr_eq(&self.parts, parts)
    }

    fn page(&self) -> LevelPage {
        let page = Terminal::new(Rc::clone(&*self.parts().page));
        let level = Rc::clone(&self.level);
        Rc::new(move |route: &dyn Any, ctx: &dyn BuildContext| {
            let page = page.borrow().clone();
            page(level.value(route).expect(IN_THE_RUN), ctx)
        })
    }

    fn entry_label(&self, entry: &Rc<EntryRoute>) -> Box<dyn Fn() -> Option<String>> {
        let (level, entry) = (Rc::clone(&self.level), Rc::clone(entry));
        Box::new(move || {
            level
                .value(&*entry.route())
                .and_then(Routable::semantics_label)
        })
    }

    fn shell_label(&self, shell: &Rc<ShellRoute>) -> Box<dyn Fn() -> Option<String>> {
        let (level, shell) = (Rc::clone(&self.level), Rc::clone(shell));
        Box::new(move || {
            level
                .value(&*shell.route())
                .and_then(Routable::semantics_label)
        })
    }

    fn nested_scope(
        &self,
        run: RunKey,
        route: &dyn Any,
        shell: &Rc<ShellRoute>,
    ) -> Rc<RunScopeData> {
        let host: Rc<dyn LevelHost<P::Child>> = Rc::<NestLevel<P, M>>::clone(&self.level);
        RunScopeData::new(host, self.level.value(route).expect(IN_THE_RUN), run, shell)
    }

    fn transitions(&self) -> Rc<RefCell<Option<RouteTransitionsBuilder>>> {
        Rc::clone(&*self.parts().transitions)
    }

    fn transition_duration(&self) -> Option<Duration> {
        self.parts().transition_duration.get()
    }
}

/// Why an `Outlet` does not show the run its scope names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutletRefusal {
    /// The run has left the stack, or its Router is gone.
    NoRun,
    /// Another `Outlet` shows the run: this one waits, and takes the run
    /// over when that one leaves.
    Waiting,
}

/// One run of a Router at the child type `C`: what its `Outlet` registers
/// with, and the stack a `RouterHandle<C>` below its shell drives.
pub(super) trait RunLevel<C: Routable>: StackCore<C> {
    /// Show the run's entries on `parts.navigator`, and place each later
    /// edit of the run there. While another `Outlet` shows the run, record
    /// this one as waiting: `rebuild` rebuilds it once it holds the run.
    fn register(
        &self,
        parts: &Rc<OutletParts<C>>,
        rebuild: RebuildHandle,
    ) -> Result<(), OutletRefusal>;

    /// Stop placing the run's pages on `parts.navigator`, or withdraw its
    /// wait; a run this `Outlet` held passes to the newest `Outlet` waiting
    /// for it.
    fn unregister(&self, parts: &Rc<OutletParts<C>>);

    /// Seed the run's pages on the `Outlet`'s navigator, in the build that
    /// mounts it; nothing once it has mounted.
    fn seed(&self);

    /// Whether the run holds `parts` or records it as waiting.
    fn knows(&self, parts: &Rc<OutletParts<C>>) -> bool;

    /// Whether the run's pages are placed on `parts.navigator`.
    fn holds(&self, parts: &Rc<OutletParts<C>>) -> bool;

    /// The runs inside this one, for `Branches` to mount the shell of each.
    /// Those it follows from now on.
    fn slots(&self) -> Vec<Slot>;

    /// The shell of `run`, a run inside this one that `Branches` mounts.
    fn slot_content(&self, run: RunKey) -> Option<PageContent>;

    /// Ask and tell the scopes of `parts`, the shells `Branches` mounts, with
    /// the edits of their entries.
    fn keep_parts(&self, parts: Vec<(RecordId, Weak<PartScopes>)>);
}

/// The run `run` of the `#[nest]` variant of `P` whose marker is `M`, `host`
/// being the level its shell is at.
pub(super) struct NestLevel<P: Routable, M> {
    pub(super) host: Rc<dyn LevelHost<P>>,
    pub(super) run: RunKey,
    /// What the run's shell is built from: any entry of the run gives the
    /// variants and prefix parameters a child is wrapped in.
    pub(super) shell: Rc<ShellRoute>,
    _variant: PhantomData<fn(M)>,
}

impl<P: Routable, M> Clone for NestLevel<P, M> {
    fn clone(&self) -> Self {
        Self {
            host: Rc::clone(&self.host),
            run: self.run,
            shell: Rc::clone(&self.shell),
            _variant: PhantomData,
        }
    }
}

impl<P: Nest<M>, M: 'static> LevelHost<P::Child> for NestLevel<P, M> {
    fn value<'a>(&self, route: &'a dyn Any) -> Option<&'a P::Child> {
        self.host.value(route)?.child()
    }

    fn with_value(&self, like: &dyn Any, value: P::Child) -> Option<RouteValue> {
        let parent = self.host.value(like)?.with_child(value)?;
        self.host.with_value(like, parent)
    }

    fn router(&self) -> Weak<dyn RunRouter> {
        self.host.router()
    }
}

impl<P: Nest<M>, M: 'static> NestLevel<P, M> {
    /// Bind `parts` to the run, whose record holds no `Outlet`: observe its
    /// navigator and, when that is mounted, bring it to the run's entries.
    /// One that is not lets go the pages of a run left before, and is seeded by the build that
    /// mounts it.
    fn bind(
        &self,
        router: &dyn RunRouter,
        parts: Rc<OutletParts<P::Child>>,
        rebuild: RebuildHandle,
    ) {
        let observer = router.observer();
        let navigator = parts
            .navigator
            .as_ref()
            .and_then(crate::navigator::WeakNavigatorHandle::upgrade);
        let held = Rc::clone(&parts);
        let erased: Rc<dyn Any> = parts;
        let binding = Rc::new(OutletBinding::<P, M> {
            rebuild,
            parts: erased,
            observer: Rc::clone(&observer),
            level: Rc::new(self.clone()),
        });
        let bound = {
            let mut runs = router.runs().borrow_mut();
            runs.get_mut(&self.run).map(|record| {
                record.outlet = Some(binding);
            })
        };
        if bound.is_none() {
            return;
        }
        let Some(navigator) = navigator else {
            return;
        };
        // Dropping the pages of a run this widget left is user code: a panic in it leaves the
        // run observed all the same, and an edit in it may have ended the run.
        let mut first = FirstPanic::new();
        if !navigator.is_mounted() {
            first.contain(|| navigator.clear_left_routes());
            if !self.holds(&held) {
                first.resume();
                return;
            }
        }
        navigator.add_observer(observer);
        navigator.set_pages_of(PagesOf::Stack(router.page_stack()));
        if navigator.is_mounted() {
            first.contain(|| router.sync_run(self.run));
        }
        first.resume();
    }
}

impl<P: Nest<M>, M: 'static> RunLevel<P::Child> for NestLevel<P, M> {
    fn register(
        &self,
        parts: &Rc<OutletParts<P::Child>>,
        rebuild: RebuildHandle,
    ) -> Result<(), OutletRefusal> {
        let router = self.host.router().upgrade().ok_or(OutletRefusal::NoRun)?;
        let erased: Rc<dyn Any> = Rc::clone(parts) as Rc<dyn Any>;
        let free = {
            let runs = router.runs().borrow();
            let record = runs.get(&self.run).ok_or(OutletRefusal::NoRun)?;
            match &record.outlet {
                Some(outlet) if outlet.is(&erased) => return Ok(()),
                outlet => outlet.is_none(),
            }
        };
        if free {
            self.bind(&*router, Rc::clone(parts), rebuild);
            return Ok(());
        }
        let parts = Rc::downgrade(&erased);
        let replaced = {
            let mut runs = router.runs().borrow_mut();
            let record = runs.get_mut(&self.run).ok_or(OutletRefusal::NoRun)?;
            let replaced = record
                .waiting
                .iter()
                .position(|waiter| waiter.parts.ptr_eq(&parts))
                .map(|index| record.waiting.remove(index));
            record.waiting.push(RunWaiter { parts, rebuild });
            replaced
        };
        drop(replaced);
        Err(OutletRefusal::Waiting)
    }

    fn unregister(&self, parts: &Rc<OutletParts<P::Child>>) {
        let Some(router) = self.host.router().upgrade() else {
            return;
        };
        let erased: Rc<dyn Any> = Rc::clone(parts) as Rc<dyn Any>;
        let weak = Rc::downgrade(&erased);
        let (binding, successor, dropped) = {
            let mut runs = router.runs().borrow_mut();
            let Some(record) = runs.get_mut(&self.run) else {
                return;
            };
            let mut dropped: SmallVec<[RunWaiter; 2]> = SmallVec::new();
            if let Some(index) = record
                .waiting
                .iter()
                .position(|waiter| waiter.parts.ptr_eq(&weak))
            {
                dropped.push(record.waiting.remove(index));
            }
            let holds = record
                .outlet
                .as_ref()
                .is_some_and(|outlet| outlet.is(&erased));
            if holds {
                let mut successor = None;
                while let Some(waiter) = record.waiting.pop() {
                    let parts = waiter
                        .parts
                        .upgrade()
                        .filter(|_| waiter.rebuild.is_active())
                        .and_then(|parts| parts.downcast::<OutletParts<P::Child>>().ok());
                    match parts {
                        Some(parts) => {
                            successor = Some((parts, waiter));
                            break;
                        }
                        None => dropped.push(waiter),
                    }
                }
                (record.outlet.take(), successor, dropped)
            } else {
                (None, None, dropped)
            }
        };
        drop(dropped);
        let Some(binding) = binding else {
            return;
        };
        router.release_placement(&*binding);
        drop(binding);
        if let Some((parts, waiter)) = successor {
            // Its next build mounts its navigator and seeds the pages.
            waiter.rebuild.schedule(RebuildReason::StateChange);
            self.bind(&*router, parts, waiter.rebuild);
        }
    }

    fn seed(&self) {
        if let Some(router) = self.host.router().upgrade() {
            router.seed_run(self.run);
        }
    }

    fn knows(&self, parts: &Rc<OutletParts<P::Child>>) -> bool {
        let erased: Rc<dyn Any> = Rc::clone(parts) as Rc<dyn Any>;
        let weak = Rc::downgrade(&erased);
        self.host.router().upgrade().is_some_and(|router| {
            router.runs().borrow().get(&self.run).is_some_and(|record| {
                record
                    .outlet
                    .as_ref()
                    .is_some_and(|outlet| outlet.is(&erased))
                    || record.waiting.iter().any(|w| w.parts.ptr_eq(&weak))
            })
        })
    }

    fn holds(&self, parts: &Rc<OutletParts<P::Child>>) -> bool {
        let Some(router) = self.host.router().upgrade() else {
            return false;
        };
        let erased: Rc<dyn Any> = Rc::clone(parts) as Rc<dyn Any>;
        router.runs().borrow().get(&self.run).is_some_and(|record| {
            record
                .outlet
                .as_ref()
                .is_some_and(|outlet| outlet.is(&erased))
        })
    }

    fn slots(&self) -> Vec<Slot> {
        let router = self.host.router().upgrade();
        router.map_or_default(|router| router.slots_built(self.run))
    }

    fn slot_content(&self, run: RunKey) -> Option<PageContent> {
        self.host.router().upgrade()?.slot_content(self.run, run)
    }

    fn keep_parts(&self, parts: Vec<(RecordId, Weak<PartScopes>)>) {
        if let Some(router) = self.host.router().upgrade() {
            router.keep_parts(self.run, parts);
        }
    }
}

/// Builds the level of one run: see [`nest_level`].
pub(super) type MakeLevel<P> = fn(Rc<dyn LevelHost<P>>, RunKey, Rc<ShellRoute>) -> Rc<dyn Any>;

/// The level an `Outlet` of the child of the `#[nest]` variant of `P` whose
/// marker is `M` reaches the run `run` through, `host` being the level of the
/// run's shell: an `Rc<dyn RunLevel<P::Child>>`, erased so a scope that does
/// not know the type carries it.
pub(super) fn nest_level<P: Nest<M>, M: 'static>(
    host: Rc<dyn LevelHost<P>>,
    run: RunKey,
    shell: Rc<ShellRoute>,
) -> Rc<dyn Any> {
    let level: Rc<dyn RunLevel<P::Child>> = Rc::new(NestLevel::<P, M> {
        host,
        run,
        shell,
        _variant: PhantomData,
    });
    Rc::new(level)
}

/// What a shell's `RunScope` tells the `Outlet` below it.
pub(super) struct RunScopeData {
    /// The `#[nest]` variant's name, for a report.
    pub(super) variant: &'static str,
    pub(super) child_name: &'static str,
    /// An `Rc<dyn RunLevel<C>>` for the run's child type `C`.
    pub(super) level: Rc<dyn Any>,
    /// Builds the shell under this scope and that of `C`'s handle.
    pub(super) scope: ShellScope,
    /// Whether the `Outlet` of the run has been looked for, once the shell
    /// was laid out.
    pub(super) looked: Cell<bool>,
    /// Whether an `Outlet` of another child type reported that it shows
    /// nothing here: the shell mounts one, so the lack of one is no news.
    pub(super) mismatched: Cell<bool>,
}

impl RunScopeData {
    /// What the shell of `run` is built under: `value` is the `#[nest]`
    /// variant the run is of, at the level `host`.
    pub(super) fn new<P: Routable>(
        host: Rc<dyn LevelHost<P>>,
        value: &P,
        run: RunKey,
        shell: &Rc<ShellRoute>,
    ) -> Rc<Self> {
        let site = value.__nest_site().expect(IN_THE_RUN);
        Rc::new(Self {
            variant: site.variant_name(),
            child_name: site.child_type_name(),
            level: site.level(host, run, Rc::clone(shell)),
            scope: site.scope(),
            looked: Cell::new(false),
            mismatched: Cell::new(false),
        })
    }
}

/// Builds a shell under the scopes `data` stands for.
pub(super) type ShellScope = fn(&Rc<RunScopeData>, BoxedView) -> BoxedView;

/// `shell` under the scope its `Outlet<C>` finds its run through, and under
/// the one `Router::<C>::of` finds the run's handle through: one level
/// serves both, for the shell's own controls and every page of the run.
pub(super) fn scope_shell<C: Routable>(data: &Rc<RunScopeData>, shell: BoxedView) -> BoxedView {
    let level = data
        .level
        .downcast_ref::<Rc<dyn RunLevel<C>>>()
        .expect("BUG: a run's level is of the child type its variant nests");
    let core: Rc<dyn StackCore<C>> = Rc::<dyn RunLevel<C>>::clone(level);
    let scope = RunScope {
        data: Rc::clone(data),
        child: shell,
    };
    RouterScope::new(core, scope.boxed()).boxed()
}

/// The scope a shell page is built under: the run the `Outlet` below it
/// shows.
#[derive(Clone)]
pub(super) struct RunScope {
    pub(super) data: Rc<RunScopeData>,
    pub(super) child: BoxedView,
}

impl InheritedView for RunScope {
    type Data = Rc<RunScopeData>;

    fn data(&self) -> &Self::Data {
        &self.data
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    /// A shell page keeps one run for its life, so a rebuild names the same
    /// scope data.
    fn update_should_notify(&self, old: &Self) -> bool {
        !Rc::ptr_eq(&self.data, &old.data)
    }
}

impl View for RunScope {
    flui_view::__adopt_element!(flui_view::element::InheritedElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::inherited(self)
    }
}
