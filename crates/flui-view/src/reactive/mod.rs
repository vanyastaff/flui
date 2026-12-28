//! Runtime-scoped signals — ADR-0074, placed by ADR-0085.
//!
//! One [`Reactive`] graph per `BuildOwner` (so per presentation, and every
//! presentation belongs to a UI runtime): an arena of generational slots holding
//! [`Signal`] values, plus the **reader registry** that makes the whole thing
//! worth having:
//!
//! - reading a signal inside `build` (through [`Signal::get`] / [`Signal::with`]
//!   / their `try_` forms, which take any `&S` where `S: ReadScope + ?Sized`,
//!   `BuildContext` included) records the building element as a reader of that
//!   slot — the same class of edge as `depend_on` for an inherited provider,
//!   re-derived from scratch on every build of that element (a build that no
//!   longer reads a signal stops depending on it);
//! - writing a signal ([`SignalWriteExt::set`] / [`SignalWriteExt::update`])
//!   schedules exactly the reader elements on the owner's existing external
//!   inbox ([`RebuildReason::SignalChange`]).
//!
//! # The read contract
//!
//! The handles, the error type and the read contract live in
//! [`flui_foundation::read_scope`] and are re-exported here, so render and
//! animation code can name a `Signal<T>` without depending on this crate. The
//! graph implements [`ReadGraph`] (pure reads, enough for [`Signal::peek`]) and
//! never [`ReaderSink`]: the only sink that subscribes an element is the
//! private `ElementReads`, which `make_build_ctx` mints for the element about
//! to build. A scope built anywhere else reads but subscribes nobody.
//!
//! Nothing here touches the element tree: the only side effect on it is the
//! same `ExternalBuildScheduler::schedule` call a `RebuildHandle` makes, so the
//! depth-ordered drain, the mid-drain absorb budget and the `catch_unwind`
//! around `build` all apply unchanged.
//!
//! Derived values and effects are **not** part of this module: ADR-0075
//! (Proposed) designs them separately, with the glitch-freedom and panic
//! safety the first prototype did not have.
//!
//! Equality is opt-in, never implied: a plain `set` marks readers even when the
//! value is equal (there is no `PartialEq` bound on `T`); only
//! [`SignalWriteExt::set_if_changed`] compares, and says so in its bounds.
//!
//! # Refusals at run time
//!
//! The guard lives in the binding: while an element's
//! `build` runs (`build_or_recover`, the one choke point every element kind
//! builds through, arms it), a **write** ([`SignalError::WrittenDuringBuild`])
//! and a **slot creation** ([`SignalError::CreatedDuringBuild`]) are refused
//! with a typed error and a `tracing::warn!`. Reads are the sanctioned
//! subscription path.
//!
//! # Re-entrancy
//!
//! A read or write closure runs with **no** borrow of the graph held: the
//! slot's value is taken out on loan, the closure runs, the value is put back
//! if the slot is still the same generation. Nested access to a *different*
//! slot is therefore fine (`a.with(ctx, |_| b.get(ctx))`); nested access to the
//! *same* slot finds the value on loan and gets [`SignalError::Reentrant`],
//! never a `RefCell` panic.
//!
//! # Unwind consistency
//!
//! An `update` closure is not a transaction. If it mutates the value and then
//! panics, the partial value is put back, every registered reader is durably
//! enqueued as one batch, and the original panic resumes, provided the closure
//! did not explicitly release that same slot. Rolling arbitrary `T` back would
//! require a separate snapshot/transaction contract; leaving a committed value
//! invisible to the UI is not an acceptable substitute. Explicit release still
//! wins by destroying the slot and its reader set.
//!
//! # Threading
//!
//! Everything here is `!Send + !Sync` — UI runtime-affine like the element tree. A
//! handle carries the id of the graph that minted it, so a handle from UI runtime
//! A used against UI runtime B is [`SignalError::ForeignGraph`], not a silent read
//! of someone else's slot. A cross-thread write is a UI runtime command executed on
//! the owner thread (`UiCommand::SignalWrite` in `flui-app`, carrying a
//! [`SignalSender`]), never a shared cell. The UI runtime routes that command by
//! [`SignalSlot::graph`] to the presentation whose graph minted the slot
//! (ADR-0085 §1).

use rustc_hash::FxHashMap;
use std::any::{Any, type_name};
use std::cell::RefCell;
use std::fmt;
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::generation::GenSlots;
use flui_foundation::panic::{FirstPanic, catch};
pub use flui_foundation::read_scope::{
    ReadGraph, ReadScope, ReaderSink, ScopeRef, Signal, SignalError, SignalSender, SignalSlot,
};
use flui_foundation::trail::{Place, Ran, TRAIL_TARGET, WindowTrail};
use flui_foundation::{
    AtomicIdMint, BuildPhase, BuildPhaseGuard, CreationSite, ElementId, IdExhausted, PressId,
    RebuildReason,
};
use smallvec::SmallVec;

#[cfg(test)]
use crate::owner::ExternalBuildInbox;
use crate::owner::ExternalBuildScheduler;

mod membership;
use membership::Membership;

mod writer;
pub use writer::{
    EventContext, EventContextError, EventError, EventOutcome, WriteTarget, Writer, WriterSource,
    callback, callback_ref, callback_with,
};

/// The process-wide mint that gives every [`Reactive`] graph a distinct id, so
/// a [`SignalSlot`] is meaningful only against the graph that minted it. Ids
/// start at 1, so [`SignalSlot::NO_GRAPH`] is never handed out, and stop at
/// `u32::MAX`, the width a slot carries.
static GRAPH_IDS: AtomicIdMint<NonZeroU32> = AtomicIdMint::new();

/// Takes the next graph id from `mint`. The space is never reused: a reissued
/// id would let a stale [`SignalSlot`] of a dropped graph validate against a
/// live one, so once the last id is issued every later graph is refused.
fn next_graph_id(mint: &AtomicIdMint<NonZeroU32>) -> Result<u32, IdExhausted> {
    mint.next().map(NonZeroU32::get)
}

struct Node {
    live: bool,
    /// The value; `None` while a freed slot, or while a read/write closure
    /// holds it on loan (see the module docs on re-entrancy).
    value: Option<Box<dyn Any>>,
    /// The element whose lifetime owns this slot, if any.
    owner: Option<ElementId>,
    /// Elements that read this slot during their last build.
    element_readers: Membership<ElementId>,
}

/// The build that is running anywhere in a UI runtime: the graph whose element
/// is building, and that element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveBuild {
    graph: u32,
    element: ElementId,
}

/// Which build is running across the graphs of one UI runtime.
///
/// Every presentation has its own [`Reactive`] graph, so a graph's own
/// `building` cannot see another window's build. The UI runtime hands one
/// `BuildInProgress` to every `BuildOwner` it assembles
/// ([`BuildOwner::set_build_in_progress`](crate::owner::BuildOwner::set_build_in_progress));
/// each graph publishes its builds there and consults it before accepting a
/// write or a slot creation, so a write that reaches window A's graph (through
/// the runtime's `Writer` routing) while window B builds is refused with
/// [`SignalError::WrittenDuringBuild`] just like a write into B's own graph.
///
/// Reads need no such cell: a slot minted by another graph is
/// [`SignalError::ForeignGraph`] on read, so a cross-window read is refused
/// rather than left untracked.
///
/// The cell also carries the runtime's [`BuildPhase`], which controllers
/// below this crate consult to refuse a mutation made from `build`.
#[derive(Clone, Default)]
pub struct BuildInProgress {
    active: Rc<std::cell::Cell<Option<ActiveBuild>>>,
    phase: BuildPhase,
}

impl BuildInProgress {
    /// A cell with no build running.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The runtime's build phase: building while any graph sharing this
    /// cell builds an element.
    #[must_use]
    pub fn phase(&self) -> BuildPhase {
        self.phase.clone()
    }
}

impl fmt::Debug for BuildInProgress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BuildInProgress")
            .field(&self.active.get())
            .finish()
    }
}

#[derive(Default)]
struct Inner {
    closed: bool,
    /// The runtime-wide build cell, once the owner is wired into a UI runtime.
    build_in_progress: Option<BuildInProgress>,
    /// What the shared cell held when this graph's current build began, put
    /// back when it ends so a nested build of another graph stays guarded.
    outer_build: Option<ActiveBuild>,
    /// The phase this graph publishes its builds into: its own until it joins
    /// a runtime cell, then the runtime's.
    phase: BuildPhase,
    /// Held while one of this graph's elements builds.
    phase_guard: Option<BuildPhaseGuard>,
    preserving_close: bool,
    nodes: Vec<Node>,
    /// The slots' generations in circulation: minted and stepped through
    /// `GenSlots`, so a slot's ids are never carried twice, and a slot
    /// whose generation space is exhausted closes at its release.
    generations: GenSlots,
    free: Vec<u32>,
    /// Slots each element read during its last build.
    element_reads: FxHashMap<ElementId, Membership<u32>>,
    /// Slots created on behalf of an element (full handles, so a slot that
    /// was released and reused in between is recognised by generation).
    owned_by_element: FxHashMap<ElementId, SmallVec<[SignalSlot; 2]>>,
    /// The element whose `build` is running, if any.
    building: Option<ElementId>,
    /// The read set of the element now building, copied into a reusable buffer
    /// by `begin_element_build`: cleared retaining capacity when the build
    /// completes, restored when it unwinds (a panicking build says nothing
    /// about what it reads).
    previous_reads: Vec<u32>,
    scheduler: Option<ExternalBuildScheduler>,
    /// Where what runs for this graph's window is journaled, while a development agent is
    /// attached (ADR-0496).
    trail: Option<WindowTrail>,
    /// Elements whose `release_element` is running: they admit no new owned
    /// slot.
    retiring: SmallVec<[ElementId; 1]>,
    /// A refused value's destructor is running: a refusal it causes leaks
    /// its value instead of running another destructor.
    destroying_refused: bool,
    /// The press whose callback runs now ([`WriterSource::write_for_press`]).
    answered_press: Option<PressId>,
}

/// The reactive graph of one `BuildOwner` (one UI runtime). Cheap to clone (an
/// `Rc`); `!Send + !Sync` by construction.
#[derive(Clone)]
pub struct Reactive {
    id: u32,
    inner: Rc<RefCell<Inner>>,
}

impl Default for Reactive {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Reactive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("Reactive")
            .field("id", &self.id)
            .field("slots", &inner.nodes.len())
            .field("free", &inner.free.len())
            .field("building", &inner.building)
            .finish()
    }
}

impl Inner {
    /// Put the shared cell back to what it held before this graph's build.
    fn restore_outer_build(&mut self) {
        let outer = self.outer_build.take();
        if let Some(shared) = &self.build_in_progress {
            shared.active.set(outer);
        }
    }

    /// Whether `slot` names a live node carrying the generation the handle
    /// names: the one staleness compare every read, write and put-back runs.
    fn generation_matches(&self, slot: &SignalSlot) -> bool {
        self.nodes
            .get(slot.index() as usize)
            .is_some_and(|node| node.live)
            && self
                .generations
                .generation(slot.index())
                .is_some_and(|live| live.as_u32() == slot.generation())
    }
}

/// A snapshot of one live slot, for tests, tooling and agents
/// ([`Reactive::snapshot`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotInfo {
    /// The slot's handle.
    pub slot: SignalSlot,
    /// Elements registered as readers.
    pub readers: Vec<ElementId>,
    /// The element that owns the slot's lifetime, if any.
    pub owner: Option<ElementId>,
}

/// Whether the log takes the trail's events. A subscriber that panics as it is asked takes none:
/// what runs next is the application's, and runs all the same.
fn is_trail_logged() -> bool {
    catch(|| tracing::enabled!(target: TRAIL_TARGET, tracing::Level::DEBUG)).unwrap_or(false)
}

impl Reactive {
    /// A graph with no scheduler: writes still update values, but no element
    /// is scheduled until the crate-private `set_scheduler` is called (the
    /// `BuildOwner` does that at construction and again when its
    /// frame-request callback changes).
    #[must_use]
    pub fn new() -> Self {
        let id = next_graph_id(&GRAPH_IDS).expect("BUG: reactive graph id space exhausted");
        Self {
            id,
            inner: Rc::new(RefCell::new(Inner::default())),
        }
    }

    /// This graph's id, as carried by every slot it mints.
    #[must_use]
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Route reader scheduling through `scheduler` (the owner's external
    /// inbox).
    pub(crate) fn set_scheduler(&self, scheduler: ExternalBuildScheduler) {
        self.inner.borrow_mut().scheduler = Some(scheduler);
    }

    /// Journal what runs for this graph's window in `trail` from now on.
    pub(crate) fn set_trail(&self, trail: WindowTrail) {
        self.inner.borrow_mut().trail = Some(trail);
    }

    /// Whether anyone reads what runs: an agent's trail, or a terminal that asked for its target.
    pub(crate) fn is_followed(&self) -> bool {
        // Read out of the graph's borrow, which the subscriber is not asked under.
        let has_trail = self.inner.borrow().trail.is_some();
        CreationSite::KEPT && (has_trail || is_trail_logged())
    }

    /// Say in the window's trail what `ran` at `site`, and in the log on the trail's target: the
    /// framework's own code at TRACE, since a person follows the application's. Called
    /// with nothing of the graph borrowed: a subscriber is user code, and one that panics keeps
    /// neither the handler from running nor the write from being told.
    pub(crate) fn ran(&self, site: CreationSite, ran: Ran) {
        if !CreationSite::KEPT {
            return;
        }
        let trail = self.inner.borrow().trail.clone();
        if let Some(trail) = trail {
            trail.add(site, ran.clone());
        }
        if is_trail_logged() {
            let place = Place::of(site);
            let framework = ran.is_framework(place.as_ref());
            let place = place.map(|place| place.to_string());
            drop(catch(|| {
                if framework {
                    tracing::trace!(target: TRAIL_TARGET, at = place, "{ran}");
                } else {
                    tracing::debug!(target: TRAIL_TARGET, at = place, "{ran}");
                }
            }));
        }
    }

    pub(crate) fn withdraw_owner(&self, preserving: bool) {
        let mut inner = self.inner.borrow_mut();
        inner.closed = true;
        inner.preserving_close |= preserving;
        // A closed window must not keep the runtime's other windows from
        // writing: drop the build it may have left published.
        if inner.build_in_progress.as_ref().is_some_and(|shared| {
            shared
                .active
                .get()
                .is_some_and(|active| active.graph == self.id)
        }) {
            inner.restore_outer_build();
        }
        inner.phase_guard = None;
        // Values and scheduler ownership remain in the closed graph; no user
        // destructor is required to revoke their scheduling authority.
    }

    pub(crate) fn owner_closed(&self) -> bool {
        self.inner.borrow().closed
    }

    /// The phase this graph's builds are published into (see
    /// [`BuildInProgress::phase`]).
    pub(crate) fn build_phase(&self) -> BuildPhase {
        self.inner.borrow().phase.clone()
    }

    // ------------------------------------------------------------------ slots

    /// Admit `value` into a fresh slot. A refusal hands the value back, so the
    /// caller destroys it after the graph borrow ends.
    fn alloc<T: 'static>(
        &self,
        value: T,
        owner: Option<ElementId>,
    ) -> Result<SignalSlot, (SignalError, T)> {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return Err((SignalError::OwnerClosed, value));
        }
        if let Some(element) = Self::building_element(&inner, self.id) {
            tracing::warn!(
                target: "flui.signals",
                element = ?element,
                owner = ?owner,
                "refused: a signal was created during build (create it in create_state and hold the handle)"
            );
            return Err((SignalError::CreatedDuringBuild { element }, value));
        }
        if let Some(owner) = owner.filter(|owner| inner.retiring.contains(owner)) {
            // The owner is releasing its slots: a slot admitted now would
            // outlive it, and adding it to that release would let a destructor
            // that recreates itself keep the release running forever. The
            // refusal names a handle that is already released.
            let index = Self::claim_index(&mut inner, None, None);
            let generation = inner
                .generations
                .generation(index)
                .expect("BUG: a claimed slot carries the generation the claim stepped it to");
            Self::release_index(&mut inner, index);
            tracing::debug!(
                target: "flui.signals",
                ?owner,
                "refused: a signal was created for an element that is releasing its signals"
            );
            return Err((
                SignalError::Released {
                    index,
                    generation: generation.as_u32(),
                },
                value,
            ));
        }
        let index = Self::claim_index(&mut inner, Some(Box::new(value)), owner);
        let generation = inner
            .generations
            .generation(index)
            .expect("BUG: a claimed slot carries the generation the claim stepped it to");
        let slot = SignalSlot::new(self.id, index, generation.as_u32());
        if let Some(owner) = owner {
            inner.owned_by_element.entry(owner).or_default().push(slot);
        }
        tracing::trace!(target: "flui.signals", slot = ?slot, owner = ?owner, "signal created");
        Ok(slot)
    }

    /// Takes a free slot under its next generation, or a new slot. A slot
    /// whose generation is exhausted is closed at its release and never
    /// returns to the free list (see [`Self::release_index`]), so no handle of
    /// an earlier occupant can match the new one.
    fn claim_index(
        inner: &mut Inner,
        value: Option<Box<dyn Any>>,
        owner: Option<ElementId>,
    ) -> u32 {
        if let Some(index) = inner.free.pop() {
            inner.generations.mint_recycled(index);
            let node = &mut inner.nodes[index as usize];
            node.live = true;
            node.value = value;
            node.owner = owner;
            node.element_readers.clear();
            index
        } else {
            let index = u32::try_from(inner.nodes.len())
                .expect("BUG: a reactive graph holds at most u32::MAX signal slots");
            inner.nodes.push(Node {
                live: true,
                value,
                owner,
                element_readers: Membership::default(),
            });
            inner.generations.mint_fresh();
            index
        }
    }

    /// Destroy a value [`Self::alloc`] refused, outside the graph borrow.
    ///
    /// A refusal made while another refused value's destructor runs leaks its
    /// value: a destructor that recreates itself would otherwise turn each
    /// refusal into another destructor and another refusal, without bound.
    /// One refused destructor runs at a time per graph. This bounds recursion;
    /// it is not failure-path retention (ADR-0281).
    fn refuse<T>(&self, refused: (SignalError, T)) -> SignalError {
        /// Ends the destroying window even when the destructor unwinds.
        struct Destroying<'a>(&'a RefCell<Inner>);
        impl Drop for Destroying<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().destroying_refused = false;
            }
        }

        let (error, value) = refused;
        let nested = std::mem::replace(&mut self.inner.borrow_mut().destroying_refused, true);
        if nested {
            // Leaked before the diagnostic: running this destructor would
            // recreate the value and refuse it again, without bound.
            #[expect(
                clippy::mem_forget,
                reason = "running this destructor would recreate the value and refuse it again, without bound"
            )]
            std::mem::forget(value);
            tracing::debug!(
                target: "flui.signals",
                %error,
                "a refused value's destructor caused another refusal; that value is retained"
            );
            return error;
        }
        let _destroying = Destroying(&self.inner);
        drop(value);
        error
    }

    fn check(&self, inner: &Inner, slot: SignalSlot) -> Result<(), SignalError> {
        if inner.closed {
            return Err(SignalError::OwnerClosed);
        }
        if slot.graph() != self.id {
            return Err(SignalError::ForeignGraph {
                index: slot.index(),
                graph: slot.graph(),
                this: self.id,
            });
        }
        if inner.generation_matches(&slot) {
            Ok(())
        } else {
            Err(SignalError::Released {
                index: slot.index(),
                generation: slot.generation(),
            })
        }
    }

    /// Create a signal that lives as long as the graph — application-level
    /// state released with the UI runtime. Widget-level state belongs to its
    /// element: use [`Reactive::signal_owned_by`] (or `ctx.signal(..)` from
    /// `create_state`, which does that for you) so the slot is released when
    /// the element unmounts.
    ///
    /// # Errors
    ///
    /// [`SignalError::CreatedDuringBuild`] while an element is building;
    /// [`SignalError::OwnerClosed`] once the graph has closed with its
    /// presentation (a clone of this handle can outlive the window).
    pub fn try_signal<T: 'static>(&self, value: T) -> Result<Signal<T>, SignalError> {
        self.alloc(value, None)
            .map(Signal::from_slot)
            .map_err(|refused| self.refuse(refused))
    }

    /// [`Reactive::try_signal`], panicking on refusal.
    ///
    /// # Panics
    ///
    /// If called while an element is building (see
    /// [`SignalError::CreatedDuringBuild`]), or once the graph has closed (see
    /// [`SignalError::OwnerClosed`]).
    #[must_use]
    pub fn signal<T: 'static>(&self, value: T) -> Signal<T> {
        match self.try_signal(value) {
            Ok(signal) => signal,
            Err(error) => {
                panic!("Reactive::signal: {error} (use try_signal for a fallible creation)")
            }
        }
    }

    /// Create a signal released when `owner` unmounts — the canonical form for
    /// widget-owned state (`BuildContextExt::signal` calls this with the
    /// building element).
    ///
    /// A refused value is dropped after the graph borrow ends, or leaked when
    /// the refusal comes from another refused value's destructor: a value whose
    /// `Drop` recreates itself through this call runs its destructor once, not
    /// without bound.
    ///
    /// # Errors
    ///
    /// [`SignalError::CreatedDuringBuild`] while an element is building;
    /// [`SignalError::Released`] while `owner` is releasing its signals (a
    /// destructor of one of them creating another), since the slot would
    /// outlive its owner; [`SignalError::OwnerClosed`] once the graph has
    /// closed with its presentation.
    pub fn try_signal_owned_by<T: 'static>(
        &self,
        owner: ElementId,
        value: T,
    ) -> Result<Signal<T>, SignalError> {
        self.alloc(value, Some(owner))
            .map(Signal::from_slot)
            .map_err(|refused| self.refuse(refused))
    }

    /// [`Reactive::try_signal_owned_by`], panicking on refusal. The refused
    /// value is destroyed before the panic starts, as by
    /// [`Reactive::try_signal_owned_by`]: a destructor that recreates itself
    /// runs once, not without bound, and not during the unwind.
    ///
    /// # Panics
    ///
    /// If called while an element is building, while `owner` is releasing its
    /// signals, or once the graph has closed.
    #[must_use]
    pub fn signal_owned_by<T: 'static>(&self, owner: ElementId, value: T) -> Signal<T> {
        match self.alloc(value, Some(owner)) {
            Ok(slot) => Signal::from_slot(slot),
            Err(refused) => {
                let error = self.refuse(refused);
                panic!(
                    "Reactive::signal_owned_by: {error} (use try_signal_owned_by for a fallible creation)"
                )
            }
        }
    }

    /// Release a slot explicitly: its value drops, its readers forget it, later
    /// handle use reports [`SignalError::Released`]. A no-op for a handle that
    /// is already stale. Release is authoritative even while the slot's value
    /// is loaned to its own read or update closure. Successful completion retires
    /// that loan normally; after a callback failure its value is destroyed under
    /// containment and the first failure is kept (ADR-0281). Destruction runs
    /// after the graph borrow ends. No readers are invalidated.
    pub fn release(&self, slot: SignalSlot) {
        let retired = {
            let mut inner = self.inner.borrow_mut();
            if self.check(&inner, slot).is_err() {
                return;
            }
            if let Some(owner) = inner.nodes[slot.index() as usize].owner.take()
                && let Some(owned) = inner.owned_by_element.get_mut(&owner)
            {
                owned.retain(|owned_slot| *owned_slot != slot);
                if owned.is_empty() {
                    inner.owned_by_element.remove(&owner);
                }
            }
            Self::release_index(&mut inner, slot.index())
        };
        Self::retire_released(std::iter::once(retired));
        // After retirement: a subscriber failure here owns no released value.
        tracing::trace!(target: "flui.signals", slot = ?slot, "signal released");
    }

    fn release_index(inner: &mut Inner, index: u32) -> Option<Box<dyn Any>> {
        let readers = std::mem::take(&mut inner.nodes[index as usize].element_readers);
        for element in readers.iter() {
            if let Some(reads) = inner.element_reads.get_mut(element) {
                reads.remove(&index);
            }
        }
        let node = &mut inner.nodes[index as usize];
        node.live = false;
        node.owner = None;
        let retired = node.value.take();
        // A slot whose generation space is exhausted closes here: re-listing
        // it would step into a generation one of its old handles carries.
        if inner.generations.peek(index).is_some() {
            inner.free.push(index);
        }
        retired
    }

    /// Bookkeeping is already committed for the whole release batch. Arbitrary
    /// destructors run without a graph borrow, each under containment; after
    /// the first failure the rest are still destroyed and the first failure
    /// is the one resumed (ADR-0281 §3).
    fn retire_released(values: impl IntoIterator<Item = Option<Box<dyn Any>>>) {
        let mut first = FirstPanic::new();
        Self::retire_released_into(values, &mut first);
        raise_held(first);
    }

    /// [`Self::retire_released`] for one batch of a larger release: `first`
    /// is the failure an earlier batch already caught, if any.
    fn retire_released_into(
        values: impl IntoIterator<Item = Option<Box<dyn Any>>>,
        first: &mut FirstPanic,
    ) {
        for value in values {
            first.contain(|| drop(value));
        }
    }

    // ------------------------------------------------------------ elements

    /// Called by `build_or_recover` right before `element`'s `build`: forget
    /// every slot it read last time (retaining `previous_reads` and
    /// `Membership` heap capacity) so this build re-derives the set and
    /// peer scheduling order without heap churn, and arm the build-time
    /// refusals.
    pub(crate) fn begin_element_build(&self, element: ElementId) {
        let mut inner = self.inner.borrow_mut();
        {
            let Inner {
                nodes,
                element_reads,
                previous_reads,
                ..
            } = &mut *inner;
            previous_reads.clear();
            if !element_reads.is_empty()
                && let Some(reads) = element_reads.get_mut(&element)
            {
                previous_reads.extend(reads.iter().copied());
                reads.clear_retaining_capacity();
                for &index in &*previous_reads {
                    if let Some(node) = nodes.get_mut(index as usize) {
                        node.element_readers.remove(&element);
                    }
                }
            }
        }
        inner.building = Some(element);
        let guard = inner.phase.enter();
        inner.phase_guard = Some(guard);
        if let Some(shared) = &inner.build_in_progress {
            let outer = shared.active.replace(Some(ActiveBuild {
                graph: self.id,
                element,
            }));
            inner.outer_build = outer;
        }
    }

    /// The element building right now in this graph, or, failing that, in
    /// another graph of the same UI runtime.
    fn building_element(inner: &Inner, graph: u32) -> Option<ElementId> {
        inner.building.or_else(|| {
            inner
                .build_in_progress
                .as_ref()
                .and_then(|shared| shared.active.get())
                .filter(|active| active.graph != graph)
                .map(|active| active.element)
        })
    }

    /// Join the UI runtime's build cell (see [`BuildInProgress`]).
    pub(crate) fn share_build_in_progress(&self, shared: BuildInProgress) {
        let mut inner = self.inner.borrow_mut();
        inner.phase = shared.phase();
        inner.build_in_progress = Some(shared);
    }

    /// Called by `build_or_recover` right after `element`'s `build` returned
    /// (or unwound).
    ///
    /// `completed` is false when the build unwound: the reads it made before
    /// the panic are kept and the previous read set is restored on top, so a
    /// build that panics before reading a signal stays subscribed and a later
    /// write can rebuild it once the failing condition is fixed.
    pub(crate) fn end_element_build(&self, element: ElementId, completed: bool) {
        let mut inner = self.inner.borrow_mut();
        if inner.building == Some(element) {
            inner.building = None;
            inner.restore_outer_build();
            inner.phase_guard = None;
        }
        if completed {
            inner.previous_reads.clear();
            if !inner.element_reads.is_empty()
                && inner
                    .element_reads
                    .get(&element)
                    .is_some_and(Membership::is_empty)
            {
                inner.element_reads.remove(&element);
            }
            return;
        }
        let Inner {
            nodes,
            element_reads,
            previous_reads,
            ..
        } = &mut *inner;
        for &index in &*previous_reads {
            let Some(node) = nodes.get_mut(index as usize) else {
                continue;
            };
            if !node.live {
                continue;
            }
            node.element_readers.insert(element);
            element_reads.entry(element).or_default().insert(index);
        }
        previous_reads.clear();
    }

    fn forget_element_reads(inner: &mut Inner, element: ElementId) {
        // `HashMap::remove` hashes its key even on an empty table; a graph no
        // element reads pays this branch instead (ADR-0085 §5).
        if inner.element_reads.is_empty() {
            return;
        }
        let Some(reads) = inner.element_reads.remove(&element) else {
            return;
        };
        for index in reads.iter() {
            if let Some(node) = inner.nodes.get_mut(*index as usize) {
                node.element_readers.remove(&element);
            }
        }
    }

    /// Record that `element` (the one building right now) read `slot`.
    pub(crate) fn register_element_reader(&self, slot: SignalSlot, element: ElementId) {
        let mut inner = self.inner.borrow_mut();
        if self.check(&inner, slot).is_err() {
            return;
        }
        let index = slot.index();
        inner.nodes[index as usize].element_readers.insert(element);
        if let Some(reads) = inner.element_reads.get_mut(&element) {
            reads.insert(index);
        } else {
            let mut reads = Membership::default();
            reads.insert(index);
            inner.element_reads.insert(element, reads);
        }
    }

    /// The element unmounted: it reads nothing any more, and every slot
    /// created on its behalf **that is still the generation it created** is
    /// released. A slot the element released earlier and that a later owner
    /// reused is recognised by its generation and left alone.
    ///
    /// While the release runs the element admits no new owned slot: a released
    /// value's destructor that creates one is refused (see
    /// [`Reactive::try_signal_owned_by`]), so the release ends after one pass
    /// and leaves no slot owned by the departed element.
    pub(crate) fn release_element(&self, element: ElementId) {
        let (released, values) = {
            let mut inner = self.inner.borrow_mut();
            if inner.preserving_close {
                return;
            }
            Self::forget_element_reads(&mut inner, element);
            if inner.owned_by_element.is_empty() {
                // No element owns a slot: skip the hashing removal below.
                return;
            }
            // An element that owns no slot releases no value, so no destructor
            // can ask for a new owned slot while it is retiring.
            let Some(owned) = inner.owned_by_element.remove(&element) else {
                return;
            };
            inner.retiring.push(element);
            let mut released: SmallVec<[SignalSlot; 4]> = SmallVec::with_capacity(owned.len());
            let mut values: SmallVec<[Option<Box<dyn Any>>; 4]> =
                SmallVec::with_capacity(owned.len());
            for slot in owned {
                // A closed graph still releases this element's live
                // slots, so `check`'s closed refusal does not apply.
                if slot.graph() == self.id && inner.generation_matches(&slot) {
                    released.push(slot);
                    values.push(Self::release_index(&mut inner, slot.index()));
                }
            }
            (released, values)
        };
        let mut first = FirstPanic::new();
        Self::retire_released_into(values, &mut first);
        {
            let mut inner = self.inner.borrow_mut();
            if let Some(at) = inner.retiring.iter().rposition(|id| *id == element) {
                inner.retiring.swap_remove(at);
            }
        }
        raise_held(first);
        // After retirement: a subscriber failure here owns no released value.
        for slot in released {
            tracing::trace!(
                target: "flui.signals",
                slot = ?slot,
                ?element,
                "signal released with its element"
            );
        }
    }

    /// Elements currently registered as readers of `slot` (test/diagnostic
    /// probe).
    #[must_use]
    pub fn readers_of(&self, slot: SignalSlot) -> Vec<ElementId> {
        let inner = self.inner.borrow();
        match self.check(&inner, slot) {
            Ok(()) => inner.nodes[slot.index() as usize].element_readers.to_vec(),
            Err(_) => Vec::new(),
        }
    }

    /// Every live slot with its readers and owner — the introspection surface
    /// for devtools and agents.
    #[must_use]
    pub fn snapshot(&self) -> Vec<SlotInfo> {
        let inner = self.inner.borrow();
        inner
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.live)
            .map(|(index, node)| {
                let index =
                    u32::try_from(index).expect("BUG: signal slot indices fit u32 at claim");
                let generation = inner
                    .generations
                    .generation(index)
                    .expect("BUG: a live slot carries its generation");
                SlotInfo {
                    slot: SignalSlot::new(self.id, index, generation.as_u32()),
                    readers: node.element_readers.to_vec(),
                    owner: node.owner,
                }
            })
            .collect()
    }

    /// Number of live slots (test/diagnostic probe).
    #[must_use]
    pub fn live_slot_count(&self) -> usize {
        self.inner
            .borrow()
            .nodes
            .iter()
            .filter(|node| node.live)
            .count()
    }
}

// -------------------------------------------------------- take / put back

/// Raise the panic `first` holds. Like the `resume_unwind` it stands for, it
/// raises during an unwind too: every caller holds the first failure of a
/// signal operation, never a later one.
fn raise(first: FirstPanic) -> ! {
    first
        .into_caught()
        .expect("BUG: raise is called only with a held panic")
        .raise()
}

/// [`raise`] when `first` holds a panic; nothing otherwise.
fn raise_held(first: FirstPanic) {
    if first.is_held() {
        raise(first);
    }
}

/// End a call into the user closure `f` once the graph's own state is
/// durable: on a failure `f` and its `outcome` are destroyed under
/// containment and the first failure is raised; otherwise `f` is destroyed
/// last, so a capture whose destructor panics cannot bypass loan restoration
/// or reader invalidation (generated closure drop glue aborts when two
/// captured fields panic, so it must not run inside those steps).
fn settle_opaque<F, R>(mut first: FirstPanic, outcome: Option<R>, f: F) -> R {
    let result = match outcome {
        Some(result) if !first.is_held() => result,
        outcome => {
            crate::drop_contained(f);
            crate::drop_contained(outcome);
            raise(first);
        }
    };
    first.contain(|| drop(f));
    if first.is_held() {
        crate::drop_contained(result);
        raise(first);
    }
    result
}

/// A slot's value on loan to a user closure. Dropping the loan puts the
/// value back (if the slot is still the same generation) — **on unwind
/// too**, so a panicking closure, which `build_or_recover` contains, does
/// not leave the slot permanently [`SignalError::Reentrant`].
struct Loan<'a> {
    graph: &'a Reactive,
    slot: SignalSlot,
    value: Option<Box<dyn Any>>,
}

impl Loan<'_> {
    /// Close the loan while preserving an earlier callback failure. A released
    /// value stays owned here until graph bookkeeping has finished, so opaque
    /// drop glue cannot run inside the restoration boundary.
    fn finish(mut self, preserve_failure: bool) {
        let mut restored = FirstPanic::new();
        restored.contain(|| self.graph.put_back(self.slot, &mut self.value));
        if restored.is_held() {
            crate::drop_contained(self.value.take());
            raise_held(restored);
        }
        let retired = self.value.take();
        if preserve_failure {
            crate::drop_contained(retired);
        } else {
            drop(retired);
        }
    }
}

impl Drop for Loan<'_> {
    fn drop(&mut self) {
        if self.value.is_some() {
            self.graph.put_back(self.slot, &mut self.value);
        }
    }
}

impl Reactive {
    /// Take `slot`'s value out on loan. The borrow of the graph ends before
    /// the caller's closure runs.
    fn loan(&self, slot: SignalSlot) -> Result<Loan<'_>, SignalError> {
        let mut inner = self.inner.borrow_mut();
        self.check(&inner, slot)?;
        let value =
            inner.nodes[slot.index() as usize]
                .value
                .take()
                .ok_or(SignalError::Reentrant {
                    index: slot.index(),
                })?;
        Ok(Loan {
            graph: self,
            slot,
            value: Some(value),
        })
    }

    /// Restore a live loan. A released or reused slot leaves the value owned by
    /// the loan so retirement happens outside the graph borrow.
    fn put_back(&self, slot: SignalSlot, value: &mut Option<Box<dyn Any>>) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed
            && slot.graph() == self.id
            && inner.generation_matches(&slot)
            && let Some(node) = inner.nodes.get_mut(slot.index() as usize)
            && node.value.is_none()
        {
            node.value = value.take();
            return;
        }
        if self.check(&inner, slot).is_ok() {
            inner.nodes[slot.index() as usize].value = value.take();
        }
    }

    /// The write-side refusal shared by every mutating entry point, checked
    /// before anything else (so an equal `set_if_changed` inside `build` is
    /// still refused).
    fn refuse_if_building(&self, slot: SignalSlot) -> Result<(), SignalError> {
        let inner = self.inner.borrow();
        self.check(&inner, slot)?;
        if let Some(element) = Self::building_element(&inner, self.id) {
            tracing::warn!(
                target: "flui.signals",
                slot = ?slot,
                ?element,
                "refused: a signal was written during build (write from a callback, init_state or a ui_runtime command)"
            );
            return Err(SignalError::WrittenDuringBuild { element });
        }
        Ok(())
    }

    fn read<T: 'static, R>(
        &self,
        slot: SignalSlot,
        mut f: impl FnMut(&T) -> R,
    ) -> Result<R, SignalError> {
        let loan = self.loan(slot)?;
        let typed = loan
            .value
            .as_deref()
            .and_then(<dyn Any>::downcast_ref::<T>)
            .ok_or(SignalError::TypeMismatch {
                index: slot.index(),
                expected: type_name::<T>(),
            })?;
        // The reader's panic is the first failure; the loan is restored
        // whatever it did, so the slot is never stranded.
        let mut first = FirstPanic::new();
        let outcome = first.contain(|| f(typed));
        let failed = outcome.is_none();
        first.contain(|| loan.finish(failed));
        Ok(settle_opaque(first, outcome, f))
    }

    /// The type is checked before anything is marked, so a write through a
    /// handle of the wrong `T` changes nothing and schedules nobody.
    fn write<T: 'static, R>(
        &self,
        slot: SignalSlot,
        site: CreationSite,
        mut f: impl FnMut(&mut T) -> R,
    ) -> Result<R, SignalError> {
        // Preparation can execute tracing subscribers while refusing a build
        // write. Keep the opaque updater outside that unwind too: destroying
        // its captures during a telemetry panic could otherwise abort before
        // the caller regains control.
        let mut first = FirstPanic::new();
        let Some(prepared) = first.contain(|| {
            self.refuse_if_building(slot)?;
            self.loan(slot)
        }) else {
            crate::drop_contained(f);
            raise(first);
        };
        let mut loan = prepared?;
        let typed = loan
            .value
            .as_deref_mut()
            .and_then(<dyn Any>::downcast_mut::<T>)
            .ok_or(SignalError::TypeMismatch {
                index: slot.index(),
                expected: type_name::<T>(),
            })?;
        // `f` must remain outside the caught invocation: consuming a `FnOnce`
        // there would destroy its captures while the updater panic is still
        // unwinding, and a panicking capture destructor would abort the
        // process before the catch can return. Loan restoration and reader
        // invalidation run whatever the updater did, in that order, and the
        // first of the three failures is the one raised.
        let outcome = first.contain(|| f(typed));
        let failed = outcome.is_none();
        first.contain(|| loan.finish(failed));
        first.contain(|| self.mark(slot, site));
        Ok(settle_opaque(first, outcome, f))
    }
}

/// Pure reads: enough for [`Signal::peek`] against a `&Reactive`. The graph is
/// deliberately not a [`ReaderSink`], so holding it (through
/// `BuildContext::reactive()`) is not a way to subscribe an element.
impl ReadGraph for Reactive {
    fn graph_id(&self) -> u32 {
        self.id
    }

    fn read_erased(
        &self,
        slot: SignalSlot,
        read: &mut dyn FnMut(&dyn Any),
    ) -> Result<(), SignalError> {
        let loan = self.loan(slot)?;
        // The reader's panic is the first failure; the loan is restored
        // whatever it did.
        let mut first = FirstPanic::new();
        first.contain(|| {
            if let Some(value) = loan.value.as_deref() {
                read(value);
            }
        });
        let failed = first.is_held();
        first.contain(|| loan.finish(failed));
        raise_held(first);
        Ok(())
    }
}

impl Reactive {
    /// `slot` changed: schedule its element readers through the owner's inbox
    /// (one frame request for the burst; the inbox dedups by element).
    fn mark(&self, slot: SignalSlot, site: CreationSite) {
        let (readers, scheduler) = {
            let inner = self.inner.borrow();
            let Ok(()) = self.check(&inner, slot) else {
                return;
            };
            (
                inner.nodes[slot.index() as usize]
                    .element_readers
                    .snapshot(),
                inner.scheduler.clone(),
            )
        };
        if let Some(scheduler) = &scheduler {
            scheduler.schedule_many(readers.iter().copied(), RebuildReason::SignalChange);
        }
        let read_by = readers.len();
        self.ran(site, Ran::Write { readers: read_by });
        tracing::debug!(
            target: "flui.signals",
            slot = ?slot,
            readers = read_by,
            scheduled = scheduler.is_some(),
            "signal written"
        );
    }
}

mod sealed {
    /// Only the signal handles of this graph take the write extension.
    pub trait Sealed {}
}

impl<T: 'static> sealed::Sealed for Signal<T> {}

/// The write side of a [`Signal`]: `set`, `update` and `set_if_changed`
/// against the graph that minted it (ADR-0085 §2), through a [`WriteTarget`]
/// (ADR-0086).
///
/// In an event callback the target is the `&mut EventContext<'_>` the callback
/// receives: `move |ctx| count.update(ctx, |n| *n += 1)`. Passing `ctx` reborrows
/// it, so the same `ctx` serves several writes. `build` has no write target;
/// [`Reactive`] still is one until ADR-0086 §8 step 3 removes it.
///
/// An extension trait because [`Signal`] lives in `flui-foundation`, which
/// cannot name [`Reactive`]. It is sealed: the handles of this graph are the
/// only implementors. It is in [`crate::prelude`]; without the prelude, import
/// `flui_view::SignalWriteExt`.
pub trait SignalWriteExt<T: 'static>: Copy + sealed::Sealed {
    /// Replace the value and mark every reader — equal or not.
    ///
    /// The replacement is committed before the retired value is destroyed.
    /// Reader invalidation still runs after a contained destructor failure,
    /// so a panicking `T::drop` cannot hide the committed value from existing
    /// readers. A retired value gets its own panic boundary; values that
    /// remain after an earlier panic are destroyed under containment
    /// (ADR-0281). The chronologically first panic keeps priority.
    ///
    /// # Errors
    ///
    /// [`SignalError::WrittenDuringBuild`] from inside a `build`, plus the
    /// handle errors of [`Signal::try_with`].
    #[track_caller]
    fn set<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<(), SignalError>;

    /// Mutate in place and mark every reader.
    ///
    /// If `f` panics after changing the value, the partial change remains,
    /// every reader is invalidated, and the original panic resumes, unless
    /// `f` explicitly releases this same slot. Release is authoritative: it
    /// destroys the loaned value and reader set, so there is no surviving
    /// commit to invalidate. This method does not provide transactional
    /// rollback. The updater is accepted as [`FnMut`] even though it is
    /// invoked exactly once: keeping it across the protected invocation lets
    /// its captures be destroyed only after the loan is restored and readers
    /// are invalidated; after a panic they are destroyed under containment
    /// and the updater's panic is the one resumed (ADR-0281).
    ///
    /// # Errors
    ///
    /// As [`SignalWriteExt::set`].
    #[track_caller]
    fn update<W: WriteTarget + ?Sized, R>(
        self,
        w: &W,
        f: impl FnMut(&mut T) -> R,
    ) -> Result<R, SignalError>;

    /// Replace the value only if it differs; an equal write marks nobody.
    /// Returns whether a write happened. A comparison panic commits nothing;
    /// the proposed value is then destroyed under containment, so its
    /// destructor cannot replace the comparison failure (ADR-0281).
    ///
    /// # Errors
    ///
    /// As [`SignalWriteExt::set`].
    #[track_caller]
    fn set_if_changed<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<bool, SignalError>
    where
        T: PartialEq;
}

impl<T: 'static> SignalWriteExt<T> for Signal<T> {
    fn set<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<(), SignalError> {
        let site = CreationSite::here();
        let graph = w.graph(writer::sealed::Token::new());
        let slot = self.slot();
        let mut pending = Some(value);

        // Keep the proposed value outside every fallible preparation step.
        // If tracing or graph access panics, its destructor is a later,
        // separately-contained phase rather than a second panic during the
        // preparation unwind.
        let mut first = FirstPanic::new();
        let Some(prepared) = first.contain(|| {
            graph.refuse_if_building(slot)?;
            graph.loan(slot)
        }) else {
            crate::drop_contained(pending.take());
            raise(first);
        };
        let mut loan = prepared?;
        let typed = loan
            .value
            .as_deref_mut()
            .and_then(<dyn Any>::downcast_mut::<T>)
            .ok_or(SignalError::TypeMismatch {
                index: slot.index(),
                expected: type_name::<T>(),
            })?;

        // `replace` commits without running either destructor. Returning the
        // loan, invalidating readers, and retiring the old value are distinct
        // phases. Protocol state is complete before opaque aggregate drop
        // glue runs: Rust cannot generically contain two field destructors
        // that panic while their aggregate is being destroyed.
        let retired = std::mem::replace(
            typed,
            pending
                .take()
                .expect("BUG: a signal replacement is consumed only once"),
        );
        first.contain(|| loan.finish(false));
        first.contain(|| graph.mark(slot, site));
        if first.is_held() {
            crate::drop_contained(retired);
            raise(first);
        }
        first.contain(|| drop(retired));
        raise_held(first);
        Ok(())
    }

    fn update<W: WriteTarget + ?Sized, R>(
        self,
        w: &W,
        f: impl FnMut(&mut T) -> R,
    ) -> Result<R, SignalError> {
        let graph = w.graph(writer::sealed::Token::new());
        graph.write(self.slot(), CreationSite::here(), f)
    }

    fn set_if_changed<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<bool, SignalError>
    where
        T: PartialEq,
    {
        let r = w.graph(writer::sealed::Token::new());
        let mut pending = Some(value);
        // A user comparison's panic must not strand the signal loan, and the
        // proposed value is destroyed only after it has unwound.
        let mut first = FirstPanic::new();
        let Some(compared) = first.contain(|| {
            r.refuse_if_building(self.slot())?;
            r.read(self.slot(), |current: &T| {
                current
                    == pending
                        .as_ref()
                        .expect("BUG: comparison does not consume the proposed value")
            })
        }) else {
            crate::drop_contained(pending.take());
            raise(first);
        };
        let equal = compared?;
        if equal {
            return Ok(false);
        }
        self.set(
            w,
            pending
                .take()
                .expect("BUG: a signal replacement is consumed only once"),
        )
        .map(|()| true)
    }
}

/// The sink that subscribes one element: minted by `make_build_ctx` for the
/// element about to build.
/// Private to this crate, so no scope built elsewhere can subscribe an
/// element.
#[derive(Clone)]
pub(crate) struct ElementReads {
    graph: Reactive,
    element: ElementId,
}

impl ElementReads {
    pub(crate) fn new(graph: Reactive, element: ElementId) -> Self {
        Self { graph, element }
    }

    /// The graph the element's reads resolve against.
    pub(crate) fn graph(&self) -> &Reactive {
        &self.graph
    }
}

impl ReaderSink for ElementReads {
    fn subscribe(&self, slot: SignalSlot) {
        self.graph.register_element_reader(slot, self.element);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    // The graph itself cannot subscribe
    // anyone; the element sink this crate mints can.
    static_assertions::assert_not_impl_any!(Reactive: ReaderSink);
    static_assertions::assert_impl_all!(ElementReads: ReaderSink);

    /// A writer on `r`, as a `WriterSource` lends one: the graph itself is
    /// not a write target.
    fn w(r: &Reactive) -> Writer {
        Writer::new(r.clone(), writer::Opening::of(&((|| ()) as fn())))
    }

    struct DropBomb(&'static str);

    impl Drop for DropBomb {
        fn drop(&mut self) {
            std::panic::panic_any(self.0);
        }
    }

    fn graph_with_inbox() -> (Reactive, Arc<ExternalBuildInbox>) {
        let inbox = Arc::new(ExternalBuildInbox::default());
        let reactive = Reactive::new();
        reactive.set_scheduler(ExternalBuildScheduler::from_parts(Arc::clone(&inbox), None));
        (reactive, inbox)
    }

    fn scheduled(inbox: &ExternalBuildInbox) -> Vec<ElementId> {
        let mut ids: Vec<_> = inbox.ids_for_test();
        ids.sort();
        ids
    }

    fn write_schedules_exactly_the_registered_readers() {
        let (r, inbox) = graph_with_inbox();
        let a = r.signal(1u32);
        let b = r.signal(2u32);
        let e1 = ElementId::new(1);
        let e2 = ElementId::new(2);
        r.register_element_reader(a.slot(), e1);
        r.register_element_reader(b.slot(), e2);

        a.set(&w(&r), 10).unwrap();

        assert_eq!(scheduled(&inbox), vec![e1]);
        assert!(
            inbox
                .get(e1)
                .expect("e1 is queued")
                .contains(RebuildReason::SignalChange)
        );
        assert_eq!(a.peek(&r, |v| *v).unwrap(), 10);
    }

    fn a_build_that_unwinds_keeps_its_previous_read_set() {
        for count in [1, 9] {
            for partial_read in [false, true] {
                let (r, inbox) = graph_with_inbox();
                let signals = (0..count).map(|_| r.signal(0u8)).collect::<Vec<_>>();
                let elements = (1..=count).map(ElementId::new).collect::<Vec<_>>();
                for element in &elements {
                    r.begin_element_build(*element);
                    for signal in &signals {
                        r.register_element_reader(signal.slot(), *element);
                    }
                    r.end_element_build(*element, true);
                }

                // A failure before or after a partial read restores every old
                // dependency, including large forward and reverse read sets.
                let element = elements[0];
                r.begin_element_build(element);
                if partial_read {
                    r.register_element_reader(signals[0].slot(), element);
                }
                r.end_element_build(element, false);
                let expected = elements[1..]
                    .iter()
                    .copied()
                    .chain(std::iter::once(element))
                    .collect::<Vec<_>>();
                for signal in &signals {
                    assert_eq!(r.readers_of(signal.slot()), expected, "still subscribed");
                    signal.set(&w(&r), 1).unwrap();
                }
                assert_eq!(
                    scheduled(&inbox),
                    elements,
                    "all readers remain deliverable"
                );
            }
        }
    }

    fn writes_and_creations_during_build_are_refused() {
        let (r, _) = graph_with_inbox();
        let a = r.signal(0u8);
        let e1 = ElementId::new(1);
        r.begin_element_build(e1);
        assert_eq!(
            a.set(&w(&r), 1),
            Err(SignalError::WrittenDuringBuild { element: e1 })
        );
        assert_eq!(
            r.try_signal(7u8).map(|s| s.slot().index()),
            Err(SignalError::CreatedDuringBuild { element: e1 })
        );
        assert_eq!(a.peek(&r, |v| *v), Ok(0), "reads stay legal during build");
        r.end_element_build(e1, true);
        assert_eq!(a.set(&w(&r), 1), Ok(()));
        assert!(r.try_signal(7u8).is_ok());
    }

    fn unmounting_an_element_releases_what_it_owned_and_its_reads() {
        let (r, inbox) = graph_with_inbox();
        let e1 = ElementId::new(1);
        let shared = r.signal(0u8);
        let owned = r.signal_owned_by(e1, 0u8);
        r.register_element_reader(shared.slot(), e1);

        r.release_element(e1);

        assert!(matches!(
            owned.peek(&r, |v| *v),
            Err(SignalError::Released { .. })
        ));
        shared.set(&w(&r), 1).unwrap();
        assert_eq!(scheduled(&inbox), [] as [ElementId; 0]);

        let fresh = r.signal(9u8);
        assert_eq!(
            fresh.slot().index(),
            owned.slot().index(),
            "the freed slot is reused"
        );
        assert_ne!(fresh.slot().generation(), owned.slot().generation());
        assert!(owned.peek(&r, |v| *v).is_err(), "the old handle stays dead");
    }

    #[test]
    fn reactive_graph_contract_matrix() {
        crate::table_test::run_table(
            "reactive_graph_contract_matrix",
            &[
                (
                    "write_schedules_exactly_the_registered_readers",
                    write_schedules_exactly_the_registered_readers as fn(),
                ),
                (
                    "writes_and_creations_during_build_are_refused",
                    writes_and_creations_during_build_are_refused as fn(),
                ),
                (
                    "unmounting_an_element_releases_what_it_owned_and_its_reads",
                    unmounting_an_element_releases_what_it_owned_and_its_reads as fn(),
                ),
                (
                    "a_signal_slot_at_its_last_generation_is_retired_not_reused",
                    a_signal_slot_at_its_last_generation_is_retired_not_reused as fn(),
                ),
            ],
        );
    }

    fn a_signal_slot_at_its_last_generation_is_retired_not_reused() {
        let (r, _) = graph_with_inbox();
        let first = r.signal(1u8);
        let index = first.slot().index();
        r.release(first.slot());
        r.inner.borrow_mut().generations.seed_generation(
            index,
            flui_foundation::generation::Generation::LAST.as_u32() - 1,
        );
        let last = r.signal(2u8);
        assert_eq!(last.slot().index(), index, "the freed slot is taken again");
        r.release(last.slot());

        let next = r.signal(3u8);
        assert_ne!(
            next.slot().index(),
            index,
            "a slot at its last generation is never handed out again"
        );
        assert!(matches!(
            first.peek(&r, |v| *v),
            Err(SignalError::Released { .. })
        ));
        assert!(matches!(
            last.peek(&r, |v| *v),
            Err(SignalError::Released { .. })
        ));
    }

    fn releasing_a_slot_from_its_panicking_update_remains_authoritative() {
        let (r, inbox) = graph_with_inbox();
        let a = r.signal(String::from("alive"));
        r.register_element_reader(a.slot(), ElementId::new(1));

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = a.update(&w(&r), |value| {
                value.push_str(" but loaned");
                r.release(a.slot());
                panic!("release wins");
            });
        }));

        let payload = outcome.expect_err("the updater panic must resume");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"release wins"));
        assert!(matches!(
            a.peek(&r, String::len),
            Err(SignalError::Released { .. })
        ));
        assert!(
            scheduled(&inbox).is_empty(),
            "a released slot has no surviving value or readers to invalidate"
        );
    }

    fn reader_panic_keeps_priority_over_a_released_values_destructor_panic() {
        let (r, _) = graph_with_inbox();
        let signal = r.signal(DropBomb("value destructor probe"));

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = signal.peek(&r, |_| {
                r.release(signal.slot());
                panic!("reader probe");
            });
        }));

        let payload = outcome.expect_err("the reader panic must resume");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"reader probe"),
            "the released value's destructor panic must remain secondary"
        );
    }

    fn a_panicking_update_returns_the_loaned_value_and_marks_its_readers() {
        let (r, inbox) = graph_with_inbox();
        let a = r.signal(3u32);
        let e1 = ElementId::new(1);
        let e2 = ElementId::new(2);
        r.register_element_reader(a.slot(), e1);
        r.register_element_reader(a.slot(), e2);

        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            a.peek(&r, |_| panic!("reader panics"))
        }));
        assert!(read.is_err());
        assert_eq!(
            a.peek(&r, |v| *v),
            Ok(3),
            "the value came back after the read panic"
        );

        let write = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            a.update(&w(&r), |v| {
                *v = 99;
                panic!("writer panics");
            })
        }));
        let payload = write.expect_err("writer panic must resume after invalidation");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"writer panics"));
        assert_eq!(
            a.peek(&r, |v| *v),
            Ok(99),
            "the (partially) written value came back; the slot is usable"
        );
        assert_eq!(
            scheduled(&inbox),
            vec![e1, e2],
            "a partially committed value must not stay invisible to its readers"
        );
        a.set(&w(&r), 5).unwrap();
        assert_eq!(
            scheduled(&inbox),
            vec![e1, e2],
            "and the slot still schedules afterwards"
        );
    }

    fn updater_panic_keeps_priority_over_a_secondary_wake_panic() {
        let inbox = Arc::new(ExternalBuildInbox::default());
        let r = Reactive::new();
        r.set_scheduler(ExternalBuildScheduler::from_parts(
            Arc::clone(&inbox),
            Some(Arc::new(|| panic!("wake probe"))),
        ));
        let signal = r.signal(0u8);
        let readers = [ElementId::new(1), ElementId::new(2)];
        for reader in readers {
            r.register_element_reader(signal.slot(), reader);
        }

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            signal.update(&w(&r), |value| {
                *value = 1;
                panic!("updater probe");
            })
        }));

        let payload = outcome.expect_err("the updater panic must resume");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"updater probe"));
        assert_eq!(scheduled(&inbox), readers);
        assert_eq!(signal.peek(&r, |value| *value), Ok(1));
    }

    fn updater_panic_keeps_priority_over_its_captures_destructor_panic() {
        let (r, inbox) = graph_with_inbox();
        let signal = r.signal(0u8);
        let reader = ElementId::new(1);
        r.register_element_reader(signal.slot(), reader);
        let capture = DropBomb("updater capture destructor probe");

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            signal.update(&w(&r), move |value| {
                let _capture_stays_owned_by_the_updater = &capture;
                *value = 1;
                panic!("updater probe");
            })
        }));

        let payload = outcome.expect_err("the updater panic must resume");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"updater probe"),
            "the capture destructor panic must remain secondary"
        );
        assert_eq!(signal.peek(&r, |value| *value), Ok(1));
        assert_eq!(
            scheduled(&inbox),
            vec![reader],
            "the partially committed update must still invalidate its reader"
        );
        signal
            .set(&w(&r), 2)
            .expect("the signal remains usable after both contained panics");
        assert_eq!(signal.peek(&r, |value| *value), Ok(2));
    }

    /// A wake that fails while an update invalidates its readers is reported,
    /// not unwound into the writer: the value is committed, the reader is
    /// scheduled, and the updater and its captures end normally.
    fn a_failing_wake_during_an_update_is_reported_not_unwound() {
        let inbox = Arc::new(ExternalBuildInbox::default());
        let r = Reactive::new();
        r.set_scheduler(ExternalBuildScheduler::from_parts(
            Arc::clone(&inbox),
            Some(Arc::new(|| panic!("wake probe"))),
        ));
        let signal = r.signal(0u8);
        let reader = ElementId::new(1);
        r.register_element_reader(signal.slot(), reader);
        let capture_dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let capture = DropFlagged(Arc::clone(&capture_dropped));

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            signal.update(&w(&r), move |value| {
                let _capture_stays_owned_by_the_updater = &capture;
                *value = 1;
            })
        }));

        assert!(
            matches!(outcome, Ok(Ok(()))),
            "the failing wake is reported, not unwound into the writer"
        );
        assert!(
            capture_dropped.load(std::sync::atomic::Ordering::Relaxed),
            "the updater ended normally"
        );
        assert_eq!(signal.peek(&r, |value| *value), Ok(1));
        assert_eq!(scheduled(&inbox), vec![reader]);
    }

    /// Records that it was dropped.
    struct DropFlagged(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for DropFlagged {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    #[test]
    fn reactive_unwind_matrix() {
        crate::table_test::run_table(
            "reactive_unwind_matrix",
            &[
                (
                    "a_build_that_unwinds_keeps_its_previous_read_set",
                    a_build_that_unwinds_keeps_its_previous_read_set as fn(),
                ),
                (
                    "releasing_a_slot_from_its_panicking_update_remains_authoritative",
                    releasing_a_slot_from_its_panicking_update_remains_authoritative as fn(),
                ),
                (
                    "reader_panic_keeps_priority_over_a_released_values_destructor_panic",
                    reader_panic_keeps_priority_over_a_released_values_destructor_panic as fn(),
                ),
                (
                    "a_panicking_update_returns_the_loaned_value_and_marks_its_readers",
                    a_panicking_update_returns_the_loaned_value_and_marks_its_readers as fn(),
                ),
                (
                    "updater_panic_keeps_priority_over_a_secondary_wake_panic",
                    updater_panic_keeps_priority_over_a_secondary_wake_panic as fn(),
                ),
                (
                    "updater_panic_keeps_priority_over_its_captures_destructor_panic",
                    updater_panic_keeps_priority_over_its_captures_destructor_panic as fn(),
                ),
                (
                    "a_failing_wake_during_an_update_is_reported_not_unwound",
                    a_failing_wake_during_an_update_is_reported_not_unwound as fn(),
                ),
            ],
        );
    }

    #[test]
    fn graph_ids_are_refused_after_the_last_instead_of_wrapping() {
        let mint = AtomicIdMint::<NonZeroU32>::starting_after(u64::from(u32::MAX) - 1);
        assert_eq!(super::next_graph_id(&mint), Ok(u32::MAX));
        for _ in 0..2 {
            assert_eq!(
                super::next_graph_id(&mint),
                Err(IdExhausted),
                "an exhausted id space stays exhausted"
            );
        }
        let fresh = AtomicIdMint::<NonZeroU32>::new();
        assert_eq!(
            super::next_graph_id(&fresh),
            Ok(1),
            "no graph is given NO_GRAPH"
        );
    }

    #[test]
    fn release_prunes_owned_by_element_without_waiting_for_unmount() {
        let (r, _inbox) = graph_with_inbox();
        let e1 = ElementId::new(1);
        let slots: Vec<SignalSlot> = (0..16_u32)
            .map(|idx| r.signal_owned_by(e1, idx).slot())
            .collect();
        assert_eq!(
            r.inner
                .borrow()
                .owned_by_element
                .get(&e1)
                .map_or(0, SmallVec::len),
            16
        );
        for &slot in &slots[..8] {
            r.release(slot);
        }
        assert_eq!(r.snapshot().len(), 8);
        assert!(r.snapshot().iter().all(|info| info.owner == Some(e1)));
        for &slot in &slots[8..] {
            r.release(slot);
        }
        assert!(
            !r.inner.borrow().owned_by_element.contains_key(&e1),
            "explicitly releasing every slot owned by an element must prune owned_by_element"
        );
    }
}
