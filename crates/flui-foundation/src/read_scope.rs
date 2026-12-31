//! The read side of the reactive graph (ADR-0085 §2).
//!
//! The graph itself (the slot arena, the reader registry, writes and the
//! build-time guard) lives in `flui-view`. This module holds only what a
//! *reader* has to name, so a crate at or above foundation can take a
//! [`Signal<T>`] and read it through any context that implements
//! [`ReadScope`], without depending on the crate that owns the graph:
//!
//! - [`SignalSlot`], [`Signal<T>`] and [`SignalSender<T>`]: `Copy` handles;
//! - [`SignalError`]: why an operation on a handle was refused;
//! - [`ReadGraph`]: the read-only, object-safe face of a graph;
//! - [`FieldSet`] and [`FieldMask<D>`]: the fields a read names;
//! - [`ReaderSink`]: where a read records its subscriber, bound to one reader
//!   by whoever minted it;
//! - [`ReadScope`] and [`ScopeRef`]: what a context hands a read.
//!
//! # What this module may not name
//!
//! Nothing here writes a slot, creates one, releases one or drives a build.
//! [`ReadGraph`] has no such method, and [`ScopeRef`] exposes neither its graph
//! nor its sink, so a scope can be passed to a read and nothing else. A
//! subscription is recorded only through a [`ReaderSink`], and the sinks that
//! subscribe a real reader are private to the crate that owns the graph: a
//! scope built outside it can read, but cannot subscribe anyone.
//!
//! The only build-phase vocabulary is two [`SignalError`] variants carrying
//! the [`ElementId`] foundation already defines. Reader identities (elements,
//! render objects) stay in the graph's crate.
//!
//! # Handles of the wrong type
//!
//! [`Signal::from_slot`] and [`SignalSlot::new`] are public only because the
//! graph's crate needs them across the crate boundary. A handle forged with
//! the wrong `T` is refused with [`SignalError::TypeMismatch`], never read as
//! another type and never a `BUG:` panic.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;

use crate::ElementId;
use crate::panic::{CaughtPanic, FirstPanic, catch};

mod fields;
pub use fields::{FieldMask, FieldSet};

mod observable;
pub use observable::{FieldOf, Fields, Observable};

mod model;
pub use model::{Field, Model, ModelSender, ReadSignal};

// ============================================================================
// Slot and errors
// ============================================================================

/// Graph id, index and generation of a slot in a reactive graph. `Copy` and
/// `'static`; every operation re-checks all three, so a stale or foreign
/// handle is an error, never a read of another value.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SignalSlot {
    graph: u32,
    index: u32,
    generation: u32,
}

impl SignalSlot {
    /// The graph id no graph is given: graph ids are minted from 1, so no
    /// live graph accepts a slot that names it.
    pub const NO_GRAPH: u32 = 0;

    /// A slot handle. Minted by the graph that owns the arena; a handle built
    /// any other way is checked like every handle and refused unless it names
    /// a live slot of the graph it is used against.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(graph: u32, index: u32, generation: u32) -> Self {
        Self {
            graph,
            index,
            generation,
        }
    }

    /// The id of the graph that minted this slot. Graph ids come from a
    /// process-wide monotonic counter, so a UI runtime uses this to route a
    /// cross-thread write to the one graph that can accept it (ADR-0085 §1),
    /// and to refuse a slot none of its graphs minted.
    #[must_use]
    pub const fn graph(self) -> u32 {
        self.graph
    }

    /// The arena index of the slot.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }

    /// The generation of the arena entry this handle was minted for.
    #[must_use]
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

/// Why a signal operation could not be carried out.
///
/// `Display` and `Error` are written by hand: foundation takes no `thiserror`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignalError {
    /// The presentation owning the graph has permanently withdrawn it.
    OwnerClosed,
    /// The slot was released (its owning element unmounted) and possibly
    /// reused; the handle's generation no longer matches.
    Released {
        /// Arena index of the stale handle.
        index: u32,
        /// Generation the stale handle carries.
        generation: u32,
    },
    /// The handle was minted by another graph.
    ForeignGraph {
        /// Arena index of the handle.
        index: u32,
        /// The graph that minted it.
        graph: u32,
        /// The graph the operation ran against.
        this: u32,
    },
    /// The slot holds a value of another type than the handle names: the
    /// handle was built with [`Signal::from_slot`] over a slot minted for a
    /// different `T`.
    TypeMismatch {
        /// Arena index of the slot.
        index: u32,
        /// The type the handle names.
        expected: &'static str,
    },
    /// A write was attempted while an element was building (ADR-0074 §5.2):
    /// it would re-mark readers of the frame that is still building.
    WrittenDuringBuild {
        /// The element whose build was running.
        element: ElementId,
    },
    /// A slot was created while an element was building: one slot per
    /// rebuild is a leak. Create in `StatefulView::create_state` and hold the handle.
    CreatedDuringBuild {
        /// The element whose build was running.
        element: ElementId,
    },
    /// The slot is being read or written by an enclosing closure on this
    /// same slot (`a.with(.., |_| a.set(..))`); its value is out on loan.
    Reentrant {
        /// Arena index of the slot.
        index: u32,
    },
}

impl fmt::Display for SignalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OwnerClosed => f.write_str("signal owner is closed"),
            Self::Released { index, generation } => {
                write!(
                    f,
                    "signal slot {index} generation {generation} was released"
                )
            }
            Self::ForeignGraph { index, graph, this } => write!(
                f,
                "signal slot {index} belongs to graph {graph}, not to this one ({this})"
            ),
            Self::TypeMismatch { index, expected } => write!(
                f,
                "signal slot {index} holds a value of another type than {expected}"
            ),
            Self::WrittenDuringBuild { element } => {
                write!(f, "signal written during the build of {element:?}")
            }
            Self::CreatedDuringBuild { element } => {
                write!(f, "signal created during the build of {element:?}")
            }
            Self::Reentrant { index } => write!(
                f,
                "signal slot {index} accessed re-entrantly from its own read/write closure"
            ),
        }
    }
}

impl std::error::Error for SignalError {}

// ============================================================================
// Graph face, sink, scope
// ============================================================================

/// The read-only, object-safe face of a reactive graph: pure reads, with no
/// subscribe, write, create or release method, and no way back to the
/// concrete graph type. A `&dyn ReadGraph` is therefore not a path to a write.
pub trait ReadGraph {
    /// This graph's id, as carried by every slot it mints.
    fn graph_id(&self) -> u32;

    /// Lend `slot`'s value to `read` for the duration of the call.
    ///
    /// On `Ok`, `read` was called exactly once with the slot's value. An
    /// implementation that breaks this is refused by the typed reads as
    /// [`SignalError::Released`], never trusted.
    ///
    /// # Errors
    ///
    /// [`SignalError::ForeignGraph`], [`SignalError::Released`],
    /// [`SignalError::Reentrant`] or [`SignalError::OwnerClosed`]; `read` is
    /// not called then.
    fn read_erased(
        &self,
        slot: SignalSlot,
        read: &mut dyn FnMut(&dyn Any),
    ) -> Result<(), SignalError>;
}

/// Where a read records its subscriber.
///
/// A sink is bound to one reader by whoever minted it, so the read names the
/// slot and its fields and nothing else: it cannot subscribe an arbitrary reader. The sinks
/// of a real graph are private to the crate that owns it.
pub trait ReaderSink {
    /// Record that the sink's reader read `fields` of `slot`. A stale or foreign
    /// slot is ignored.
    fn subscribe(&self, slot: SignalSlot, fields: FieldSet);
}

/// What a [`ReadScope`] hands a read: the graph to resolve against and the
/// sink to subscribe through, if any. Opaque on purpose: a holder can pass it
/// to a signal read, but cannot pull the graph or the sink back out of it.
#[derive(Clone, Copy)]
pub struct ScopeRef<'a> {
    graph: &'a dyn ReadGraph,
    sink: Option<&'a dyn ReaderSink>,
}

impl<'a> ScopeRef<'a> {
    /// Reads resolve against `graph`; each slot read is passed to `sink`
    /// (`None`: a read that subscribes nobody, such as a lifecycle hook
    /// outside `build`).
    #[must_use]
    pub fn new(graph: &'a dyn ReadGraph, sink: Option<&'a dyn ReaderSink>) -> Self {
        Self { graph, sink }
    }
}

impl fmt::Debug for ScopeRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopeRef")
            .field("graph", &self.graph.graph_id())
            .field("subscribes", &self.sink.is_some())
            .finish()
    }
}

/// A context a signal can be read through (ADR-0085 §2).
///
/// `flui-view`'s `BuildContext` has it as a supertrait, so `count.get(ctx)`
/// with `ctx: &dyn BuildContext` keeps its spelling. Read-only by
/// construction: the one thing it yields is an opaque [`ScopeRef`], so it
/// cannot hand out a writable graph, write, or create a slot.
pub trait ReadScope {
    /// The graph and sink for reads made through this context.
    fn scope(&self) -> ScopeRef<'_>;
}

/// A reference to a scope is a scope: `&&dyn BuildContext` (a context
/// captured by reference in a closure) reads like `&dyn BuildContext`, as
/// deref coercion allowed when reads took `&dyn BuildContext`.
impl<S: ReadScope + ?Sized> ReadScope for &S {
    fn scope(&self) -> ScopeRef<'_> {
        (**self).scope()
    }
}

/// A boxed scope is a scope, for the same reason as `&S`.
impl<S: ReadScope + ?Sized> ReadScope for Box<S> {
    fn scope(&self) -> ScopeRef<'_> {
        (**self).scope()
    }
}

// ============================================================================
// Signal handles
// ============================================================================

/// A `Copy` handle to a value in a reactive graph.
///
/// `!Send + !Sync`: a handle is only meaningful on the thread that owns its
/// graph, which is UI runtime-affine. Reading subscribes the scope's sink; writing
/// and creating go through the graph's owner (`flui-view`). Use
/// [`Signal::detach`] to carry the handle across threads.
pub struct Signal<T: 'static> {
    slot: SignalSlot,
    _t: PhantomData<fn() -> T>,
    /// Runtime-affine, like the graph itself.
    _local: PhantomData<*const ()>,
}

impl<T: 'static> Clone for Signal<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: 'static> Copy for Signal<T> {}

impl<T: 'static> PartialEq for Signal<T> {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot
    }
}
impl<T: 'static> Eq for Signal<T> {}

impl<T: 'static> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signal").field("slot", &self.slot).finish()
    }
}

/// How a read reaches what it lends from a slot's erased value, and which fields it records
/// once its closure returned or unwound.
struct Lens<'a, T: 'static> {
    get: fn(&dyn Any) -> Option<&T>,
    fields: &'a Cell<FieldSet>,
    /// The type a value `get` finds nothing in was expected to be, which the read names in
    /// [`SignalError::TypeMismatch`]: `T` for a whole value, the model for a field (ADR-0085 §2,
    /// ADR-0549 §2).
    expected: fn() -> &'static str,
}

impl<'a, T: 'static> Lens<'a, T> {
    /// The whole value of a slot that holds a `T`, recording `fields`.
    fn whole(fields: &'a Cell<FieldSet>) -> Self {
        Self::erased(observable::Whole::<T>::PROJECTION, fields)
    }

    /// What `projection` reaches, recording `fields`.
    fn erased(projection: &observable::Projection<T>, fields: &'a Cell<FieldSet>) -> Self {
        Self {
            get: projection.get,
            fields,
            expected: projection.expected,
        }
    }
}

/// Lend `slot` to a typed closure through an erased graph.
///
/// The downcast is checked: a slot holding another type is
/// [`SignalError::TypeMismatch`]. A graph that returns `Ok` without calling
/// the reader breaks [`ReadGraph::read_erased`]'s contract and is refused as
/// [`SignalError::Released`]; a second call of the reader does nothing.
fn read_typed<T: 'static, R>(
    lens: Lens<'_, T>,
    graph: &dyn ReadGraph,
    sink: Option<&dyn ReaderSink>,
    slot: SignalSlot,
    mut f: impl FnMut(&T) -> R,
) -> Result<R, SignalError> {
    let (read, graph_result, mut failure) =
        invoke_reader(graph, slot, lens.get, lens.expected, &mut f);
    // The reader stays outside its contained invocation: consuming an owned
    // `FnOnce` there would destroy its captures while a reader panic still
    // unwinds. It is destroyed here on every path, its destructor's panic held
    // only when no reader or graph panic is (ADR-0281).
    failure.retire(f);
    let outcome = match (read, graph_result, failure.into_caught()) {
        (Some(Ok(Some(value))), Some(Ok(())), None) => Ok(value),
        (Some(Ok(Some(value))), Some(Ok(())), Some(disposal)) => {
            crate::panic::drop_contained(value);
            Err(disposal)
        }
        // The reader panicked: its panic is the one held.
        (Some(Ok(None)), _, Some(reader)) => Err(reader),
        (read, graph_result, held) => {
            let read_error = match read {
                Some(Ok(Some(value))) => {
                    crate::panic::drop_contained(value);
                    None
                }
                Some(Err(read_error)) => Some(read_error),
                Some(Ok(None)) | None => None,
            };
            if let Some(caught) = held {
                caught.raise();
            }
            return Err(match graph_result {
                Some(Err(graph_error)) => graph_error,
                _ => read_error.unwrap_or(SignalError::Released {
                    index: slot.index,
                    generation: slot.generation,
                }),
            });
        }
    };
    finish_subscription(outcome, sink, slot, lens.fields.get())
}

/// What the reader made of the lent value: `None` when the graph never called
/// it, `Some(Ok(None))` when it panicked, its value, or the type mismatch.
type ReaderInvocation<R> = Option<Result<Option<R>, SignalError>>;

/// Call the reader through `graph`: what it made of the value, the graph
/// read's own result (`None` when the read panicked), and the panic held,
/// the reader's ahead of the graph read's.
fn invoke_reader<T: 'static, R>(
    graph: &dyn ReadGraph,
    slot: SignalSlot,
    get: fn(&dyn Any) -> Option<&T>,
    expected: fn() -> &'static str,
    f: &mut impl FnMut(&T) -> R,
) -> (
    ReaderInvocation<R>,
    Option<Result<(), SignalError>>,
    FirstPanic,
) {
    let mut called = false;
    let mut out: ReaderInvocation<R> = None;
    let mut reader_failure = FirstPanic::new();
    let mut graph_failure = FirstPanic::new();
    let graph_result = graph_failure.contain(|| {
        graph.read_erased(slot, &mut |value: &dyn Any| {
            if std::mem::replace(&mut called, true) {
                return;
            }
            out = Some(match get(value) {
                Some(typed) => Ok(reader_failure.contain(|| f(typed))),
                None => Err(SignalError::TypeMismatch {
                    index: slot.index,
                    expected: expected(),
                }),
            });
            if reader_failure.is_held() {
                // The owning graph must observe reader failure before loan
                // finalization: otherwise a released opaque value can abort
                // while retiring over this hidden first failure. Keep the
                // authoritative payload in `reader_failure` and propagate an
                // inert, destructor-free unwind marker through the erased
                // callback.
                std::panic::resume_unwind(Box::new(()));
            }
        })
    });
    reader_failure.absorb(graph_failure);
    (out, graph_result, reader_failure)
}

/// Subscribe `sink` to `fields` of `slot` after a read, then hand back the read's value
/// or raise the first panic: the read's, or else the subscription's, after
/// the value is destroyed contained. A read that named no field subscribes nothing: no write
/// changes what it returned.
fn finish_subscription<R>(
    outcome: Result<R, CaughtPanic>,
    sink: Option<&dyn ReaderSink>,
    slot: SignalSlot,
    fields: FieldSet,
) -> Result<R, SignalError> {
    let sink = sink.filter(|_| !fields.is_empty());
    match outcome {
        Ok(value) => match sink.map(|sink| catch(|| sink.subscribe(slot, fields))) {
            None | Some(Ok(())) => Ok(value),
            Some(Err(subscription)) => {
                // `R` is arbitrary user-owned state: destroyed before the
                // subscription's panic resumes, without replacing it.
                crate::panic::drop_contained(value);
                subscription.raise()
            }
        },
        Err(read) => {
            // A subscription panic behind the read's is discarded.
            if let Some(sink) = sink {
                drop(catch(|| sink.subscribe(slot, fields)));
            }
            read.raise()
        }
    }
}

impl<T: 'static> Signal<T> {
    /// A typed handle over `slot`, for the graph that minted `slot` with a
    /// value of type `T`. A handle whose `T` disagrees with the slot is
    /// refused on every operation with [`SignalError::TypeMismatch`].
    #[doc(hidden)]
    #[must_use]
    pub const fn from_slot(slot: SignalSlot) -> Self {
        Self {
            slot,
            _t: PhantomData,
            _local: PhantomData,
        }
    }

    /// The arena slot behind this handle.
    #[must_use]
    pub const fn slot(self) -> SignalSlot {
        self.slot
    }

    /// The `Send + Sync` form of this handle, for a closure that will run on
    /// the owner thread later (`UiCommand::SignalWrite` in `flui-app`).
    #[must_use]
    pub const fn detach(self) -> SignalSender<T> {
        SignalSender {
            slot: self.slot,
            _t: PhantomData,
        }
    }

    /// Read through `ctx`; during `build` the building element becomes a
    /// reader. Once the graph and value type are validated, that subscription
    /// is recorded after the graph releases its read loan and before a panic
    /// from `f` resumes, so a recovered build can still be invalidated by a
    /// later write. A refused read subscribes nobody. The reader is accepted
    /// as [`FnMut`] even though it is invoked at most once: retaining it across
    /// the protected invocation lets its captures be destroyed outside the
    /// unwind of a panicking read, under containment (ADR-0281).
    ///
    /// # Errors
    ///
    /// [`SignalError::Released`] for a stale handle (its owning element
    /// unmounted: a sliver band evicted, a route popped),
    /// [`SignalError::ForeignGraph`] for another graph's handle,
    /// [`SignalError::TypeMismatch`] for a handle of the wrong `T`,
    /// [`SignalError::Reentrant`] from inside this slot's own closure,
    /// [`SignalError::OwnerClosed`] once the graph has closed with its window.
    pub fn try_with<S: ReadScope + ?Sized, R>(
        self,
        ctx: &S,
        f: impl FnMut(&T) -> R,
    ) -> Result<R, SignalError> {
        let scope = ctx.scope();
        let fields = Cell::new(FieldSet::ALL);
        read_typed(Lens::whole(&fields), scope.graph, scope.sink, self.slot, f)
    }

    /// [`Signal::try_with`], cloning the value.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn try_get<S: ReadScope + ?Sized>(self, ctx: &S) -> Result<T, SignalError>
    where
        T: Clone,
    {
        self.try_with(ctx, T::clone)
    }

    /// Borrowed read through `ctx`; during `build` the building element
    /// becomes a reader.
    ///
    /// # Panics
    ///
    /// On a stale handle (its owning element unmounted), a handle from
    /// another graph, a handle of the wrong `T`, a re-entrant read of this
    /// same slot, or a graph that has closed; see [`Signal::try_with`] for the
    /// non-panicking form.
    pub fn with<S: ReadScope + ?Sized, R>(self, ctx: &S, f: impl FnMut(&T) -> R) -> R {
        match self.try_with(ctx, f) {
            Ok(result) => result,
            Err(error) => panic!("Signal::with: {error} (use try_with for a fallible read)"),
        }
    }

    /// [`Signal::with`], cloning the value.
    ///
    /// # Panics
    ///
    /// As [`Signal::with`].
    #[must_use]
    pub fn get<S: ReadScope + ?Sized>(self, ctx: &S) -> T
    where
        T: Clone,
    {
        self.with(ctx, T::clone)
    }

    /// Read without subscribing anyone (callbacks, tests, UI runtime commands).
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn peek<R>(self, graph: &dyn ReadGraph, f: impl FnMut(&T) -> R) -> Result<R, SignalError> {
        let fields = Cell::new(FieldSet::ALL);
        read_typed(Lens::whole(&fields), graph, None, self.slot, f)
    }
}

/// The `Send + Sync` form of a [`Signal`] handle for crossing a thread
/// boundary: it carries only the slot, and can do nothing until it is
/// re-attached on the owner thread (inside a `UiCommand::SignalWrite`
/// closure, ADR-0074 §5.8), where [`SignalSender::attach`] hands back the
/// UI runtime-affine [`Signal`]. The UI runtime routes that command by
/// [`SignalSlot::graph`] of [`SignalSender::slot`] to the presentation whose
/// graph minted it (ADR-0085 §1).
pub struct SignalSender<T: 'static> {
    slot: SignalSlot,
    _t: PhantomData<fn() -> T>,
}

impl<T: 'static> Clone for SignalSender<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: 'static> Copy for SignalSender<T> {}

impl<T: 'static> fmt::Debug for SignalSender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignalSender")
            .field("slot", &self.slot)
            .finish()
    }
}

impl<T: 'static> SignalSender<T> {
    /// Re-attach on the owner thread. The handle is only meaningful against
    /// the graph that minted the original signal; any operation through
    /// another graph reports [`SignalError::ForeignGraph`].
    #[must_use]
    pub const fn attach(self) -> Signal<T> {
        Signal::from_slot(self.slot)
    }

    /// The arena slot behind this handle. Readable on any thread: a UI runtime
    /// routes the write this sender carries by its [`SignalSlot::graph`].
    #[must_use]
    pub const fn slot(self) -> SignalSlot {
        self.slot
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    /// A one-slot graph: slot index 0, generation 0, of graph `id`.
    struct OneSlot {
        id: u32,
        value: Box<dyn Any>,
    }

    impl OneSlot {
        fn new<T: 'static>(id: u32, value: T) -> Self {
            Self {
                id,
                value: Box::new(value),
            }
        }

        fn slot(&self) -> SignalSlot {
            SignalSlot::new(self.id, 0, 0)
        }
    }

    impl ReadGraph for OneSlot {
        fn graph_id(&self) -> u32 {
            self.id
        }

        fn read_erased(
            &self,
            slot: SignalSlot,
            read: &mut dyn FnMut(&dyn Any),
        ) -> Result<(), SignalError> {
            if slot.graph() != self.id {
                return Err(SignalError::ForeignGraph {
                    index: slot.index(),
                    graph: slot.graph(),
                    this: self.id,
                });
            }
            if slot.index() != 0 || slot.generation() != 0 {
                return Err(SignalError::Released {
                    index: slot.index(),
                    generation: slot.generation(),
                });
            }
            read(&*self.value);
            Ok(())
        }
    }

    struct PreReadPanickingGraph(u32);

    impl ReadGraph for PreReadPanickingGraph {
        fn graph_id(&self) -> u32 {
            self.0
        }

        fn read_erased(
            &self,
            _slot: SignalSlot,
            _read: &mut dyn FnMut(&dyn Any),
        ) -> Result<(), SignalError> {
            panic!("graph probe");
        }
    }

    #[derive(Default)]
    struct Recorder(RefCell<Vec<SignalSlot>>);

    impl ReaderSink for Recorder {
        fn subscribe(&self, slot: SignalSlot, _fields: FieldSet) {
            self.0.borrow_mut().push(slot);
        }
    }

    /// A context over a graph and an optional sink.
    struct Cx<'a> {
        graph: &'a dyn ReadGraph,
        sink: Option<&'a dyn ReaderSink>,
    }

    impl ReadScope for Cx<'_> {
        fn scope(&self) -> ScopeRef<'_> {
            ScopeRef::new(self.graph, self.sink)
        }
    }

    struct PanickingSink;

    impl ReaderSink for PanickingSink {
        fn subscribe(&self, _slot: SignalSlot, _fields: FieldSet) {
            panic!("subscription probe");
        }
    }

    struct DropBomb(&'static str);

    impl Drop for DropBomb {
        fn drop(&mut self) {
            panic!("{}", self.0);
        }
    }

    fn a_user_read_panic_keeps_priority_over_a_subscription_panic() {
        let graph = OneSlot::new(1, 7u32);
        let sink = PanickingSink;
        let ctx = Cx {
            graph: &graph,
            sink: Some(&sink),
        };
        let signal = Signal::<u32>::from_slot(graph.slot());

        let subscription_only = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            signal.with(&ctx, |value| *value)
        }));
        let payload = subscription_only.expect_err("the subscription panic must resume");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"subscription probe"));

        let dual_panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            signal.with(&ctx, |_| panic!("reader probe"));
        }));
        let payload = dual_panic.expect_err("the original read panic must resume");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"reader probe"),
            "a secondary subscription panic must not replace the user failure"
        );
    }

    fn reader_panic_keeps_priority_over_its_captures_destructor_panic() {
        let graph = OneSlot::new(1, 7u32);
        let sink = Recorder::default();
        let ctx = Cx {
            graph: &graph,
            sink: Some(&sink),
        };
        let signal = Signal::<u32>::from_slot(graph.slot());
        let captured = DropBomb("reader capture destructor probe");

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            signal.with(&ctx, move |_| {
                let _capture_stays_owned_by_the_reader = &captured;
                panic!("reader probe");
            });
        }));

        let payload = outcome.expect_err("the reader panic must resume");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"reader probe"),
            "the capture destructor panic must remain secondary"
        );
        assert_eq!(
            *sink.0.borrow(),
            [graph.slot()],
            "the valid read must still subscribe before its panic resumes"
        );
    }

    fn graph_panic_keeps_priority_over_the_unread_closures_destructor_panic() {
        let graph = PreReadPanickingGraph(1);
        let signal = Signal::<u32>::from_slot(SignalSlot::new(graph.graph_id(), 0, 0));
        let captured = DropBomb("unread closure destructor probe");

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = signal.peek(&graph, move |_| {
                let _ = &captured;
            });
        }));

        let payload = outcome.expect_err("the graph panic must resume");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"graph probe"),
            "the unread closure's destructor panic must remain secondary"
        );
    }

    /// Counts its drops, to see a value the read destroys instead of
    /// returning it.
    #[derive(Debug)]
    struct Tracked(Rc<Cell<u32>>);

    impl Drop for Tracked {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    /// Lends its slot's value, then refuses the read.
    struct ReadThenRefuse(OneSlot);

    impl ReadGraph for ReadThenRefuse {
        fn graph_id(&self) -> u32 {
            self.0.graph_id()
        }

        fn read_erased(
            &self,
            slot: SignalSlot,
            read: &mut dyn FnMut(&dyn Any),
        ) -> Result<(), SignalError> {
            self.0.read_erased(slot, read)?;
            Err(SignalError::Released {
                index: slot.index(),
                generation: slot.generation(),
            })
        }
    }

    fn a_disposal_panic_after_a_value_subscribes_and_destroys_the_value() {
        let graph = OneSlot::new(1, 7u32);
        let sink = Recorder::default();
        let ctx = Cx {
            graph: &graph,
            sink: Some(&sink),
        };
        let signal = Signal::<u32>::from_slot(graph.slot());
        let dropped = Rc::new(Cell::new(0));
        let tracked = Rc::clone(&dropped);
        let captured = DropBomb("reader capture destructor probe");

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            signal.with(&ctx, move |_| {
                let _capture_stays_owned_by_the_reader = &captured;
                Tracked(Rc::clone(&tracked))
            })
        }));

        let payload = outcome.expect_err("the disposal panic resumes");
        assert_eq!(
            payload.downcast_ref::<String>().map(String::as_str),
            Some("reader capture destructor probe")
        );
        assert_eq!(
            dropped.get(),
            1,
            "the value read is destroyed, not returned"
        );
        assert_eq!(
            *sink.0.borrow(),
            [graph.slot()],
            "the read still subscribes before the disposal panic resumes"
        );
    }

    fn a_refused_or_mistyped_read_destroys_its_value_and_subscribes_nobody() {
        let graph = ReadThenRefuse(OneSlot::new(1, 7u32));
        let sink = Recorder::default();
        let ctx = Cx {
            graph: &graph,
            sink: Some(&sink),
        };
        let dropped = Rc::new(Cell::new(0));
        let refused = Signal::<u32>::from_slot(graph.0.slot())
            .try_with(&ctx, |_| Tracked(Rc::clone(&dropped)));
        assert!(matches!(refused, Err(SignalError::Released { .. })));
        assert_eq!(dropped.get(), 1, "the value read is destroyed");

        let plain = OneSlot::new(1, 7u32);
        let ctx = Cx {
            graph: &plain,
            sink: Some(&sink),
        };
        let mistyped = Signal::<i64>::from_slot(plain.slot()).try_get(&ctx);
        assert!(matches!(mistyped, Err(SignalError::TypeMismatch { .. })));
        assert!(sink.0.borrow().is_empty(), "no refused read subscribes");
    }

    /// A model of one field, for a read through a field's projection.
    struct Count {
        value: u32,
    }

    impl Observable for Count {
        fn changed_fields(&self, _old: &Self) -> FieldMask<Self> {
            FieldMask::NONE
        }
    }

    const VALUE: &FieldOf<Count, u32> = &FieldOf::new(
        0,
        |count| &count.value,
        |count| &mut count.value,
        |any| any.downcast_ref::<Count>().map(|count| &count.value),
    );

    /// A read signal on a live slot of another type is refused as a mismatch of the type it
    /// reads through, `T` for a signal and the model for a field, as a signal is (ADR-0085 §2),
    /// and never as a stale handle.
    fn a_read_signal_of_another_type_names_the_type_it_expected() {
        let graph = OneSlot::new(1, 7_i64);
        let sink = Recorder::default();
        let ctx = Cx {
            graph: &graph,
            sink: Some(&sink),
        };
        let signal = ReadSignal::from(Signal::<u32>::from_slot(graph.slot())).try_get(&ctx);
        assert!(
            matches!(signal, Err(SignalError::TypeMismatch { index: 0, expected }) if expected == std::any::type_name::<u32>()),
            "{signal:?}"
        );
        let field =
            ReadSignal::from(Model::<Count>::from_slot(graph.slot()).field(VALUE)).try_get(&ctx);
        assert!(
            matches!(field, Err(SignalError::TypeMismatch { index: 0, expected }) if expected == std::any::type_name::<Count>()),
            "{field:?}"
        );
        assert!(sink.0.borrow().is_empty(), "no refused read subscribes");
    }

    fn a_foreign_or_stale_read_subscribes_nobody() {
        let graph = OneSlot::new(1, 7u32);
        let sink = Recorder::default();
        let ctx = Cx {
            graph: &graph,
            sink: Some(&sink),
        };
        let foreign = Signal::<u32>::from_slot(SignalSlot::new(2, 0, 0));
        let stale = Signal::<u32>::from_slot(SignalSlot::new(1, 0, 1));
        assert!(matches!(
            foreign.try_get(&ctx),
            Err(SignalError::ForeignGraph { .. })
        ));
        assert!(matches!(
            stale.try_get(&ctx),
            Err(SignalError::Released { .. })
        ));
        assert!(sink.0.borrow().is_empty());
    }

    /// Records whether the lent read returned to it, to see that a reader
    /// panic reaches the graph before the loan is finalized.
    struct LoanWitness {
        slot: OneSlot,
        finalized: Cell<bool>,
    }

    impl ReadGraph for LoanWitness {
        fn graph_id(&self) -> u32 {
            self.slot.graph_id()
        }

        fn read_erased(
            &self,
            slot: SignalSlot,
            read: &mut dyn FnMut(&dyn Any),
        ) -> Result<(), SignalError> {
            self.slot.read_erased(slot, read)?;
            self.finalized.set(true);
            Ok(())
        }
    }

    fn a_reader_panic_unwinds_through_the_graph_before_its_loan_is_finalized() {
        let graph = LoanWitness {
            slot: OneSlot::new(1, 7u32),
            finalized: Cell::new(false),
        };
        let signal = Signal::<u32>::from_slot(graph.slot.slot());

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = signal.peek(&graph, |_| -> u32 { panic!("reader probe") });
        }));

        let payload = outcome.expect_err("the reader panic resumes");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"reader probe"));
        assert!(
            !graph.finalized.get(),
            "the graph saw the reader fail instead of a finished read"
        );
        assert_eq!(signal.peek(&graph, |value| *value), Ok(7));
        assert!(graph.finalized.get(), "a finished read reaches the graph");
    }

    fn a_value_destroyed_after_a_failed_read_keeps_the_reads_outcome() {
        let graph = OneSlot::new(1, 7u32);
        let recorder = Recorder::default();
        let ctx = Cx {
            graph: &graph,
            sink: Some(&recorder),
        };
        let signal = Signal::<u32>::from_slot(graph.slot());
        let captured = DropBomb("reader capture destructor probe");
        let disposal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(signal.with(&ctx, move |_| {
                let _capture_stays_owned_by_the_reader = &captured;
                DropBomb("value destructor probe")
            }));
        }));
        let payload = disposal.expect_err("the disposal panic resumes");
        assert_eq!(
            payload.downcast_ref::<String>().map(String::as_str),
            Some("reader capture destructor probe"),
            "the value's destructor panic stays secondary to the disposal panic"
        );

        let refusing = ReadThenRefuse(OneSlot::new(1, 7u32));
        let ctx = Cx {
            graph: &refusing,
            sink: Some(&recorder),
        };
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Signal::<u32>::from_slot(refusing.0.slot())
                .try_with(&ctx, |_| DropBomb("value destructor probe"))
                .map(drop)
        }));
        assert!(
            matches!(refused, Ok(Err(SignalError::Released { .. }))),
            "the refusal is returned over the value's destructor panic"
        );

        let sink = PanickingSink;
        let ctx = Cx {
            graph: &graph,
            sink: Some(&sink),
        };
        let subscription = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(signal.with(&ctx, |_| DropBomb("value destructor probe")));
        }));
        let payload = subscription.expect_err("the subscription panic resumes");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"subscription probe"),
            "the value's destructor panic stays secondary to the subscription panic"
        );
    }

    #[test]
    fn read_scope_failure_priority() {
        crate::test_cases::run_cases(&[
            (
                "a user read panic keeps priority over a subscription panic",
                a_user_read_panic_keeps_priority_over_a_subscription_panic,
            ),
            (
                "reader panic keeps priority over its captures destructor panic",
                reader_panic_keeps_priority_over_its_captures_destructor_panic,
            ),
            (
                "graph panic keeps priority over the unread closures destructor panic",
                graph_panic_keeps_priority_over_the_unread_closures_destructor_panic,
            ),
            (
                "a disposal panic after a value",
                a_disposal_panic_after_a_value_subscribes_and_destroys_the_value,
            ),
            (
                "a refused or mistyped read",
                a_refused_or_mistyped_read_destroys_its_value_and_subscribes_nobody,
            ),
            (
                "a foreign or stale read subscribes nobody",
                a_foreign_or_stale_read_subscribes_nobody,
            ),
            (
                "a read signal of another type names the type it expected",
                a_read_signal_of_another_type_names_the_type_it_expected,
            ),
            (
                "a reader panic unwinds through the graph",
                a_reader_panic_unwinds_through_the_graph_before_its_loan_is_finalized,
            ),
            (
                "a value destroyed after a failed read",
                a_value_destroyed_after_a_failed_read_keeps_the_reads_outcome,
            ),
        ]);
    }
}
