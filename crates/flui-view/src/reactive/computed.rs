//! Computed values: a source whose value the graph works out from other sources (ADR-0640).
//!
//! A computed value is a slot of the same arena as a signal, so an element reads it through the
//! same edge of the ledger. This module adds the edges between sources: which computed values
//! read which source, and whether each is still what its sources make it.
//!
//! A write walks those edges once and only marks ([`ComputedValues::source_changed`]): the
//! computed values that read the source are [`State::Outdated`], the ones behind them
//! [`State::Unverified`]. Nothing runs inside the write. A value is worked out when it is read,
//! or by the drain before it wakes readers ([`Reactive::settle_computed`]), and only then for a
//! value an element reads. An unverified value first brings what it read up to date and runs
//! only if one of those changed, so a diamond never shows two generations at once, and a value
//! that comes out equal wakes nobody.
//!
//! The application's closure, its `PartialEq` and its destructors run with nothing of the graph
//! borrowed.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::panic::{FirstPanic, catch, discard_payload};
use flui_foundation::read_scope::{
    FieldSet, ReadScope, ReadSignal, ReaderSink, ScopeRef, Signal, SignalError, SignalSlot,
};
use flui_foundation::{BuildPhaseGuard, ElementId, ensure_stack};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::ledger::{Ledger, SourceValue};
use super::{Reactive, raise_held};

/// Type-erased evaluator for a computed value's closure, allowing steady-state
/// recomputations to overwrite their `Rc<RefCell<T>>` slot in place without a
/// fresh heap allocation per tick.
pub(super) trait ErasedCompute {
    #[expect(
        clippy::too_many_arguments,
        reason = "internal typed compute evaluation and commit step"
    )]
    fn run_and_commit(
        &self,
        graph: &Reactive,
        index: u32,
        slot: SignalSlot,
        scope: &ComputeScope<'_>,
        held: SourceValue,
        was_told: bool,
        run: u64,
        releases: u64,
        first: &mut FirstPanic,
    );
}

pub(super) type Compute = Rc<dyn ErasedCompute>;

struct TypedCompute<T, F> {
    compute: F,
    _marker: std::marker::PhantomData<fn() -> T>,
}

enum EvalOutcome<T> {
    Unchanged,
    Changed(T),
}

impl<T, F> ErasedCompute for TypedCompute<T, F>
where
    T: PartialEq + 'static,
    F: Fn(&ComputeScope<'_>) -> T + 'static,
{
    fn run_and_commit(
        &self,
        graph: &Reactive,
        index: u32,
        slot: SignalSlot,
        scope: &ComputeScope<'_>,
        held: SourceValue,
        was_told: bool,
        run: u64,
        releases: u64,
        first: &mut FirstPanic,
    ) {
        let outcome = first.contain(|| {
            let value = (self.compute)(scope);
            let equal = held.try_borrow().is_ok_and(|borrowed| {
                borrowed
                    .downcast_ref::<T>()
                    .is_some_and(|current| *current == value)
            });
            if equal {
                EvalOutcome::Unchanged
            } else {
                EvalOutcome::Changed(value)
            }
        });
        let failed = outcome.is_none();
        let mut next_val = match outcome {
            Some(EvalOutcome::Changed(value)) => Some(value),
            Some(EvalOutcome::Unchanged) | None => None,
        };
        let mut reads = std::mem::take(&mut *scope.run.reads.borrow_mut());
        let mut retired_val: Option<T> = None;
        let mut retired_cell: Option<SourceValue> = None;
        let mut unused_val: Option<T> = None;
        let admission = {
            let mut inner = graph.inner.borrow_mut();
            if inner.generation_matches(&slot) {
                if inner.computed.releases != releases {
                    // A source that left while the closure ran has no edge: its slot may be
                    // another's by now.
                    reads.retain(|(source, _)| inner.generation_matches(source));
                }
                if failed || inner.computed.runs != run {
                    inner.computed.join_reads(index, &mut reads, failed);
                }
                {
                    let inner_ref = &mut *inner;
                    inner_ref
                        .computed
                        .set_reads(index, &reads, &mut inner_ref.ledger);
                }
                let mut changed = next_val.is_some();
                if let Some(node) = inner.computed.nodes.get_mut(&index) {
                    changed = if failed {
                        !was_told
                    } else {
                        changed || node.shows_failure
                    };
                    node.shows_failure = failed;
                    node.state = if failed {
                        State::Failed
                    } else {
                        State::Current
                    };
                }
                inner.ledger.set_computed_not_current(index, failed);
                inner.ledger.set_computed_pending_wake(index, false);
                if let Some(value) = next_val.take() {
                    let same_cell = inner
                        .ledger
                        .value(index)
                        .is_some_and(|current| Rc::ptr_eq(current, &held));
                    let overwritten = if same_cell {
                        if let Ok(mut guard) = held.try_borrow_mut() {
                            if let Some(slot_t) = guard.downcast_mut::<T>() {
                                retired_val = Some(std::mem::replace(slot_t, value));
                                None
                            } else {
                                Some(value)
                            }
                        } else {
                            Some(value)
                        }
                    } else {
                        Some(value)
                    };
                    if let Some(value) = overwritten {
                        let next_cell: SourceValue = Rc::new(RefCell::new(value));
                        retired_cell = inner.ledger.replace_value(index, next_cell);
                    }
                }
                changed
                    .then(|| graph.mark_changed(&mut inner, index, FieldSet::ALL).1)
                    .flatten()
            } else {
                // The value was released while its closure ran.
                unused_val = next_val.take();
                None
            }
        };
        if let Some(admission) = admission {
            admission.admit();
        }
        // The held cell goes before the retired value/cell, so that the value's destructor runs in
        // one place. Writes are still refused here: one from a destructor would make the value run
        // again for as long as it writes.
        first.contain(|| drop(held));
        first.contain(|| drop(retired_val));
        first.contain(|| drop(retired_cell));
        first.contain(|| drop(unused_val));
    }
}

/// Whether a computed value is what its sources make it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Up to date.
    Current,
    /// A computed value behind it may have changed.
    Unverified,
    /// A source it read changed, or it was never worked out.
    Outdated,
    /// The last run panicked, and its readers know: the next read runs it again.
    Failed,
    /// Its closure runs now.
    Running,
}

/// One source a computed value read.
#[derive(Clone, Copy)]
struct SourceRead {
    source: SignalSlot,
    fields: FieldSet,
    /// Where the source's list of readers names this read.
    at: u32,
}

/// One computed value that read a source.
#[derive(Clone, Copy)]
struct ComputedReader {
    node: u32,
    /// Where the node's list of reads names the source.
    at: u32,
    fields: FieldSet,
}

/// The computed values that read one source.
#[derive(Default)]
struct Readers {
    list: SmallVec<[ComputedReader; 2]>,
    /// The run that read the source last, and where its list of reads names it: a second read
    /// of the run finds the first without a search.
    run: u64,
    place: u32,
}

struct Node {
    slot: SignalSlot,
    state: State,
    /// Whether its readers last saw it fail: they are told of the next value whatever it is.
    shows_failure: bool,
    /// Whether [`ComputedValues::listed`] names it.
    listed: bool,
    reads: SmallVec<[SourceRead; 4]>,
    compute: Compute,
}

/// What a computed value's run read, in order.
type ReadList = SmallVec<[(SignalSlot, FieldSet); 8]>;

/// The computed values of one graph and the edges between sources.
#[derive(Default)]
pub(super) struct ComputedValues {
    nodes: FxHashMap<u32, Node>,
    readers: FxHashMap<u32, Readers>,
    /// Values an element reads that a write left behind, for the next fan-out.
    listed: Vec<u32>,
    /// The number of sources released: what was found by its place before one may have moved.
    releases: u64,
    /// The number of runs started.
    runs: u64,
}

/// What a change of a source left to the next fan-out.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingCompute {
    /// No element reads what depends on the source.
    Nothing,
    /// A computed value waits. `fresh`: none did before.
    Pending { fresh: bool },
}

/// How far the reads of a value are verified.
#[derive(Default)]
struct Progress {
    read: usize,
    /// [`ComputedValues::releases`] when `read` was counted.
    releases: u64,
}

/// What stands between a value and being current.
enum Step {
    Current,
    Running,
    /// Bring this computed value up to date, then ask again from the next read on.
    Verify(u32),
    Run,
}

impl ComputedValues {
    fn insert(&mut self, slot: SignalSlot, compute: Compute, ledger: &mut Ledger) {
        ledger.set_computed_not_current(slot.index(), true);
        self.nodes.insert(
            slot.index(),
            Node {
                slot,
                state: State::Outdated,
                shows_failure: false,
                listed: false,
                reads: SmallVec::new(),
                compute,
            },
        );
    }

    /// Whether the slot at `index` holds a computed value that is not current.
    #[inline]
    pub(super) fn is_behind(&self, index: u32) -> bool {
        !self.nodes.is_empty()
            && self
                .nodes
                .get(&index)
                .is_some_and(|node| node.state != State::Current)
    }

    /// `fields` of the source at `index` changed: marks every computed value behind it, and lists
    /// those an element reads. A value that is behind already stops the walk, since what reads it
    /// was marked with it.
    pub(super) fn source_changed(
        &mut self,
        index: u32,
        fields: FieldSet,
        ledger: &mut Ledger,
    ) -> PendingCompute {
        let listed_before = self.listed.len();
        let mut behind: SmallVec<[u32; 8]> = SmallVec::new();
        self.mark_readers(index, Some(fields), &mut behind, ledger);
        while let Some(node) = behind.pop() {
            self.mark_readers(node, None, &mut behind, ledger);
        }
        if self.listed.len() == listed_before {
            PendingCompute::Nothing
        } else {
            PendingCompute::Pending {
                fresh: listed_before == 0,
            }
        }
    }

    /// Marks the computed values that read the source at `index`: outdated where `changed` meets
    /// what each read, unverified with no `changed`. Those that were current join `behind`.
    fn mark_readers(
        &mut self,
        index: u32,
        changed: Option<FieldSet>,
        behind: &mut SmallVec<[u32; 8]>,
        ledger: &mut Ledger,
    ) {
        let Self {
            nodes,
            readers,
            listed,
            ..
        } = self;
        let Some(readers) = readers.get(&index) else {
            return;
        };
        let state = match changed {
            Some(_) => State::Outdated,
            None => State::Unverified,
        };
        for reader in &readers.list {
            if changed.is_some_and(|changed| !reader.fields.intersects(changed)) {
                continue;
            }
            let Some(node) = nodes.get_mut(&reader.node) else {
                continue;
            };
            match node.state {
                State::Current | State::Failed => {
                    // A value that failed has nothing to fall back on, so it runs whatever
                    // changed.
                    node.state = if node.state == State::Failed {
                        State::Outdated
                    } else {
                        state
                    };
                    ledger.set_computed_not_current(reader.node, true);
                    behind.push(reader.node);
                    if !node.listed && ledger.readers(reader.node) > 0 {
                        node.listed = true;
                        ledger.set_computed_pending_wake(reader.node, true);
                        listed.push(reader.node);
                    }
                }
                State::Unverified => node.state = state,
                State::Outdated | State::Running => {}
            }
        }
    }

    /// The next listed value that an element still reads and that is behind.
    fn take_listed(&mut self, ledger: &mut Ledger) -> Option<u32> {
        while let Some(index) = self.listed.pop() {
            let Some(node) = self.nodes.get_mut(&index) else {
                continue;
            };
            node.listed = false;
            ledger.set_computed_pending_wake(index, false);
            if matches!(node.state, State::Unverified | State::Outdated)
                && ledger.readers(index) > 0
            {
                return Some(index);
            }
        }
        None
    }

    /// What the value at `index` needs next; `from` is the read to look at first, moved past the
    /// one returned. A value whose reads are all current becomes current.
    fn next_step(&mut self, index: u32, from: &mut Progress, ledger: &mut Ledger) -> Step {
        let Some(node) = self.nodes.get(&index) else {
            return Step::Current;
        };
        match node.state {
            State::Current => return Step::Current,
            State::Running => return Step::Running,
            State::Outdated | State::Failed => return Step::Run,
            State::Unverified => {}
        }
        if from.releases != self.releases {
            // A source left, and the reads behind it moved.
            *from = Progress {
                read: 0,
                releases: self.releases,
            };
        }
        while let Some(read) = node.reads.get(from.read) {
            from.read += 1;
            if self.is_behind(read.source.index()) {
                return Step::Verify(read.source.index());
            }
        }
        if let Some(node) = self.nodes.get_mut(&index) {
            node.state = State::Current;
            ledger.set_computed_not_current(index, false);
            ledger.set_computed_pending_wake(index, false);
        }
        Step::Current
    }

    fn set_outdated(&mut self, index: u32) {
        if let Some(node) = self.nodes.get_mut(&index)
            && node.state == State::Unverified
        {
            node.state = State::Outdated;
        }
    }

    /// The run numbered `run` read `fields` of `source`.
    fn note_read(&mut self, run: u64, source: SignalSlot, fields: FieldSet, reads: &mut ReadList) {
        let readers = self.readers.entry(source.index()).or_default();
        if readers.run == run {
            reads[readers.place as usize].1 |= fields;
            return;
        }
        readers.run = run;
        readers.place =
            u32::try_from(reads.len()).expect("BUG: a run reads fewer than u32::MAX sources");
        reads.push((source, fields));
    }

    /// Names each source of `reads` once: a value that was worked out inside the run took the
    /// marks that hold a second read to the first. `keep`: the run did not finish, so what the
    /// last one read stays ahead of them.
    fn join_reads(&mut self, index: u32, reads: &mut ReadList, keep: bool) {
        self.runs += 1;
        let run = self.runs;
        let mut joined = ReadList::new();
        if keep && let Some(node) = self.nodes.get(&index) {
            let held: ReadList = node.reads.iter().map(|r| (r.source, r.fields)).collect();
            for (source, fields) in held {
                self.note_read(run, source, fields, &mut joined);
            }
        }
        for &(source, fields) in reads.iter() {
            self.note_read(run, source, fields, &mut joined);
        }
        *reads = joined;
    }

    /// Makes `reads`, each source once, what the value at `index` depends on.
    fn set_reads(&mut self, index: u32, reads: &ReadList, ledger: &mut Ledger) {
        let Some(node) = self.nodes.get(&index) else {
            return;
        };
        let same = node
            .reads
            .iter()
            .zip(reads)
            .take_while(|(held, read)| (held.source, held.fields) == **read)
            .count();
        while self.nodes.get(&index).is_some_and(|n| n.reads.len() > same) {
            self.drop_last_read(index, ledger);
        }
        for &(source, fields) in &reads[same..] {
            let Some(node) = self.nodes.get_mut(&index) else {
                return;
            };
            let list = &mut self.readers.entry(source.index()).or_default().list;
            if list.is_empty() {
                ledger.set_has_computed_readers(source.index(), true);
            }
            let place = |len: usize| {
                u32::try_from(len).expect("BUG: a graph holds fewer than u32::MAX reads")
            };
            let (in_reads, in_readers) = (place(node.reads.len()), place(list.len()));
            node.reads.push(SourceRead {
                source,
                fields,
                at: in_readers,
            });
            list.push(ComputedReader {
                node: index,
                at: in_reads,
                fields,
            });
        }
    }

    /// Takes the last read of the value at `index` off its source's list, O(1).
    fn drop_last_read(&mut self, index: u32, ledger: &mut Ledger) {
        let Some(read) = self.nodes.get_mut(&index).and_then(|n| n.reads.pop()) else {
            return;
        };
        let Some(readers) = self.readers.get_mut(&read.source.index()) else {
            return;
        };
        readers.list.swap_remove(read.at as usize);
        if let Some(moved) = readers.list.get(read.at as usize).copied()
            && let Some(node) = self.nodes.get_mut(&moved.node)
        {
            node.reads[moved.at as usize].at = read.at;
        }
        if self
            .readers
            .get(&read.source.index())
            .is_some_and(|readers| readers.list.is_empty())
        {
            self.readers.remove(&read.source.index());
            ledger.set_has_computed_readers(read.source.index(), false);
        }
    }

    /// The source at `index` was released. The computed values that read it forget it and stay as
    /// they are, as its elements do; a computed value gives its closure back, for the caller to
    /// drop outside the graph's borrow.
    pub(super) fn release(&mut self, index: u32, ledger: &mut Ledger) -> Option<Compute> {
        self.releases += 1;
        if let Some(readers) = self.readers.remove(&index) {
            for reader in readers.list {
                self.forget_read(reader);
            }
        }
        while self
            .nodes
            .get(&index)
            .is_some_and(|node| !node.reads.is_empty())
        {
            self.drop_last_read(index, ledger);
        }
        self.nodes.remove(&index).map(|node| node.compute)
    }

    /// Takes a read of a released source out of its computed value.
    fn forget_read(&mut self, reader: ComputedReader) {
        let Some(node) = self.nodes.get_mut(&reader.node) else {
            return;
        };
        let at = reader.at as usize;
        node.reads.swap_remove(at);
        if let Some(moved) = node.reads.get(at).copied()
            && let Some(readers) = self.readers.get_mut(&moved.source.index())
        {
            readers.list[moved.at as usize].at = reader.at;
        }
    }

    pub(super) fn release_room(&mut self) {
        self.nodes.shrink_to_fit();
        self.readers.shrink_to_fit();
        self.listed.shrink_to_fit();
    }
}

/// What the closure of a computed value reads through: `count.get(scope)`.
///
/// Each source read through it is one the value depends on, until its next run. It writes
/// nothing, and a write or a creation through a captured handle while the closure runs is
/// [`SignalError::WrittenDuringCompute`] or [`SignalError::CreatedDuringCompute`].
pub struct ComputeScope<'a> {
    run: RunReads<'a>,
}

impl ReadScope for ComputeScope<'_> {
    fn scope(&self) -> ScopeRef<'_> {
        ScopeRef::new(self.run.graph, Some(&self.run))
    }
}

impl fmt::Debug for ComputeScope<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComputeScope").finish_non_exhaustive()
    }
}

/// The sink of one run of a computed value's closure.
struct RunReads<'a> {
    graph: &'a Reactive,
    run: u64,
    reads: RefCell<ReadList>,
}

const INLINE_READ_DEDUP: usize = 8;

impl ReaderSink for RunReads<'_> {
    fn subscribe(&self, slot: SignalSlot, fields: FieldSet) {
        {
            let inner = self.graph.inner.borrow();
            if self.graph.check(&inner, slot).is_err() {
                return;
            }
        }
        let mut reads = self.reads.borrow_mut();
        if reads.len() < INLINE_READ_DEDUP {
            if let Some((_, existing)) = reads.iter_mut().find(|(s, _)| *s == slot) {
                *existing |= fields;
            } else {
                reads.push((slot, fields));
            }
            return;
        }
        let mut inner = self.graph.inner.borrow_mut();
        if reads.len() == INLINE_READ_DEDUP {
            if let Some((_, existing)) = reads.iter_mut().find(|(s, _)| *s == slot) {
                *existing |= fields;
                return;
            }
            for (idx, &(prev_slot, _)) in reads.iter().enumerate() {
                let entry = inner.computed.readers.entry(prev_slot.index()).or_default();
                entry.run = self.run;
                entry.place = u32::try_from(idx).expect("BUG: inline read index fits in u32");
            }
        }
        inner.computed.note_read(self.run, slot, fields, &mut reads);
    }
}

impl Reactive {
    /// Create a value the graph works out from what `compute` reads, and works out again only
    /// when one of those changed. Its readers are woken when the result differs from the last
    /// one by `PartialEq`. It lives as long as the graph; widget-level values belong to their
    /// element: use [`Reactive::computed_owned_by`], or `ctx.computed(..)` from `create_state`.
    ///
    /// `compute` runs at the first read, not here, and never while nobody reads the value.
    ///
    /// # Errors
    ///
    /// As [`Reactive::try_signal`].
    pub fn try_computed<T: PartialEq + 'static>(
        &self,
        compute: impl Fn(&ComputeScope<'_>) -> T + 'static,
    ) -> Result<ReadSignal<T>, SignalError> {
        self.alloc_computed(None, compute)
    }

    /// [`Reactive::try_computed`], panicking on refusal.
    ///
    /// # Panics
    ///
    /// As [`Reactive::signal`].
    #[must_use]
    pub fn computed<T: PartialEq + 'static>(
        &self,
        compute: impl Fn(&ComputeScope<'_>) -> T + 'static,
    ) -> ReadSignal<T> {
        match self.alloc_computed(None, compute) {
            Ok(value) => value,
            Err(error) => {
                panic!("Reactive::computed: {error} (use try_computed for a fallible creation)")
            }
        }
    }

    /// [`Reactive::try_computed`], released when `owner` unmounts.
    ///
    /// # Errors
    ///
    /// As [`Reactive::try_signal_owned_by`].
    pub fn try_computed_owned_by<T: PartialEq + 'static>(
        &self,
        owner: ElementId,
        compute: impl Fn(&ComputeScope<'_>) -> T + 'static,
    ) -> Result<ReadSignal<T>, SignalError> {
        self.alloc_computed(Some(owner), compute)
    }

    /// [`Reactive::try_computed_owned_by`], panicking on refusal.
    ///
    /// # Panics
    ///
    /// As [`Reactive::signal_owned_by`].
    #[must_use]
    pub fn computed_owned_by<T: PartialEq + 'static>(
        &self,
        owner: ElementId,
        compute: impl Fn(&ComputeScope<'_>) -> T + 'static,
    ) -> ReadSignal<T> {
        match self.alloc_computed(Some(owner), compute) {
            Ok(value) => value,
            Err(error) => panic!(
                "Reactive::computed_owned_by: {error} (use try_computed_owned_by for a fallible creation)"
            ),
        }
    }

    fn alloc_computed<T: PartialEq + 'static>(
        &self,
        owner: Option<ElementId>,
        compute: impl Fn(&ComputeScope<'_>) -> T + 'static,
    ) -> Result<ReadSignal<T>, SignalError> {
        // The slot holds `()` until the first run: no typed handle reads it before.
        let slot = match self.alloc((), owner) {
            Ok(slot) => slot,
            Err((error, ())) => return Err(self.refuse((error, compute))),
        };
        let run: Compute = Rc::new(TypedCompute {
            compute,
            _marker: std::marker::PhantomData,
        });
        {
            let mut inner = self.inner.borrow_mut();
            let inner = &mut *inner;
            inner.computed.insert(slot, run, &mut inner.ledger);
        }
        Ok(Signal::<T>::from_slot(slot).into())
    }

    /// Brings the computed value at `index` up to date, if the slot holds one.
    ///
    /// # Errors
    ///
    /// [`SignalError::Reentrant`] when its own closure is what asks.
    pub(super) fn bring_up_to_date(&self, index: u32) -> Result<(), SignalError> {
        // One level for each link of a chain of computed values, whose length is the application's.
        ensure_stack(|| self.verify_or_run(index))
    }

    fn verify_or_run(&self, index: u32) -> Result<(), SignalError> {
        let mut from = Progress::default();
        loop {
            let step = {
                let mut inner = self.inner.borrow_mut();
                let inner = &mut *inner;
                inner
                    .computed
                    .next_step(index, &mut from, &mut inner.ledger)
            };
            match step {
                Step::Current => return Ok(()),
                Step::Running => return Err(SignalError::Reentrant { index }),
                Step::Run => {
                    self.run_compute(index);
                    return Ok(());
                }
                Step::Verify(source) => {
                    // A source that cannot be brought up to date fails again under the closure
                    // that reads it, which is where its panic belongs.
                    let verified = catch(|| self.bring_up_to_date(source));
                    if !matches!(verified, Ok(Ok(()))) {
                        self.inner.borrow_mut().computed.set_outdated(index);
                    }
                    if let Err(caught) = verified {
                        discard_payload(caught.into_payload());
                    }
                }
            }
        }
    }

    /// Runs the closure of the computed value at `index` and takes its result: what it read
    /// becomes what it depends on, and a changed value marks its readers. A run that panics
    /// leaves the old value and marks the readers once, so that each meets the panic in its own
    /// build or run; a later change of a source runs it again.
    fn run_compute(&self, index: u32) {
        let (slot, compute, held, was_told, run, releases) = {
            let mut inner = self.inner.borrow_mut();
            let Some(held) = inner.ledger.value(index).cloned() else {
                return;
            };
            inner.computed.runs += 1;
            let run = inner.computed.runs;
            let releases = inner.computed.releases;
            let Some(node) = inner.computed.nodes.get_mut(&index) else {
                return;
            };
            let was_told = node.state == State::Failed;
            node.state = State::Running;
            (
                node.slot,
                Rc::clone(&node.compute),
                held,
                was_told,
                run,
                releases,
            )
        };
        let scope = ComputeScope {
            run: RunReads {
                graph: self,
                run,
                reads: RefCell::default(),
            },
        };
        let mut first = FirstPanic::new();
        let _computing = self.enter_compute(slot);
        compute.run_and_commit(
            self, index, slot, &scope, held, was_told, run, releases, &mut first,
        );
        first.contain(|| drop(compute));
        if first.is_held()
            && self
                .inner
                .borrow()
                .computed
                .nodes
                .get(&index)
                .is_some_and(|node| node.state == State::Current)
        {
            // The value committed cleanly and only a destructor panicked afterwards, so nobody
            // meets this panic again once it is let go of.
            drop(catch(|| {
                tracing::error!(
                    target: "flui.signals",
                    slot = index,
                    "the destructor of what a computed value replaced panicked"
                );
            }));
        }
        raise_held(first);
    }

    /// Brings every computed value an element reads up to date, so that the fan-out that follows
    /// wakes the readers of those that changed and nobody else.
    pub(super) fn settle_computed(&self) {
        loop {
            let next = {
                let mut inner = self.inner.borrow_mut();
                let inner = &mut *inner;
                inner.computed.take_listed(&mut inner.ledger)
            };
            let Some(index) = next else {
                return;
            };
            if let Err(caught) = catch(|| self.bring_up_to_date(index)) {
                // A value that failed raises this again in each build or run that reads it, and a
                // destructor's panic was reported where it was caught.
                discard_payload(caught.into_payload());
            }
        }
    }

    /// Opens the window in which writes and creations are refused, until the guard drops.
    fn enter_compute(&self, slot: SignalSlot) -> Computing {
        let inner = self.inner.borrow();
        let running = inner.build_in_progress.as_ref().map_or_else(
            || Rc::clone(&inner.computing),
            |shared| Rc::clone(&shared.computing),
        );
        Computing {
            outer: running.replace(Some(slot)),
            running,
            _phase: inner.phase.enter(),
        }
    }
}

/// A computed value's closure is running.
struct Computing {
    running: Rc<Cell<Option<SignalSlot>>>,
    outer: Option<SignalSlot>,
    _phase: BuildPhaseGuard,
}

impl Drop for Computing {
    fn drop(&mut self) {
        self.running.set(self.outer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Writer;
    use crate::reactive::SignalWriteExt;
    use crate::reactive::writer::Opening;

    #[test]
    fn computed_recomputation_reuses_value_cell_in_place_after_initial_run() {
        let graph = Reactive::new();
        let writer = Writer::new(graph.clone(), Opening::of(&((|| ()) as fn())));
        let a = graph.signal(10_i64);
        let b = graph.signal(20_i64);
        let sum = graph.computed(move |s| a.get(s) + b.get(s) + a.get(s));

        assert_eq!(sum.peek(&graph, |v| *v), Ok(40));
        let index = sum.slot().index();
        let first_cell_ptr = Rc::as_ptr(
            graph
                .inner
                .borrow()
                .ledger
                .value(index)
                .expect("computed value cell allocated on first read"),
        );

        for step in 1..=32_i64 {
            a.set(&writer, 10 + step).expect("signal set succeeds");
            assert_eq!(sum.peek(&graph, |v| *v), Ok(2 * (10 + step) + 20));
            let current_cell_ptr = Rc::as_ptr(
                graph
                    .inner
                    .borrow()
                    .ledger
                    .value(index)
                    .expect("computed value cell stays allocated"),
            );
            assert_eq!(
                current_cell_ptr, first_cell_ptr,
                "steady-state recomputation must overwrite T in place without reallocating Rc<RefCell<T>>"
            );
        }
    }
}
