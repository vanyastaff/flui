//! ADR-0074: UI runtime-scoped signals driven through the real widget pipeline
//! (`lay_out` mounts a tree on a UI runtime; `tick` pumps one frame
//! without dirtying anything itself).
//!
//! Every test counts `build` calls per element, because the claim under test
//! is *which elements rebuild*, not what they render.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::common::{lay_out, loose, size};
use flui_view::InheritedView;
use flui_view::{BuildContextExt, Signal, SignalError, StatelessView};
use flui_widgets::prelude::*;
use flui_widgets::{Column, SizedBox};

type Builds = Arc<AtomicU32>;

fn builds() -> Builds {
    Arc::new(AtomicU32::new(0))
}

fn count(b: &Builds) -> u32 {
    b.load(Ordering::Relaxed)
}

/// Reads one `Signal<u32>` and renders a square of that side.
#[derive(Clone, StatefulView)]
struct Reader {
    sig: Signal<u32>,
    builds: Builds,
}

struct ReaderState {
    sig: Signal<u32>,
    builds: Builds,
}

impl StatefulView for Reader {
    type State = ReaderState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ReaderState {
            sig: self.sig,
            builds: Arc::clone(&self.builds),
        }
    }
}

impl ViewState<Reader> for ReaderState {
    fn build(&self, _view: &Reader, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.fetch_add(1, Ordering::Relaxed);
        SizedBox::square(self.sig.get(ctx) as f64)
    }
}

/// Reads a handle that may be stale through `try_get`, rendering the outcome
/// as a size (1 = error, value otherwise).
#[derive(Clone, StatefulView)]
struct TolerantReader {
    sig: Signal<u32>,
    outcome: Rc<Cell<Option<Result<u32, SignalError>>>>,
}

struct TolerantReaderState {
    view: TolerantReader,
}

impl StatefulView for TolerantReader {
    type State = TolerantReaderState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        TolerantReaderState { view: self.clone() }
    }
}

impl ViewState<TolerantReader> for TolerantReaderState {
    fn build(&self, _view: &TolerantReader, ctx: &dyn BuildContext) -> impl IntoView {
        let outcome = self.view.sig.try_get(ctx);
        let side = outcome.as_ref().map_or(1.0, |v| *v as f64);
        self.view.outcome.set(Some(outcome));
        SizedBox::square(side)
    }
}

/// Tries to write and to create a signal from inside `build`: the runtime
/// refuses both.
#[derive(Clone, StatefulView)]
struct WriterInBuild {
    sig: Signal<u32>,
    /// The owner's graph, which a test can reach and `build` cannot.
    graph: flui_view::Reactive,
    outcome: Rc<Cell<Option<Result<(), SignalError>>>>,
    created: Rc<Cell<Option<Result<(), SignalError>>>>,
}

struct WriterInBuildState {
    view: WriterInBuild,
    writer: flui_view::WriterSource,
}

impl StatefulView for WriterInBuild {
    type State = WriterInBuildState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        WriterInBuildState {
            view: self.clone(),
            writer: ctx.writer_source(),
        }
    }
}

impl ViewState<WriterInBuild> for WriterInBuildState {
    fn build(&self, _view: &WriterInBuild, _ctx: &dyn BuildContext) -> impl IntoView {
        let writer = &self.writer;
        // This test proves the run-time refusal of a write in build: a widget
        // holding a writer source can still open one there.
        let sig = self.view.sig;
        self.view
            .outcome
            .set(Some(writer.write(|ctx| sig.set(ctx, 99))));
        // Same for a slot creation in build.
        self.view
            .created
            .set(Some(self.view.graph.try_signal(0u8).map(|_| ())));
        SizedBox::square(1.0)
    }
}

#[test]
pub(crate) fn writing_a_signal_rebuilds_exactly_its_readers() {
    // Mount a placeholder first: the tree's own graph is the one the build
    // contexts hand out, so the signals must be minted there.
    let mut laid = lay_out(SizedBox::square(1.0), loose(1000.0));
    let r = laid.with_build_owner_mut(|owner| owner.signal_graph().clone());
    let w = laid.with_build_owner_mut(|owner| owner.writer_source());
    let a = r.signal(10u32);
    let b = r.signal(20u32);
    let (builds_a, builds_b) = (builds(), builds());
    laid.pump_widget(Column::new((
        Reader {
            sig: a,
            builds: Arc::clone(&builds_a),
        },
        Reader {
            sig: b,
            builds: Arc::clone(&builds_b),
        },
    )));
    let (before_a, before_b) = (count(&builds_a), count(&builds_b));
    assert_eq!(r.readers_of(a.slot()).len(), 1, "one element reads a");
    assert_eq!(r.readers_of(b.slot()).len(), 1, "one element reads b");

    w.write(|ctx| a.set(ctx, 30))
        .expect("writer writes signal a");
    laid.tick();

    assert_eq!(
        count(&builds_a),
        before_a + 1,
        "the reader of a rebuilt once"
    );
    assert_eq!(
        count(&builds_b),
        before_b,
        "the reader of b did not rebuild"
    );
    let root = laid.current_root();
    assert_eq!(laid.size(laid.child(root, 0)), size(30.0, 30.0));
    assert_eq!(laid.size(laid.child(root, 1)), size(20.0, 20.0));

    // Equality is opt-in: an equal plain write still rebuilds the reader.
    w.write(|ctx| a.set(ctx, 30))
        .expect("writer writes signal a");
    laid.tick();
    assert_eq!(
        count(&builds_a),
        before_a + 2,
        "a plain equal write marks readers"
    );

    assert!(
        !w.write(|ctx| a.set_if_changed(ctx, 30))
            .expect("writer checks signal a")
    );
    laid.tick();
    assert_eq!(
        count(&builds_a),
        before_a + 2,
        "set_if_changed on an equal value marks nobody"
    );
}

/// Logs its index each build after reading a signal and the [`Level`]
/// provider.
#[derive(Clone)]
struct OrderedReader {
    index: usize,
    sig: Signal<u32>,
    log: Rc<RefCell<Vec<usize>>>,
}

impl StatelessView for OrderedReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let _ = self.sig.get(ctx);
        let _ = ctx.depend_on::<Level, _>(|level| level.value);
        self.log.borrow_mut().push(self.index);
        SizedBox::square(1.0)
    }
}

impl View for OrderedReader {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

#[derive(Clone)]
struct Level {
    value: u32,
    child: BoxedView,
}

impl InheritedView for Level {
    type Data = u32;
    fn data(&self) -> &u32 {
        &self.value
    }
    fn child(&self) -> &BoxedView {
        &self.child
    }
    fn update_should_notify(&self, old: &Self) -> bool {
        self.value != old.value
    }
}

impl View for Level {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::inherited(self)
    }
}

const ORDERED_READERS: usize = 8;

/// The order eight sibling readers rebuild in after a signal write, then
/// after a provider change, in a fresh mount.
fn reader_rebuild_orders() -> (Vec<usize>, Vec<usize>) {
    let mut laid = lay_out(SizedBox::square(1.0), loose(1000.0));
    let r = laid.with_build_owner_mut(|owner| owner.signal_graph().clone());
    let sig = r.signal(0u32);
    let log = Rc::new(RefCell::new(Vec::new()));
    let page = |value| Level {
        value,
        child: Column::new(
            (0..ORDERED_READERS)
                .map(|index| {
                    OrderedReader {
                        index,
                        sig,
                        log: Rc::clone(&log),
                    }
                    .boxed()
                })
                .collect::<Vec<_>>(),
        )
        .boxed(),
    };
    laid.pump_widget(page(0));
    log.borrow_mut().clear();

    laid.with_build_owner_mut(|owner| owner.writer_source())
        .write(|ctx| sig.set(ctx, 1))
        .expect("writer writes ordered signal");
    laid.tick();
    let after_write = log.take();

    laid.pump_widget(page(1));
    (after_write, log.take())
}

/// Same-depth readers rebuild in child order whether a signal write or a
/// provider change dirtied them, in every mount.
///
/// Both notify through hash maps (the external rebuild inbox, the provider's
/// dependents) whose iteration order differs from map to map, and the drain
/// builds same-depth elements in the order they were queued.
#[test]
pub(crate) fn same_depth_readers_rebuild_in_child_order() {
    let child_order: Vec<usize> = (0..ORDERED_READERS).collect();
    for mount in 0..3 {
        let (after_write, after_provider_change) = reader_rebuild_orders();
        assert_eq!(after_write, child_order, "signal write, mount {mount}");
        assert_eq!(
            after_provider_change, child_order,
            "provider change, mount {mount}"
        );
    }
}

#[test]
pub(crate) fn a_stale_handle_read_in_build_is_a_typed_error_through_try_get() {
    let mut laid = lay_out(SizedBox::square(1.0), loose(1000.0));
    let r = laid.with_build_owner_mut(|owner| owner.signal_graph().clone());
    let sig = r.signal(4u32);
    let outcome = Rc::new(Cell::new(None));
    laid.pump_widget(TolerantReader {
        sig,
        outcome: Rc::clone(&outcome),
    });
    assert_eq!(outcome.get(), Some(Ok(4)));
    assert_eq!(laid.size(laid.current_root()), size(4.0, 4.0));

    // The handle goes stale while the reader stays mounted (eviction of the
    // owner, a popped route): the next build sees a typed error, not a panic.
    r.release(sig.slot());
    laid.pump();

    assert!(matches!(
        outcome.get(),
        Some(Err(SignalError::Released { .. }))
    ));
    assert_eq!(laid.size(laid.current_root()), size(1.0, 1.0));
}

#[test]
pub(crate) fn writes_and_creations_inside_build_are_refused_by_the_runtime() {
    let mut laid = lay_out(SizedBox::square(1.0), loose(1000.0));
    let r = laid.with_build_owner_mut(|owner| owner.signal_graph().clone());
    let sig = r.signal(1u32);
    let outcome = Rc::new(Cell::new(None));
    let created = Rc::new(Cell::new(None));
    laid.pump_widget(WriterInBuild {
        sig,
        graph: r.clone(),
        outcome: Rc::clone(&outcome),
        created: Rc::clone(&created),
    });

    assert!(
        matches!(
            outcome.get(),
            Some(Err(SignalError::WrittenDuringBuild { .. }))
        ),
        "a write from build is refused"
    );
    assert!(
        matches!(
            created.get(),
            Some(Err(SignalError::CreatedDuringBuild { .. }))
        ),
        "a creation from build is refused"
    );
    assert_eq!(
        sig.peek(&r, |v| *v),
        Ok(1),
        "the refused write changed nothing"
    );
    assert_eq!(
        r.live_slot_count(),
        1,
        "the refused creation leaked nothing"
    );

    laid.with_build_owner_mut(|owner| owner.writer_source())
        .write(|ctx| sig.set(ctx, 2))
        .expect("writer writes signal outside build");
    assert_eq!(sig.peek(&r, |v| *v), Ok(2));
}
