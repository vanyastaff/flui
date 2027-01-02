//! Runtime-scoped signals (ADR-0074, placed by ADR-0085) and who reads them (ADR-0549).
//!
//! One [`Reactive`] graph per `BuildOwner` (so per presentation, and every
//! presentation belongs to a UI runtime): an arena of generational slots holding
//! [`Signal`] values, and the **ledger** of who reads what (`ledger.rs`):
//!
//! - reading a signal inside `build` (through [`Signal::get`] / [`Signal::with`]
//!   / their `try_` forms, which take any `&S` where `S: ReadScope + ?Sized`,
//!   `BuildContext` included) finds or adds the edge of the building element and
//!   that slot, under the build half `BuildOwner::run_build_half` opened; the
//!   end of a completed half drops the edges its build no longer read;
//! - writing a signal ([`SignalWriteExt::set`] / [`SignalWriteExt::update`])
//!   marks its source and schedules nobody: the drain's fan-out, before its next
//!   pop, wakes each reader that read before the mark
//!   ([`RebuildReason::SignalChange`](crate::RebuildReason::SignalChange)).
//!   A write nobody reads asks for no frame.
//!
//! # The read contract
//!
//! The handles, the error type and the read contract live in
//! [`flui_foundation::read_scope`] and are re-exported here, so render and
//! animation code can name a `Signal<T>` without depending on this crate. The
//! graph implements [`ReadGraph`] (pure reads, enough for [`Signal::peek`]) and
//! never [`ReaderSink`]: the only sink that subscribes an element is the
//! private `ElementReads`, which `make_build_ctx` mints for the element about
//! to build. A scope built anywhere else reads but subscribes nobody, and so
//! does a read inside a lifecycle hook's window.
//!
//! Nothing here touches the element tree: a mark that left work pending moves
//! the build premise and asks for a frame through the owner's inbox
//! (`BuildAdmission`), and the woken readers pass through the routine an inbox
//! id passes through, so the depth-ordered drain, the mid-drain absorb budget
//! and the `catch_unwind` around `build` all apply unchanged.
//!
//! A value worked out from others is a source like a signal (`computed.rs`, ADR-0640), and so is
//! the selection of one key among many (`selected_key.rs`). Effects are not part of this module:
//! ADR-0075 (Proposed) designs them.
//!
//! Equality is opt-in, never implied: a plain `set` marks its source even when
//! the value is equal (there is no `PartialEq` bound on `T`); only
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
//! slot's value is lent shared to a read and alone to a write. Nested access to
//! a *different* slot is therefore fine (`a.with(ctx, |_| b.get(ctx))`), and so
//! is a read inside a read of the same slot; a write inside a read, or anything
//! inside a write, of the same slot gets [`SignalError::Reentrant`], never a
//! `RefCell` panic.
//!
//! # Unwind consistency
//!
//! An `update` closure is not a transaction. If it mutates the value and then
//! panics, the partial value stays, the source is marked, and the original
//! panic resumes, provided the closure did not explicitly release that same
//! slot. Rolling arbitrary `T` back would require a separate
//! snapshot/transaction contract; leaving a committed value invisible to the UI
//! is not an acceptable substitute. A mark is three stores and a push, so no
//! panic leaves a part of the readers woken. Explicit release still wins by
//! destroying the slot and its edges.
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

use std::any::{Any, type_name};
use std::cell::{Cell, RefCell};
use std::fmt;
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::generation::GenSlots;
use flui_foundation::panic::{FirstPanic, catch};
pub use flui_foundation::read_scope::{
    Field, FieldSet, Model, ModelSender, ReadGraph, ReadScope, ReadSignal, ReaderSink, ScopeRef,
    SelectedKey, Signal, SignalError, SignalSender, SignalSlot,
};
use flui_foundation::trail::{Place, TRAIL_TARGET, TrailStep, WindowTrail};
use flui_foundation::{
    AtomicIdMint, BuildPhase, BuildPhaseGuard, CreationSite, ElementId, IdExhausted, PressId,
    RebuildReasons,
};
use smallvec::SmallVec;

use crate::owner::BuildAdmission;

mod computed;
pub use computed::ComputeScope;
use computed::{Compute, ComputedValues, PendingCompute};

mod ledger;
use ledger::{Ledger, MarkOutcome, SourceValue};

mod model;
pub use model::{FieldWriteExt, ModelWrite, ModelWriteExt};

mod selected_key;
pub use selected_key::SelectedKeyWriteExt;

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
    /// The computed value whose closure runs now in any of the graphs.
    computing: Rc<Cell<Option<SignalSlot>>>,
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
    /// Who reads what: the sources at their slots, their edges, and the build half in progress
    /// (ADR-0549 §1).
    ledger: Ledger,
    /// The values worked out from other sources, and what each reads (ADR-0640).
    computed: ComputedValues,
    /// The computed value whose closure runs now, while the graph is in no runtime.
    computing: Rc<Cell<Option<SignalSlot>>>,
    /// The slots' generations in circulation: minted and stepped through
    /// `GenSlots`, so a slot's ids are never carried twice, and a slot
    /// whose generation space is exhausted closes at its release.
    generations: GenSlots,
    /// The number of slots ever minted: the next fresh slot.
    slots: u32,
    free: Vec<u32>,
    /// The element whose `build` is running, if any.
    building: Option<ElementId>,
    /// Where a mark that left work pending is admitted: the owner's inbox and frame hook.
    admission: Option<Rc<BuildAdmission>>,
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
    flags: Rc<Flags>,
}

/// What a graph answers without a borrow of its `RefCell`: asked on every read and before every
/// pop of a drain.
#[derive(Default)]
struct Flags {
    /// Whether a lifecycle hook runs: a signal or model read then records nothing, and opening
    /// and closing a hook window never borrow the graph.
    in_hook: Cell<bool>,
    /// Whether the ledger's dirty list holds a source: set by a mark that left work pending,
    /// cleared by the fan-out that empties the list.
    marked: Cell<bool>,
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
            .field("slots", &inner.slots)
            .field("free", &inner.free.len())
            .field("building", &inner.building)
            .field("marked", &self.flags.marked.get())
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

    /// The computed value whose closure runs now in this graph, or in another of its runtime.
    fn running_compute(&self) -> Option<SignalSlot> {
        self.build_in_progress
            .as_ref()
            .map_or(&self.computing, |shared| &shared.computing)
            .get()
    }

    /// Whether `slot` names a live node carrying the generation the handle
    /// names: the one staleness compare every read, write and put-back runs.
    fn generation_matches(&self, slot: &SignalSlot) -> bool {
        self.ledger.is_live(slot.index())
            && self
                .generations
                .generation(slot.index())
                .is_some_and(|live| live.as_u32() == slot.generation())
    }
}

/// What a released slot held: user code runs when either part is dropped.
struct ReleasedSlot {
    value: Option<SourceValue>,
    compute: Option<Compute>,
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
    /// A graph with no admission: writes still update values and mark their
    /// sources, but no frame is asked for until the crate-private
    /// `set_admission` is called (the `BuildOwner` does that at construction
    /// and again when its frame-request callback changes).
    #[must_use]
    pub fn new() -> Self {
        let id = next_graph_id(&GRAPH_IDS).expect("BUG: reactive graph id space exhausted");
        Self {
            id,
            inner: Rc::new(RefCell::new(Inner::default())),
            flags: Rc::new(Flags::default()),
        }
    }

    /// This graph's id, as carried by every slot it mints.
    #[must_use]
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Admit what a mark leaves pending through `admission` (the owner's inbox and frame
    /// hook).
    pub(crate) fn set_admission(&self, admission: BuildAdmission) {
        self.inner.borrow_mut().admission = Some(Rc::new(admission));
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

    /// Say in the window's trail what `trail_step` at `site`, and in the log on the trail's target:
    /// the framework's own code at TRACE, since a person follows the application's. Called
    /// with nothing of the graph borrowed: a subscriber is user code, and one that panics keeps
    /// neither the handler from running nor the write from being told.
    pub(crate) fn ran(&self, site: CreationSite, trail_step: TrailStep) {
        if !CreationSite::KEPT {
            return;
        }
        let trail = self.inner.borrow().trail.clone();
        if let Some(trail) = trail {
            trail.add(site, trail_step.clone());
        }
        if is_trail_logged() {
            let place = Place::of(site);
            let framework = trail_step.is_framework(place.as_ref());
            let place = place.map(|place| place.to_string());
            drop(catch(|| {
                if framework {
                    tracing::trace!(target: TRAIL_TARGET, at = place, "{trail_step}");
                } else {
                    tracing::debug!(target: TRAIL_TARGET, at = place, "{trail_step}");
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
        if let Some(computed) = inner.running_compute() {
            drop(inner);
            tracing::warn!(
                target: "flui.signals",
                ?computed,
                ?owner,
                "refused: a signal was created while a computed value was worked out (create it in create_state)"
            );
            return Err((
                SignalError::CreatedDuringCompute {
                    index: computed.index(),
                },
                value,
            ));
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
            drop(Self::release_index(&mut inner, index));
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
        let value: SourceValue = Rc::new(RefCell::new(value));
        let index = Self::claim_index(&mut inner, Some(value), owner);
        let generation = inner
            .generations
            .generation(index)
            .expect("BUG: a claimed slot carries the generation the claim stepped it to");
        let slot = SignalSlot::new(self.id, index, generation.as_u32());
        tracing::trace!(target: "flui.signals", slot = ?slot, owner = ?owner, "signal created");
        Ok(slot)
    }

    /// Takes a free slot under its next generation, or a new slot, and puts
    /// a source in it. A slot whose generation is exhausted is closed at its
    /// release and never returns to the free list (see
    /// [`Self::release_index`]), so no handle of an earlier occupant can
    /// match the new one.
    fn claim_index(inner: &mut Inner, value: Option<SourceValue>, owner: Option<ElementId>) -> u32 {
        let index = if let Some(index) = inner.free.pop() {
            inner.generations.mint_recycled(index);
            index
        } else {
            let index = inner.slots;
            assert!(
                index < u32::MAX - 2,
                "BUG: a reactive graph holds fewer slots than the ledger's marks"
            );
            inner.slots += 1;
            inner.generations.mint_fresh();
            index
        };
        inner.ledger.mint(index, value, owner);
        index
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
    /// is lent to a read or a write closure: the slot leaves the arena at once,
    /// and the value drops when the loan ends, under the containment a
    /// replaced value has (ADR-0281). Destruction runs after the graph borrow
    /// ends. No readers are invalidated.
    pub fn release(&self, slot: SignalSlot) {
        let retired = {
            let mut inner = self.inner.borrow_mut();
            if self.check(&inner, slot).is_err() {
                return;
            }
            Self::release_index(&mut inner, slot.index())
        };
        Self::retire_released(std::iter::once(retired));
        // After retirement: a subscriber failure here owns no released value.
        tracing::trace!(target: "flui.signals", slot = ?slot, "signal released");
    }

    /// Takes the source at `index` out of the ledger, its edges left as tombstones, and gives
    /// the slot back. Returns what it held, which the caller drops outside the graph borrow.
    fn release_index(inner: &mut Inner, index: u32) -> ReleasedSlot {
        let retired = ReleasedSlot {
            value: inner.ledger.release(index),
            compute: inner.computed.release(index, &mut inner.ledger),
        };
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
    fn retire_released(values: impl IntoIterator<Item = ReleasedSlot>) {
        let mut first = FirstPanic::new();
        Self::retire_released_into(values, &mut first);
        raise_held(first);
    }

    /// [`Self::retire_released`] for one batch of a larger release: `first`
    /// is the failure an earlier batch already caught, if any.
    fn retire_released_into(
        values: impl IntoIterator<Item = ReleasedSlot>,
        first: &mut FirstPanic,
    ) {
        for value in values {
            first.contain(|| drop(value.value));
            first.contain(|| drop(value.compute));
        }
    }

    // ------------------------------------------------------------ elements

    /// Called by `build_or_recover` right before `element`'s `build`: arm the
    /// build-time refusals. What the build reads is recorded by the build half
    /// [`Reactive::build_half`] opened around it.
    pub(crate) fn begin_element_build(&self, element: ElementId) {
        let mut inner = self.inner.borrow_mut();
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
    /// (or unwound): disarm the build-time refusals. Whether the build
    /// completed is the build half's to say ([`BuildHalf::end`]).
    pub(crate) fn end_element_build(&self, element: ElementId) {
        let mut inner = self.inner.borrow_mut();
        if inner.building == Some(element) {
            inner.building = None;
            inner.restore_outer_build();
            inner.phase_guard = None;
        }
    }

    /// Opens the build half of `reader` ([`Ledger::begin`]): from here its build's reads are
    /// edges, until [`BuildHalf::end`] or the half's drop.
    #[inline]
    pub(crate) fn build_half(&self, reader: ElementId) -> BuildHalf {
        let found_open = self.inner.borrow_mut().ledger.begin(reader);
        if found_open {
            report_half_left_open("the next build half began");
        }
        BuildHalf {
            inner: Some(Rc::clone(&self.inner)),
        }
    }

    /// Opens a hook window: a signal or model read inside it records nothing, and a lookup is a
    /// hook's. Opening and closing it never borrow the graph.
    pub(crate) fn hook_window(&self) -> HookWindow {
        let previous = self.flags.in_hook.replace(true);
        HookWindow {
            flags: Rc::clone(&self.flags),
            previous,
        }
    }

    /// The source of `element`, which publishes to its subtree: a slot with no value, owned by
    /// the element and released with it (ADR-0549 §3). Minted inside the build that first
    /// publishes, which the refusals of a build leave alone: they refuse the slots user code asks
    /// for. `None` once the graph has closed, or while the element releases what it owns.
    pub(crate) fn publishing_source(&self, element: ElementId) -> Option<SignalSlot> {
        let mut inner = self.inner.borrow_mut();
        if inner.closed || inner.retiring.contains(&element) {
            return None;
        }
        let index = Self::claim_index(&mut inner, None, Some(element));
        let generation = inner
            .generations
            .generation(index)
            .expect("BUG: a claimed slot carries the generation the claim stepped it to");
        Some(SignalSlot::new(self.id, index, generation.as_u32()))
    }

    /// Record that `reader` looked a publishing element up and read `fields` of what it found:
    /// `Some(source)` the provider's source, `None` no provider. Inside a hook window the lookup
    /// is a hook's. Nothing with no half open, by another element than the half's reader, or for
    /// a stale source.
    pub(crate) fn look_up(&self, reader: ElementId, source: Option<SignalSlot>, fields: FieldSet) {
        let hook = self.flags.in_hook.get();
        let mut inner = self.inner.borrow_mut();
        let index = match source {
            Some(slot) => {
                if self.check(&inner, slot).is_err() {
                    return;
                }
                Some(slot.index())
            }
            None => None,
        };
        inner.ledger.look_up(reader, index, fields, hook);
    }

    /// `fields` of what the element of `source` publishes changed: mark the source. `Some`
    /// whether the mark is fresh when it left work pending, which the caller admits through its
    /// pass's frame wake (`ElementOwner::mark_published`). Nobody is scheduled here.
    pub(crate) fn mark_published(&self, source: SignalSlot, fields: FieldSet) -> Option<bool> {
        let mut inner = self.inner.borrow_mut();
        self.check(&inner, source).ok()?;
        match inner.ledger.mark(source.index(), fields) {
            MarkOutcome::Pending { fresh } => {
                self.flags.marked.set(true);
                Some(fresh)
            }
            MarkOutcome::Unread => None,
        }
    }

    /// `reader` left the tree for now: each of its lookups ends, since what it finds depends on
    /// where it stands next. Returns whether one did; the element keeps that answer for its
    /// activation, which runs `did_change_dependencies` before its next build.
    pub(crate) fn deactivate(&self, reader: ElementId) -> bool {
        let (ended, found_open) = self.inner.borrow_mut().ledger.deactivate(reader);
        if found_open {
            report_half_left_open("an element was deactivated");
        }
        ended
    }

    /// Whether `reader` holds a lookup of a publishing element, found or not: a change of the
    /// types an element above it publishes may move what it finds.
    pub(crate) fn looks_up_a_provider(&self, reader: ElementId) -> bool {
        self.inner.borrow().ledger.looks_up_a_provider(reader)
    }

    /// The readers of what `provider` publishes, in the order each first looked it up
    /// (test/diagnostic probe).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn published_readers(&self, provider: ElementId) -> Vec<ElementId> {
        let inner = self.inner.borrow();
        inner
            .ledger
            .published_by(provider)
            .map_or_else(Vec::new, |index| inner.ledger.readers_of(index))
    }

    /// Record that `reader` read `fields` of `slot` in its build. Nothing inside a hook window,
    /// with no half open, or for a stale slot.
    pub(crate) fn record_read(&self, reader: ElementId, slot: SignalSlot, fields: FieldSet) {
        if self.flags.in_hook.get() {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        if self.check(&inner, slot).is_err() {
            return;
        }
        inner.ledger.read(reader, slot.index(), fields);
    }

    /// Takes each reader a mark woke off the dirty list, with its reason, into `landed`, in the
    /// order the sources were first marked and, inside a source, the order its readers first
    /// read it (ADR-0549 §1). The drain's absorb calls it before every pop.
    pub(crate) fn fan_out(&self, landed: &mut Vec<(ElementId, RebuildReasons)>) {
        if !self.flags.marked.get() {
            return;
        }
        self.settle_computed();
        let found_open = self.inner.borrow_mut().ledger.fan_out(landed);
        self.flags.marked.set(false);
        if found_open {
            report_half_left_open("a fan-out ran");
        }
    }

    /// Whether a mark waits for the next fan-out: build work no id shows yet.
    pub(crate) fn has_marks(&self) -> bool {
        self.flags.marked.get()
    }

    /// The reasons the next fan-out would wake `element` for. A computed value that waits to be
    /// worked out counts as a change, though it may come out equal.
    pub(crate) fn pending_reasons(&self, element: ElementId) -> Option<RebuildReasons> {
        if !self.flags.marked.get() {
            return None;
        }
        let inner = self.inner.borrow();
        inner.ledger.pending_reasons(element)
    }

    /// Gives back the room the ledger grew beyond what it holds (`BuildOwner::reclaim`).
    pub(crate) fn release_room(&self) {
        let found_open = {
            let mut inner = self.inner.borrow_mut();
            inner.free.shrink_to_fit();
            inner.generations.shrink_to_fit();
            inner.retiring.shrink_to_fit();
            inner.computed.release_room();
            inner.ledger.release_room()
        };
        if found_open {
            report_half_left_open("the ledger gave back its room");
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
        self.release_slots_of(element, true);
    }

    /// Releases every slot owned by `element` and leaves its edges: a state that failed to be
    /// made keeps what its hooks looked up (ADR-0549 §1), and its element stays.
    pub(crate) fn release_owned(&self, element: ElementId) {
        self.release_slots_of(element, false);
    }

    fn release_slots_of(&self, element: ElementId, unmount: bool) {
        let (released, values, found_open) = {
            let mut inner = self.inner.borrow_mut();
            if inner.preserving_close {
                return;
            }
            let found_open = unmount && inner.ledger.unmount(element);
            if !inner.ledger.owns_any(element) {
                drop(inner);
                if found_open {
                    report_half_left_open("an element unmounted");
                }
                return;
            }
            let owned = inner.ledger.owned_by(element);
            // An element that owns no slot releases no value, so no destructor
            // can ask for a new owned slot while it is retiring.
            inner.retiring.push(element);
            let mut released: SmallVec<[SignalSlot; 4]> = SmallVec::with_capacity(owned.len());
            let mut values: SmallVec<[ReleasedSlot; 4]> = SmallVec::with_capacity(owned.len());
            for index in owned {
                let generation = inner
                    .generations
                    .generation(index)
                    .expect("BUG: a live slot carries its generation");
                released.push(SignalSlot::new(self.id, index, generation.as_u32()));
                values.push(Self::release_index(&mut inner, index));
            }
            (released, values, found_open)
        };
        if found_open {
            report_half_left_open("an element unmounted");
        }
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

    /// Elements that hold an edge to `slot`, in the order each first read it
    /// (test/diagnostic probe).
    #[must_use]
    pub fn readers_of(&self, slot: SignalSlot) -> Vec<ElementId> {
        let inner = self.inner.borrow();
        match self.check(&inner, slot) {
            Ok(()) => inner.ledger.readers_of(slot.index()),
            Err(_) => Vec::new(),
        }
    }

    /// Every live slot with its readers and owner — the introspection surface
    /// for devtools and agents.
    #[must_use]
    pub fn snapshot(&self) -> Vec<SlotInfo> {
        let inner = self.inner.borrow();
        (0..inner.slots)
            .filter(|&index| inner.ledger.value(index).is_some())
            .map(|index| {
                let generation = inner
                    .generations
                    .generation(index)
                    .expect("BUG: a live slot carries its generation");
                SlotInfo {
                    slot: SignalSlot::new(self.id, index, generation.as_u32()),
                    readers: inner.ledger.readers_of(index),
                    owner: inner.ledger.owner(index),
                }
            })
            .collect()
    }

    /// The edges of released sources that no reader has passed yet (test/diagnostic probe):
    /// each is freed by its reader's next completed build, deactivation or unmount, or by
    /// `BuildOwner::reclaim` (ADR-0549 §1).
    #[cfg(any(test, feature = "testing"))]
    #[doc(hidden)]
    #[must_use]
    pub fn tombstones(&self) -> usize {
        self.inner.borrow().ledger.tombstones()
    }

    /// Number of live slots (test/diagnostic probe).
    #[must_use]
    pub fn live_slot_count(&self) -> usize {
        let inner = self.inner.borrow();
        (0..inner.slots)
            .filter(|&index| inner.ledger.value(index).is_some())
            .count()
    }
}

/// Reports a build half that was found open where none may be: its `BuildHalf` was forgotten, or
/// its drop found the graph borrowed. The half was ended as one that unwound.
#[cold]
fn report_half_left_open(when: &'static str) {
    drop(catch(|| {
        tracing::error!(
            target: "flui.signals",
            when,
            "a build half was left open; it was ended as a half that unwound"
        );
    }));
}

/// The build half of one element ([`Reactive::build_half`]). Dropped without
/// [`end`](Self::end), it ends as a half that unwound.
pub(crate) struct BuildHalf {
    inner: Option<Rc<RefCell<Inner>>>,
}

impl BuildHalf {
    /// Ends the half. `completed`: the build returned its views and no `ErrorView` stands in for
    /// it.
    #[inline]
    pub(crate) fn end(mut self, completed: bool) {
        if let Some(inner) = self.inner.take() {
            inner.borrow_mut().ledger.end(completed);
        }
    }
}

impl Drop for BuildHalf {
    fn drop(&mut self) {
        if let Some(cell) = self.inner.take()
            && let Ok(mut inner) = cell.try_borrow_mut()
        {
            inner.ledger.end(false);
        }
    }
}

/// An open hook window ([`Reactive::hook_window`]). Its drop puts back the window it found, when
/// the hook returns or unwinds.
pub(crate) struct HookWindow {
    flags: Rc<Flags>,
    previous: bool,
}

impl Drop for HookWindow {
    fn drop(&mut self) {
        self.flags.in_hook.set(self.previous);
    }
}

// ------------------------------------------------------------- lending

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
/// last, so a capture whose destructor panics cannot bypass the end of the
/// loan or the mark (generated closure drop glue aborts when two captured
/// fields panic, so it must not run inside those steps).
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

impl Reactive {
    /// The value of `slot`, lent out of the graph's borrow: a clone of its `Rc`. A read takes
    /// `try_borrow` of it and a write `try_borrow_mut`, so a write inside a read or anything
    /// inside a write of the same source is [`SignalError::Reentrant`], and a read inside a
    /// read succeeds.
    fn lend(&self, slot: SignalSlot) -> Result<SourceValue, SignalError> {
        let inner = self.inner.borrow();
        self.check(&inner, slot)?;
        inner
            .ledger
            .value(slot.index())
            .cloned()
            .ok_or(SignalError::Released {
                index: slot.index(),
                generation: slot.generation(),
            })
    }

    /// [`Self::lend`] for a read: a computed value is brought up to date first.
    fn lend_current(&self, slot: SignalSlot) -> Result<SourceValue, SignalError> {
        let current = {
            let inner = self.inner.borrow();
            self.check(&inner, slot)?;
            if inner.ledger.is_computed_not_current(slot.index()) {
                None
            } else {
                inner.ledger.value(slot.index()).cloned()
            }
        };
        if let Some(value) = current {
            return Ok(value);
        }
        self.bring_up_to_date(slot.index())?;
        self.lend(slot)
    }

    /// The write-side refusal shared by every mutating entry point, checked
    /// before anything else (so an equal `set_if_changed` inside `build` is
    /// still refused).
    fn refuse_if_building(&self, slot: SignalSlot) -> Result<(), SignalError> {
        let inner = self.inner.borrow();
        self.check(&inner, slot)?;
        if let Some(computed) = inner.running_compute() {
            drop(inner);
            tracing::warn!(
                target: "flui.signals",
                slot = ?slot,
                ?computed,
                "refused: a signal was written while a computed value was worked out (write from a callback)"
            );
            return Err(SignalError::WrittenDuringCompute {
                index: computed.index(),
            });
        }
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

    /// The type is checked before anything is marked, so a write through a
    /// handle of the wrong `T` changes nothing and marks nothing.
    fn write<T: 'static, R>(
        &self,
        slot: SignalSlot,
        site: CreationSite,
        f: impl FnMut(&mut T) -> R,
    ) -> Result<R, SignalError> {
        self.write_marking(slot, site, &Cell::new(FieldSet::ALL), f)
    }

    /// [`Reactive::write`] that marks the fields in `marks` once `f` returned or unwound: the
    /// fields a model's write borrowed, so far as `f` got. Nothing is marked while `marks` is
    /// empty.
    fn write_marking<T: 'static, R>(
        &self,
        slot: SignalSlot,
        site: CreationSite,
        marks: &Cell<FieldSet>,
        mut f: impl FnMut(&mut T) -> R,
    ) -> Result<R, SignalError> {
        // Preparation can execute tracing subscribers while refusing a build
        // write. Keep the opaque updater outside that unwind too: destroying
        // its captures during a telemetry panic could otherwise abort before
        // the caller regains control.
        let mut first = FirstPanic::new();
        let Some(prepared) = first.contain(|| {
            self.refuse_if_building(slot)?;
            self.lend(slot)
        }) else {
            crate::drop_contained(f);
            raise(first);
        };
        let value = prepared?;
        let outcome = {
            let Ok(mut lent) = value.try_borrow_mut() else {
                drop_lent(value, &mut first);
                raise_held(first);
                return Err(SignalError::Reentrant {
                    index: slot.index(),
                });
            };
            let Some(typed) = lent.downcast_mut::<T>() else {
                drop(lent);
                drop_lent(value, &mut first);
                raise_held(first);
                return Err(SignalError::TypeMismatch {
                    index: slot.index(),
                    expected: type_name::<T>(),
                });
            };
            // `f` must remain outside the caught invocation: consuming a
            // `FnOnce` there would destroy its captures while the updater
            // panic is still unwinding, and a panicking capture destructor
            // would abort the process before the catch can return. The loan
            // ends and the source is marked whatever the updater did, in that
            // order, and the first of the failures is the one raised.
            first.contain(|| f(typed))
        };
        let fields = marks.get();
        if !fields.is_empty() {
            first.contain(|| self.mark(slot, site, fields));
        }
        drop_lent(value, &mut first);
        Ok(settle_opaque(first, outcome, f))
    }
}

/// A mark that waits to be admitted through the owner's inbox once the graph's borrow ended.
struct Admission {
    to: Rc<BuildAdmission>,
    fresh: bool,
}

impl Admission {
    fn admit(self) {
        self.to.admitted(self.fresh);
    }
}

/// Ends a loan: drops the clone of a source's `Rc`, which destroys the value when its source was
/// released while it was lent, under containment.
fn drop_lent(value: SourceValue, first: &mut FirstPanic) {
    if Rc::strong_count(&value) == 1 {
        first.contain(|| drop(value));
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
        let value = self.lend_current(slot)?;
        let mut first = FirstPanic::new();
        {
            let Ok(lent) = value.try_borrow() else {
                drop_lent(value, &mut first);
                raise_held(first);
                return Err(SignalError::Reentrant {
                    index: slot.index(),
                });
            };
            // The reader's panic is the first failure; the loan ends whatever
            // it did.
            first.contain(|| read(&*lent));
        }
        drop_lent(value, &mut first);
        raise_held(first);
        Ok(())
    }
}

impl Reactive {
    /// `fields` of `slot` changed: mark its source, and admit the mark through the owner's
    /// inbox when it left work pending (ADR-0549 §1). Nobody is scheduled here: the drain's
    /// fan-out wakes the readers before its next pop.
    fn mark(&self, slot: SignalSlot, site: CreationSite, fields: FieldSet) {
        let ((pending, admission), readers) = {
            let mut inner = self.inner.borrow_mut();
            let Ok(()) = self.check(&inner, slot) else {
                return;
            };
            let marked = self.mark_changed(&mut inner, slot.index(), fields);
            (marked, inner.ledger.readers(slot.index()))
        };
        if let Some(admission) = admission {
            admission.admit();
        }
        self.ran(site, TrailStep::Write { readers });
        tracing::debug!(
            target: "flui.signals",
            slot = ?slot,
            readers,
            pending,
            "signal written"
        );
    }

    /// Marks the source at `index` for its elements and for the computed values behind it.
    /// Returns whether that left work pending, and what the caller admits once the borrow ended.
    fn mark_changed(
        &self,
        inner: &mut Inner,
        index: u32,
        fields: FieldSet,
    ) -> (bool, Option<Admission>) {
        let mark_outcome = inner.ledger.mark(index, fields);
        let listed = if inner.ledger.has_computed_readers(index) {
            inner
                .computed
                .source_changed(index, fields, &mut inner.ledger)
        } else {
            PendingCompute::Nothing
        };
        let fresh = match (mark_outcome, listed) {
            (MarkOutcome::Unread, PendingCompute::Nothing) => return (false, None),
            (MarkOutcome::Pending { fresh: marked }, PendingCompute::Pending { fresh: listed }) => {
                marked || listed
            }
            (MarkOutcome::Pending { fresh }, PendingCompute::Nothing)
            | (MarkOutcome::Unread, PendingCompute::Pending { fresh }) => fresh,
        };
        self.flags.marked.set(true);
        let admission = inner.admission.clone().map(|to| Admission { to, fresh });
        (true, admission)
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
            graph.lend(slot)
        }) else {
            crate::drop_contained(pending.take());
            raise(first);
        };
        let value = prepared?;
        let retired = {
            let Ok(mut lent) = value.try_borrow_mut() else {
                drop_lent(value, &mut first);
                raise_held(first);
                return Err(SignalError::Reentrant {
                    index: slot.index(),
                });
            };
            let Some(typed) = lent.downcast_mut::<T>() else {
                drop(lent);
                drop_lent(value, &mut first);
                raise_held(first);
                return Err(SignalError::TypeMismatch {
                    index: slot.index(),
                    expected: type_name::<T>(),
                });
            };
            // `replace` commits without running either destructor. Ending the
            // loan, marking the source, and retiring the old value are distinct
            // phases. Protocol state is complete before opaque aggregate drop
            // glue runs: Rust cannot generically contain two field destructors
            // that panic while their aggregate is being destroyed.
            std::mem::replace(
                typed,
                pending
                    .take()
                    .expect("BUG: a signal replacement is consumed only once"),
            )
        };
        first.contain(|| graph.mark(slot, site, FieldSet::ALL));
        drop_lent(value, &mut first);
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
        let graph = w.graph(writer::sealed::Token::new());
        let marks = Cell::new(FieldSet::NONE);
        let marking = &marks;
        let mut pending = Some(value);
        let (changed, retired) = graph.write_marking(
            self.slot(),
            CreationSite::here(),
            &marks,
            move |current: &mut T| {
                let Some(value) = pending.take() else {
                    return (false, None);
                };
                if *current == value {
                    return (false, Some(value));
                }
                marking.set(FieldSet::ALL);
                (true, Some(std::mem::replace(current, value)))
            },
        )?;
        drop(retired);
        Ok(changed)
    }
}

/// The sink that subscribes one element: minted by `make_build_ctx` for the
/// element about to build.
/// Private to this crate, so no scope built elsewhere can subscribe an
/// element.
#[derive(Clone, Copy)]
pub(crate) struct ElementReads<'a> {
    graph: &'a Reactive,
    element: ElementId,
}

impl<'a> ElementReads<'a> {
    pub(crate) fn new(graph: &'a Reactive, element: ElementId) -> Self {
        Self { graph, element }
    }

    /// The graph the element's reads resolve against.
    pub(crate) fn graph(&self) -> &'a Reactive {
        self.graph
    }
}

impl ReaderSink for ElementReads<'_> {
    fn subscribe(&self, slot: SignalSlot, fields: FieldSet) {
        self.graph.record_read(self.element, slot, fields);
    }
}

#[cfg(test)]
impl Reactive {
    /// One completed build half of `reader` that reads each of `slots` whole.
    pub(crate) fn read_in_build(&self, reader: ElementId, slots: &[SignalSlot]) {
        let half = self.build_half(reader);
        for &slot in slots {
            self.record_read(reader, slot, FieldSet::ALL);
        }
        half.end(true);
    }

    /// The bytes the ledger's edges and element table hold, used or not.
    pub(crate) fn ledger_room_bytes(&self) -> usize {
        self.inner.borrow().ledger.room_bytes()
    }

    /// The readers the next fan-out wakes, with their reasons, in the order woken.
    pub(crate) fn woken(&self) -> Vec<(ElementId, RebuildReasons)> {
        let mut landed = Vec::new();
        self.fan_out(&mut landed);
        landed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::RebuildReason;

    use super::*;
    use crate::owner::ExternalBuildInbox;

    // The graph itself cannot subscribe
    // anyone; the element sink this crate mints can.
    static_assertions::assert_not_impl_any!(Reactive: ReaderSink);
    static_assertions::assert_impl_all!(ElementReads<'static>: ReaderSink);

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
        reactive.set_admission(BuildAdmission::new(Arc::clone(&inbox), None));
        (reactive, inbox)
    }

    /// The readers the next fan-out wakes, each once, sorted.
    fn woken(r: &Reactive) -> Vec<ElementId> {
        let mut ids: Vec<_> = r.woken().into_iter().map(|(reader, _)| reader).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    #[test]
    fn write_schedules_exactly_the_registered_readers() {
        let (r, inbox) = graph_with_inbox();
        let a = r.signal(1u32);
        let b = r.signal(2u32);
        let e1 = ElementId::new(1);
        let e2 = ElementId::new(2);
        r.read_in_build(e1, &[a.slot()]);
        r.read_in_build(e2, &[b.slot()]);

        a.set(&w(&r), 10).unwrap();

        assert!(inbox.ids_for_test().is_empty(), "a write queues no id");
        let landed = r.woken();
        assert_eq!(landed.len(), 1);
        assert_eq!(landed[0].0, e1);
        assert!(landed[0].1.contains(RebuildReason::SignalChange));
        assert_eq!(a.peek(&r, |v| *v).unwrap(), 10);
    }

    #[test]
    fn a_build_that_unwinds_keeps_its_previous_read_set() {
        for count in [1, 9] {
            for partial_read in [false, true] {
                let (r, _) = graph_with_inbox();
                let signals = (0..count).map(|_| r.signal(0u8)).collect::<Vec<_>>();
                let slots = signals
                    .iter()
                    .map(|signal| signal.slot())
                    .collect::<Vec<_>>();
                let elements = (1..=count).map(ElementId::new).collect::<Vec<_>>();
                for element in &elements {
                    r.read_in_build(*element, &slots);
                }

                // A failure before or after a partial read keeps every old
                // dependency, including large read sets, and the order of
                // first reads.
                let element = elements[0];
                let half = r.build_half(element);
                if partial_read {
                    r.record_read(element, slots[0], FieldSet::ALL);
                }
                half.end(false);
                for signal in &signals {
                    assert_eq!(r.readers_of(signal.slot()), elements, "still subscribed");
                    signal.set(&w(&r), 1).unwrap();
                }
                assert_eq!(woken(&r), elements, "all readers remain deliverable");
            }
        }
    }

    #[test]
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
        r.end_element_build(e1);
        assert_eq!(a.set(&w(&r), 1), Ok(()));
        assert!(r.try_signal(7u8).is_ok());
    }

    #[test]
    fn unmounting_an_element_releases_what_it_owned_and_its_reads() {
        let (r, _) = graph_with_inbox();
        let e1 = ElementId::new(1);
        let shared = r.signal(0u8);
        let owned = r.signal_owned_by(e1, 0u8);
        r.read_in_build(e1, &[shared.slot(), owned.slot()]);

        r.release_element(e1);

        assert!(matches!(
            owned.peek(&r, |v| *v),
            Err(SignalError::Released { .. })
        ));
        assert_eq!(
            r.readers_of(shared.slot()),
            [] as [flui_foundation::ElementId; 0]
        );
        shared.set(&w(&r), 1).unwrap();
        assert_eq!(woken(&r), [] as [ElementId; 0]);

        let fresh = r.signal(9u8);
        assert_eq!(
            fresh.slot().index(),
            owned.slot().index(),
            "the freed slot is reused"
        );
        assert_ne!(fresh.slot().generation(), owned.slot().generation());
        assert!(owned.peek(&r, |v| *v).is_err(), "the old handle stays dead");
    }

    /// A read inside a read of one source succeeds; a write inside a read, or
    /// anything inside a write, of the same source is refused.
    #[test]
    fn a_read_inside_a_read_of_one_source_succeeds_and_a_write_inside_it_is_refused() {
        let (r, _) = graph_with_inbox();
        let a = r.signal(3u32);
        let nested = a.peek(&r, |outer| *outer + a.peek(&r, |inner| *inner).unwrap());
        assert_eq!(nested, Ok(6));
        let refused = a.peek(&r, |_| a.set(&w(&r), 1));
        assert_eq!(
            refused,
            Ok(Err(SignalError::Reentrant {
                index: a.slot().index()
            }))
        );
        let inside_write = a.update(&w(&r), |_| a.peek(&r, |v| *v));
        assert_eq!(
            inside_write,
            Ok(Err(SignalError::Reentrant {
                index: a.slot().index()
            }))
        );
        assert_eq!(a.peek(&r, |v| *v), Ok(3));
    }

    #[test]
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

    #[test]
    fn releasing_a_slot_from_its_panicking_update_remains_authoritative() {
        let (r, _) = graph_with_inbox();
        let a = r.signal(String::from("alive"));
        r.read_in_build(ElementId::new(1), &[a.slot()]);

        let outcome = flui_foundation::panic::catch(|| {
            let _ = a.update(&w(&r), |value| {
                value.push_str(" but lent");
                r.release(a.slot());
                panic!("release wins");
            });
        });

        let payload = outcome.expect_err("the updater panic must resume");
        assert_eq!(
            payload.payload().downcast_ref::<&str>(),
            Some(&"release wins")
        );
        assert!(matches!(
            a.peek(&r, String::len),
            Err(SignalError::Released { .. })
        ));
        assert!(
            woken(&r).is_empty(),
            "a released slot has no surviving value or readers to invalidate"
        );
    }

    #[test]
    fn reader_panic_keeps_priority_over_a_released_values_destructor_panic() {
        let (r, _) = graph_with_inbox();
        let signal = r.signal(DropBomb("value destructor probe"));

        let outcome = flui_foundation::panic::catch(|| {
            let _ = signal.peek(&r, |_| {
                r.release(signal.slot());
                panic!("reader probe");
            });
        });

        let payload = outcome.expect_err("the reader panic must resume");
        assert_eq!(
            payload.payload().downcast_ref::<&str>(),
            Some(&"reader probe"),
            "the released value's destructor panic must remain secondary"
        );
    }

    #[test]
    fn a_panicking_update_returns_the_loaned_value_and_marks_its_readers() {
        let (r, _) = graph_with_inbox();
        let a = r.signal(3u32);
        let e1 = ElementId::new(1);
        let e2 = ElementId::new(2);
        r.read_in_build(e1, &[a.slot()]);
        r.read_in_build(e2, &[a.slot()]);

        let read = flui_foundation::panic::catch(|| a.peek(&r, |_| panic!("reader panics")));
        assert!(read.is_err());
        assert_eq!(
            a.peek(&r, |v| *v),
            Ok(3),
            "the value came back after the read panic"
        );

        let write = flui_foundation::panic::catch(|| {
            a.update(&w(&r), |v| {
                *v = 99;
                panic!("writer panics");
            })
        });
        let payload = write.expect_err("writer panic must resume after the mark");
        assert_eq!(
            payload.payload().downcast_ref::<&str>(),
            Some(&"writer panics")
        );
        assert_eq!(
            a.peek(&r, |v| *v),
            Ok(99),
            "the (partially) written value came back; the slot is usable"
        );
        assert_eq!(
            woken(&r),
            vec![e1, e2],
            "a partially committed value must not stay invisible to its readers"
        );
        a.set(&w(&r), 5).unwrap();
        assert_eq!(
            woken(&r),
            vec![e1, e2],
            "and the slot still marks afterwards"
        );
    }

    #[test]
    fn updater_panic_keeps_priority_over_a_secondary_wake_panic() {
        let inbox = Arc::new(ExternalBuildInbox::default());
        let r = Reactive::new();
        r.set_admission(BuildAdmission::new(
            Arc::clone(&inbox),
            Some(Arc::new(|| panic!("wake probe"))),
        ));
        let signal = r.signal(0u8);
        let readers = [ElementId::new(1), ElementId::new(2)];
        for reader in readers {
            r.read_in_build(reader, &[signal.slot()]);
        }

        let outcome = flui_foundation::panic::catch(|| {
            signal.update(&w(&r), |value| {
                *value = 1;
                panic!("updater probe");
            })
        });

        let payload = outcome.expect_err("the updater panic must resume");
        assert_eq!(
            payload.payload().downcast_ref::<&str>(),
            Some(&"updater probe")
        );
        assert_eq!(woken(&r), readers);
        assert_eq!(signal.peek(&r, |value| *value), Ok(1));
    }

    #[test]
    fn updater_panic_keeps_priority_over_its_captures_destructor_panic() {
        let (r, _) = graph_with_inbox();
        let signal = r.signal(0u8);
        let reader = ElementId::new(1);
        r.read_in_build(reader, &[signal.slot()]);
        let capture = DropBomb("updater capture destructor probe");

        let outcome = flui_foundation::panic::catch(|| {
            signal.update(&w(&r), move |value| {
                let _capture_stays_owned_by_the_updater = &capture;
                *value = 1;
                panic!("updater probe");
            })
        });

        let payload = outcome.expect_err("the updater panic must resume");
        assert_eq!(
            payload.payload().downcast_ref::<&str>(),
            Some(&"updater probe"),
            "the capture destructor panic must remain secondary"
        );
        assert_eq!(signal.peek(&r, |value| *value), Ok(1));
        assert_eq!(
            woken(&r),
            vec![reader],
            "the partially committed update must still mark its source"
        );
        signal
            .set(&w(&r), 2)
            .expect("the signal remains usable after both contained panics");
        assert_eq!(signal.peek(&r, |value| *value), Ok(2));
    }

    /// A wake that fails while an update marks its source is reported, not
    /// unwound into the writer: the value is committed, the source is marked
    /// and the wake stays owed, and the updater and its captures end normally.
    #[test]
    fn a_failing_wake_during_an_update_is_reported_not_unwound() {
        let inbox = Arc::new(ExternalBuildInbox::default());
        let r = Reactive::new();
        r.set_admission(BuildAdmission::new(
            Arc::clone(&inbox),
            Some(Arc::new(|| panic!("wake probe"))),
        ));
        let signal = r.signal(0u8);
        let reader = ElementId::new(1);
        r.read_in_build(reader, &[signal.slot()]);
        let capture_dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let capture = DropFlagged(Arc::clone(&capture_dropped));

        let outcome = flui_foundation::panic::catch(|| {
            signal.update(&w(&r), move |value| {
                let _capture_stays_owned_by_the_updater = &capture;
                *value = 1;
            })
        });

        assert!(
            matches!(outcome, Ok(Ok(()))),
            "the failing wake is reported, not unwound into the writer"
        );
        assert!(
            capture_dropped.load(std::sync::atomic::Ordering::Relaxed),
            "the updater ended normally"
        );
        assert_eq!(signal.peek(&r, |value| *value), Ok(1));
        assert!(r.has_marks(), "the mark stays pending");
        assert_eq!(woken(&r), vec![reader]);
    }

    /// Records that it was dropped.
    struct DropFlagged(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for DropFlagged {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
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

    /// The first, a middle and the last of sixteen owned sources released, then the rest, and
    /// the owner unmounted after each: the owner's list holds what is left, and its unmount
    /// releases exactly that.
    #[test]
    fn releasing_an_owned_source_takes_it_off_its_owners_list() {
        for released in [vec![0usize], vec![7], vec![15], vec![0, 7, 15]] {
            for unmount in [false, true] {
                let (r, _) = graph_with_inbox();
                let e1 = ElementId::new(1);
                let slots: Vec<SignalSlot> = (0..16_u32)
                    .map(|idx| r.signal_owned_by(e1, idx).slot())
                    .collect();
                for &at in &released {
                    r.release(slots[at]);
                }
                assert_eq!(r.snapshot().len(), 16 - released.len());
                assert!(r.snapshot().iter().all(|info| info.owner == Some(e1)));
                if unmount {
                    r.release_element(e1);
                    assert_eq!(r.live_slot_count(), 0, "{released:?}");
                    continue;
                }
                for (at, &slot) in slots.iter().enumerate() {
                    if !released.contains(&at) {
                        r.release(slot);
                    }
                }
                assert!(
                    r.inner.borrow().ledger.owned_by(e1).is_empty(),
                    "releasing every slot owned by an element empties its list"
                );
                let other = r.signal(0u8);
                r.release_element(e1);
                assert_eq!(
                    other.peek(&r, |v| *v),
                    Ok(0),
                    "the unmount releases no other slot"
                );
            }
        }
    }

    #[test]
    fn set_if_changed_refuses_reentrant_write_inside_eq() {
        #[derive(Clone)]
        struct ReentrantEq {
            value: u32,
            graph: Reactive,
            slot: Rc<Cell<Option<Signal<ReentrantEq>>>>,
            nested_err: Rc<Cell<Option<u32>>>,
        }

        impl PartialEq for ReentrantEq {
            fn eq(&self, other: &Self) -> bool {
                if let Some(sig) = self.slot.get() {
                    let writer = w(&self.graph);
                    if let Err(SignalError::Reentrant { index }) = sig.set(
                        &writer,
                        ReentrantEq {
                            value: 99,
                            graph: self.graph.clone(),
                            slot: Rc::clone(&self.slot),
                            nested_err: Rc::clone(&self.nested_err),
                        },
                    ) {
                        self.nested_err.set(Some(index));
                    }
                }
                self.value == other.value
            }
        }

        let (r, _) = graph_with_inbox();
        let slot_cell = Rc::new(Cell::new(None));
        let nested_err = Rc::new(Cell::new(None));
        let sig = r.signal(ReentrantEq {
            value: 1,
            graph: r.clone(),
            slot: Rc::clone(&slot_cell),
            nested_err: Rc::clone(&nested_err),
        });
        slot_cell.set(Some(sig));

        let writer = w(&r);
        let changed = sig.set_if_changed(
            &writer,
            ReentrantEq {
                value: 2,
                graph: r.clone(),
                slot: Rc::clone(&slot_cell),
                nested_err: Rc::clone(&nested_err),
            },
        );
        assert_eq!(changed, Ok(true));
        assert_eq!(nested_err.get(), Some(sig.slot().index()));
        assert_eq!(sig.peek(&r, |v| v.value), Ok(2));
    }
}
