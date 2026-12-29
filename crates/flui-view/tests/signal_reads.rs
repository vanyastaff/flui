//! Signal reads through the `ReadScope` contract (ADR-0085 §2).
//!
//! - every context shape a view author writes accepts `sig.get(ctx)`;
//! - a read in `build` subscribes the building element through the context
//!   production builds with (`LiveBuildContext`, reached by a real mount), and a write
//!   rebuilds exactly that element;
//! - a handle of the wrong type is a typed error on every path, never a panic,
//!   and a write through one marks no reader.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ElementId;
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_testing::widgets::{LaidOut, lay_out, tight};
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::prelude::*;
use flui_view::{Signal, SignalSender};

static_assertions::assert_not_impl_any!(Signal<u32>: Send, Sync);
static_assertions::assert_impl_all!(SignalSender<u32>: Send, Sync);

// ============================================================================
// Every context shape reads
// ============================================================================

// ============================================================================
// A read in `build` subscribes through the production context
// ============================================================================

/// A leaf that renders nothing, so a build chain bottoms out.
#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// Reads `sig` in `build`, counting builds and recording its own element.
#[derive(Clone, StatefulView)]
struct SigReader {
    sig: Signal<u32>,
    builds: Rc<Cell<u32>>,
    id: Rc<Cell<Option<ElementId>>>,
}

struct SigReaderState;

impl StatefulView for SigReader {
    type State = SigReaderState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        SigReaderState
    }
}

impl ViewState<SigReader> for SigReaderState {
    fn build(&self, view: &SigReader, ctx: &dyn BuildContext) -> impl IntoView {
        view.builds.set(view.builds.get() + 1);
        view.id.set(Some(ctx.element_id()));
        let _ = view.sig.get(ctx);
        Leaf
    }
}

/// The reader's parent: reads no signal, counts builds.
#[derive(Clone, StatefulView)]
struct Bystander {
    child: SigReader,
    builds: Rc<Cell<u32>>,
}

struct BystanderState;

impl StatefulView for Bystander {
    type State = BystanderState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        BystanderState
    }
}

impl ViewState<Bystander> for BystanderState {
    fn build(&self, view: &Bystander, _ctx: &dyn BuildContext) -> impl IntoView {
        view.builds.set(view.builds.get() + 1);
        view.child.clone()
    }
}

const FRAME: Duration = Duration::from_millis(16);

/// A bare owner triple for the tests that drive the tree by hand.
struct Owners {
    build_owner: BuildOwner,
    tree: ElementTree,
    pipeline_owner: PipelineCell,
}

impl Owners {
    fn fresh() -> Self {
        Self {
            build_owner: BuildOwner::new(),
            tree: ElementTree::new(),
            pipeline_owner: PipelineCell::new(PipelineOwner::new(
                flui_rendering::TextContextHandle::standalone(),
            )),
        }
    }
}

/// A UI runtime showing a [`Leaf`], with its owner's signal graph and writer,
/// so a test makes its signals before it mounts the readers.
fn runtime() -> (LaidOut, flui_view::Reactive, flui_view::WriterSource) {
    let mut laid = lay_out(Leaf, tight(100.0, 100.0));
    let (graph, writer) =
        laid.with_build_owner_mut(|owner| (owner.signal_graph().clone(), owner.writer_source()));
    (laid, graph, writer)
}

#[derive(Clone, StatelessView)]
struct ManyReader {
    signals: Rc<Vec<Signal<u32>>>,
    trigger: Signal<u32>,
    count: Rc<Cell<usize>>,
    id: Rc<Cell<Option<ElementId>>>,
    order: Rc<RefCell<Vec<usize>>>,
    label: usize,
}

impl StatelessView for ManyReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.id.set(Some(ctx.element_id()));
        self.order.borrow_mut().push(self.label);
        let _ = self.trigger.get(ctx);
        for signal in self.signals.iter().take(self.count.get()) {
            // Repeated reads must remain one subscription.
            let _ = signal.get(ctx);
            let _ = signal.get(ctx);
        }
        Leaf
    }
}

#[derive(Clone)]
struct ReaderRow(Vec<BoxedView>);

impl RenderView for ReaderRow {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.0.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for reader in &self.0 {
            visitor(reader);
        }
    }
}

impl View for ReaderRow {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

pub(crate) fn changing_read_sets_preserves_peer_rebuild_order() {
    let (mut laid, graph, writer) = runtime();
    let signals = Rc::new((0..9).map(|_| graph.signal(0u32)).collect::<Vec<_>>());
    let order = Rc::new(RefCell::new(Vec::new()));
    let readers = (0..9)
        .map(|label| ManyReader {
            signals: Rc::clone(&signals),
            trigger: graph.signal(0u32),
            count: Rc::new(Cell::new(9)),
            id: Rc::new(Cell::new(None)),
            order: Rc::clone(&order),
            label,
        })
        .collect::<Vec<_>>();
    laid.pump_widget(ReaderRow(
        readers.iter().cloned().map(BoxedView::new).collect(),
    ));
    laid.pump_for(FRAME);
    // A source's readers stand in the order each first read it, and a reader
    // that builds alone keeps its place (ADR-0549 §1).
    let expected = (0..9).collect::<Vec<_>>();

    for round in 0..24 {
        // One reader builds alone, reading every source again, while both
        // directions of the ledger hold more than four edges.
        let label = (round * 5) % readers.len();
        writer
            .write(|ctx| readers[label].trigger.set(ctx, round as u32))
            .expect("live");
        laid.pump_for(FRAME);
        order.borrow_mut().clear();
        writer
            .write(|ctx| signals[8].set(ctx, round as u32))
            .expect("live");
        laid.pump_for(FRAME);
        assert_eq!(*order.borrow(), expected, "peer order after re-reading");
        assert_eq!(
            graph.readers_of(signals[8].slot()),
            expected
                .iter()
                .map(|label| readers[*label].id.get().expect("mounted"))
                .collect::<Vec<_>>()
        );
    }

    // Shrink each read set and shared reader set, then grow them again.
    // Formerly read slots must not schedule an element after it opts out.
    for count in [2, 0, 9] {
        for reader in &readers {
            reader.count.set(count);
            writer
                .write(|ctx| reader.trigger.set(ctx, count as u32))
                .expect("live");
        }
        laid.pump_for(FRAME);
        order.borrow_mut().clear();
        writer
            .write(|ctx| signals[8].set(ctx, count as u32))
            .expect("live");
        laid.pump_for(FRAME);
        let expected = if count == 9 {
            (0..9).collect()
        } else {
            Vec::new()
        };
        assert_eq!(*order.borrow(), expected, "read-set change to {count}");
    }
    graph.release(signals[8].slot());
    let replacement = graph.signal(42u32);
    assert_eq!(graph.readers_of(replacement.slot()), [] as [ElementId; 0]);
    order.borrow_mut().clear();
    writer
        .write(|ctx| replacement.set(ctx, 43))
        .expect("replacement is live");
    laid.pump_for(FRAME);
    assert!(order.borrow().is_empty(), "slot reuse inherits no readers");
}

struct ReleaseProbe {
    graph: flui_view::Reactive,
    drops: Rc<Cell<usize>>,
    replacement: Rc<Cell<Option<Signal<u32>>>>,
    fails: bool,
}

impl Drop for ReleaseProbe {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        assert_eq!(
            self.graph.live_slot_count(),
            0,
            "release precedes retirement"
        );
        self.replacement.set(Some(self.graph.signal(7u32)));
        assert!(!self.fails, "first release destructor");
    }
}

pub(crate) fn explicit_release_allows_destructor_reentry_and_slot_reuse() {
    let owner = flui_view::__runtime::BuildOwner::new();
    let graph = owner.signal_graph().clone();
    let writer = owner.writer_source();
    let drops = Rc::new(Cell::new(0));
    let replacement = Rc::new(Cell::new(None));
    let signal = graph.signal(ReleaseProbe {
        graph: graph.clone(),
        drops: Rc::clone(&drops),
        replacement: Rc::clone(&replacement),
        fails: false,
    });
    graph.release(signal.slot());
    assert_eq!(drops.get(), 1);
    assert!(matches!(
        signal.peek(&graph, |_| ()),
        Err(flui_view::SignalError::Released { .. })
    ));
    let next = replacement
        .get()
        .expect("destructor allocated a replacement");
    writer
        .write(|ctx| next.set(ctx, 9))
        .expect("replacement is writable");
    assert_eq!(next.peek(&graph, |value| *value), Ok(9));
    graph.release(signal.slot());
    assert_eq!(
        next.peek(&graph, |value| *value),
        Ok(9),
        "stale release leaves replacement live"
    );
}

pub(crate) fn owner_release_commits_the_batch_before_the_first_destructor_failure() {
    struct Tail(Rc<Cell<usize>>);
    impl Drop for Tail {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
            panic!("later release destructor");
        }
    }
    let mut owners = Owners::fresh();
    let graph = owners.build_owner.signal_graph().clone();
    let writer = owners.build_owner.writer_source();
    let element = owners.tree.mount_root_with_pipeline_owner(
        &Leaf.boxed(),
        Some(owners.pipeline_owner.clone()),
        &mut owners.build_owner.element_owner_mut(),
    );
    let drops = Rc::new(Cell::new(0));
    let tail_drops = Rc::new(Cell::new(0));
    let replacement = Rc::new(Cell::new(None));
    let first = graph.signal_owned_by(
        element,
        ReleaseProbe {
            graph: graph.clone(),
            drops: Rc::clone(&drops),
            replacement: Rc::clone(&replacement),
            fails: true,
        },
    );
    let tail = graph.signal_owned_by(element, Tail(Rc::clone(&tail_drops)));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owners
            .tree
            .remove(element, &mut owners.build_owner.element_owner_mut());
    }))
    .expect_err("the first destructor failure propagates");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("first release destructor")
    );
    assert_eq!(
        (drops.get(), tail_drops.get()),
        (1, 1),
        "the later value is destroyed under containment; the first failure is raised"
    );
    assert!(matches!(
        first.peek(&graph, |_| ()),
        Err(flui_view::SignalError::Released { .. })
    ));
    assert!(matches!(
        tail.peek(&graph, |_| ()),
        Err(flui_view::SignalError::Released { .. })
    ));
    let next = replacement
        .get()
        .expect("first destructor reentered the graph");
    writer
        .write(|ctx| next.set(ctx, 11))
        .expect("the next write succeeds after containment");
    assert_eq!(next.peek(&graph, |value| *value), Ok(11));
}

pub(crate) fn owner_release_refuses_signals_its_destructors_reintroduce() {
    struct Late(Rc<Cell<usize>>);
    impl Drop for Late {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    struct Reintroduce {
        graph: flui_view::Reactive,
        element: ElementId,
        late_drops: Rc<Cell<usize>>,
        refused: Rc<Cell<Option<bool>>>,
    }
    impl Drop for Reintroduce {
        fn drop(&mut self) {
            let late = self
                .graph
                .try_signal_owned_by(self.element, Late(Rc::clone(&self.late_drops)));
            self.refused.set(Some(matches!(
                late,
                Err(flui_view::SignalError::Released { .. })
            )));
        }
    }
    // Recreates itself from its destructor, at most `LIMIT` times, through
    // the panicking constructor.
    struct Producer {
        graph: flui_view::Reactive,
        element: ElementId,
        attempts: Rc<Cell<usize>>,
    }
    impl Drop for Producer {
        fn drop(&mut self) {
            const LIMIT: usize = 32;
            self.attempts.set(self.attempts.get() + 1);
            if self.attempts.get() < LIMIT {
                let _next = self.graph.signal_owned_by(
                    self.element,
                    Producer {
                        graph: self.graph.clone(),
                        element: self.element,
                        attempts: Rc::clone(&self.attempts),
                    },
                );
            }
        }
    }

    let mut owners = Owners::fresh();
    let graph = owners.build_owner.signal_graph().clone();
    let element = owners.tree.mount_root_with_pipeline_owner(
        &Leaf.boxed(),
        Some(owners.pipeline_owner.clone()),
        &mut owners.build_owner.element_owner_mut(),
    );
    let late_drops = Rc::new(Cell::new(0));
    let refused = Rc::new(Cell::new(None));
    let _owned = graph.signal_owned_by(
        element,
        Reintroduce {
            graph: graph.clone(),
            element,
            late_drops: Rc::clone(&late_drops),
            refused: Rc::clone(&refused),
        },
    );
    owners
        .tree
        .remove(element, &mut owners.build_owner.element_owner_mut());
    assert_eq!(
        refused.get(),
        Some(true),
        "a departing element admits no new owned signal"
    );
    assert_eq!(late_drops.get(), 1, "the refused value is dropped");
    assert_eq!(graph.live_slot_count(), 0);

    let element = owners.tree.mount_root_with_pipeline_owner(
        &Leaf.boxed(),
        Some(owners.pipeline_owner.clone()),
        &mut owners.build_owner.element_owner_mut(),
    );
    let attempts = Rc::new(Cell::new(0));
    let _producer = graph.signal_owned_by(
        element,
        Producer {
            graph: graph.clone(),
            element,
            attempts: Rc::clone(&attempts),
        },
    );
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owners
            .tree
            .remove(element, &mut owners.build_owner.element_owner_mut());
    }))
    .expect_err("the refused recreation propagates from the destructor");
    assert!(
        flui_foundation::panic::payload_text(&*failure)
            .is_some_and(|text| text.starts_with("Reactive::signal_owned_by")),
        "the refusal is the reported failure"
    );
    assert_eq!(
        attempts.get(),
        2,
        "the release ends after one pass; the refused producer is destroyed once and its own refusal is bounded"
    );
    assert_eq!(graph.live_slot_count(), 0);
    let next = graph.signal(3u32);
    assert_eq!(
        next.peek(&graph, |value| *value),
        Ok(3),
        "the graph admits signals after the contained refusal"
    );
}

/// Recreates itself from every destructor through the fallible constructor,
/// with no limit of its own.
struct Recreate {
    graph: flui_view::Reactive,
    element: ElementId,
    drops: Rc<Cell<usize>>,
}
impl Drop for Recreate {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        let next = self.graph.try_signal_owned_by(
            self.element,
            Recreate {
                graph: self.graph.clone(),
                element: self.element,
                drops: Rc::clone(&self.drops),
            },
        );
        assert!(
            matches!(next, Err(flui_view::SignalError::Released { .. })),
            "a departing element admits no new owned signal"
        );
    }
}

pub(crate) fn owner_release_bounds_a_destructor_that_always_recreates_itself() {
    let mut owners = Owners::fresh();
    let graph = owners.build_owner.signal_graph().clone();
    let drops = Rc::new(Cell::new(0));
    // Twice: the second release shows the first left no refusal state behind.
    for pass in 1..=2 {
        let element = owners.tree.mount_root_with_pipeline_owner(
            &Leaf.boxed(),
            Some(owners.pipeline_owner.clone()),
            &mut owners.build_owner.element_owner_mut(),
        );
        let _owned = graph.signal_owned_by(
            element,
            Recreate {
                graph: graph.clone(),
                element,
                drops: Rc::clone(&drops),
            },
        );
        owners
            .tree
            .remove(element, &mut owners.build_owner.element_owner_mut());
        assert_eq!(
            drops.get(),
            2 * pass,
            "the released value and its first refused recreation drop; the nested refusal is retained"
        );
        assert_eq!(graph.live_slot_count(), 0);
    }

    let element = owners.tree.mount_root_with_pipeline_owner(
        &Leaf.boxed(),
        Some(owners.pipeline_owner.clone()),
        &mut owners.build_owner.element_owner_mut(),
    );
    let next = graph.signal_owned_by(element, 5u32);
    assert_eq!(
        next.peek(&graph, |value| *value),
        Ok(5),
        "the next element owns signals after the bounded refusal"
    );
    owners
        .tree
        .remove(element, &mut owners.build_owner.element_owner_mut());
    assert_eq!(graph.live_slot_count(), 0);
}

pub(crate) fn a_panicking_refusal_diagnostic_cannot_unwind_into_a_retained_value() {
    use tracing_subscriber::{Layer, layer::Context, prelude::*};

    /// Whether an event's message reports a nested refusal.
    struct NestedRefusal(bool);
    impl tracing::field::Visit for NestedRefusal {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 |= format!("{value:?}").contains("caused another refusal");
            }
        }
    }
    /// Panics on the diagnostic a nested refusal reports.
    struct HostileSignalsLayer;
    impl<S: tracing::Subscriber> Layer<S> for HostileSignalsLayer {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            let mut nested = NestedRefusal(false);
            event.record(&mut nested);
            if nested.0 {
                std::panic::panic_any("hostile signals subscriber");
            }
        }
    }

    let mut owners = Owners::fresh();
    let graph = owners.build_owner.signal_graph().clone();
    let drops = Rc::new(Cell::new(0));
    let element = owners.tree.mount_root_with_pipeline_owner(
        &Leaf.boxed(),
        Some(owners.pipeline_owner.clone()),
        &mut owners.build_owner.element_owner_mut(),
    );
    let _owned = graph.signal_owned_by(
        element,
        Recreate {
            graph: graph.clone(),
            element,
            drops: Rc::clone(&drops),
        },
    );
    let subscriber = tracing_subscriber::registry().with(HostileSignalsLayer);
    let failure = tracing::subscriber::with_default(subscriber, || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owners
                .tree
                .remove(element, &mut owners.build_owner.element_owner_mut());
        }))
    })
    .expect_err("the subscriber's panic propagates from the release");
    assert_eq!(
        failure.downcast_ref::<&str>(),
        Some(&"hostile signals subscriber"),
        "the subscriber's panic is the reported failure, not a second refusal"
    );
    assert_eq!(
        drops.get(),
        2,
        "the released value and its first refused recreation drop; the nested one is retained before the diagnostic"
    );

    let element = owners.tree.mount_root_with_pipeline_owner(
        &Leaf.boxed(),
        Some(owners.pipeline_owner.clone()),
        &mut owners.build_owner.element_owner_mut(),
    );
    let next = graph.signal_owned_by(element, 5u32);
    assert_eq!(
        next.peek(&graph, |value| *value),
        Ok(5),
        "the graph admits owned signals after the contained diagnostic panic"
    );
}

pub(crate) fn a_read_in_build_subscribes_through_the_production_context() {
    let (mut laid, graph, writer) = runtime();
    let sig = graph.signal(1u32);
    let reader_builds = Rc::new(Cell::new(0));
    let bystander_builds = Rc::new(Cell::new(0));
    let reader_id = Rc::new(Cell::new(None));
    let root = Bystander {
        child: SigReader {
            sig,
            builds: Rc::clone(&reader_builds),
            id: Rc::clone(&reader_id),
        },
        builds: Rc::clone(&bystander_builds),
    };

    laid.pump_widget(root);
    assert_eq!(
        writer.write(|ctx| flui_foundation::read_scope::ReadGraph::graph_id(ctx)),
        graph.id(),
        "the writer writes the owner's graph"
    );
    laid.pump_for(FRAME);
    assert_eq!(
        (reader_builds.get(), bystander_builds.get()),
        (1, 1),
        "mounted once; an idle frame rebuilds nothing"
    );
    let reader = reader_id.get().expect("the reader built");
    assert_eq!(graph.readers_of(sig.slot()), [reader]);

    writer
        .write(|ctx| sig.set(ctx, 2))
        .expect("a write outside the frame phases");
    laid.pump_for(FRAME);

    assert_eq!(reader_builds.get(), 2, "the write rebuilds the reader");
    assert_eq!(bystander_builds.get(), 1, "and nothing else");
    // The drain rebuilt the reader for the write, and the leaf below it as
    // that rebuild's child update; nothing was scheduled for any other reason.
    let report = laid.with_build_owner_mut(|owner| owner.last_frame_build_report());
    assert_eq!(report.elements_built, 2, "{report:?}");
    assert_eq!(report.count(RebuildReason::SignalChange), 1, "{report:?}");
    assert_eq!(report.count(RebuildReason::ParentUpdate), 1, "{report:?}");
    assert_eq!(
        graph.readers_of(sig.slot()),
        [reader],
        "the rebuild re-subscribed it"
    );
}

pub(crate) fn a_partially_committed_panicking_update_rebuilds_its_mounted_reader() {
    let (mut laid, graph, writer) = runtime();
    let signal = graph.signal(1u32);
    let builds = Rc::new(Cell::new(0));
    let reader_id = Rc::new(Cell::new(None));
    let root = SigReader {
        sig: signal,
        builds: Rc::clone(&builds),
        id: Rc::clone(&reader_id),
    };
    laid.pump_widget(root);
    laid.pump_for(FRAME);

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        writer.write(|ctx| {
            signal.update(ctx, |value| {
                *value = 9;
                panic!("update probe");
            })
        })
    }));
    assert!(outcome.is_err());
    assert_eq!(signal.peek(&graph, |value| *value), Ok(9));

    laid.pump_for(FRAME);
    assert_eq!(
        builds.get(),
        2,
        "the partial commit invalidates its live reader"
    );
    let report = laid.with_build_owner_mut(|owner| owner.last_frame_build_report());
    assert_eq!(report.count(RebuildReason::SignalChange), 1, "{report:?}");
}

// ============================================================================
// A handle of the wrong type
// ============================================================================

// Released loan values run user destructors after a caught failure; each case
// runs in a child so a regression that aborts fails one row, not the table.
const LOAN_CHILD_CASE: &str = "FLUI_SIGNAL_RELEASED_LOAN_CASE";

fn released_loan_child(case: &str) {
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", "signal_read_and_write_matrix", "--nocapture"])
        .env(LOAN_CHILD_CASE, case)
        .output()
        .expect("released-loan child process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success()
            && stdout.contains("running 1 test")
            && stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{case}: child failed: {}\n{}",
        stdout,
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(crate) fn released_update_destroys_its_value_before_resuming_failure() {
    released_loan_child("update aggregate");
}

pub(crate) fn released_read_destroys_its_value_before_resuming_failure() {
    released_loan_child("read aggregate");
}

pub(crate) fn released_update_runs_nested_release_obligations() {
    released_loan_child("update nested");
}

pub(crate) fn released_read_runs_nested_release_obligations() {
    released_loan_child("read nested");
}

pub(crate) fn released_update_reports_ordinary_retirement_failure() {
    released_loan_child("update retirement");
}

pub(crate) fn released_read_reports_ordinary_retirement_failure() {
    released_loan_child("read retirement");
}

pub(crate) fn release_during_unwind_preserves_the_primary_failure() {
    released_loan_child("release during unwind");
}

pub(crate) fn run_released_loan_child() -> bool {
    let Ok(case) = std::env::var(LOAN_CHILD_CASE) else {
        return false;
    };
    if case == "release during unwind" {
        struct Counted(Rc<Cell<usize>>);
        impl Drop for Counted {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        struct ReleaseOnUnwind(flui_view::Reactive, flui_view::SignalSlot);
        impl Drop for ReleaseOnUnwind {
            fn drop(&mut self) {
                self.0.release(self.1);
            }
        }
        let owner = flui_view::__runtime::BuildOwner::new();
        let graph = owner.signal_graph().clone();
        let writer = owner.writer_source();
        let drops = Rc::new(Cell::new(0));
        let signal = graph.signal(Counted(Rc::clone(&drops)));
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _release = ReleaseOnUnwind(graph.clone(), signal.slot());
            panic!("primary release failure");
        }))
        .expect_err("the primary panic propagates");
        assert_eq!(
            flui_foundation::panic::payload_text(&*failure),
            Some("primary release failure")
        );
        assert_eq!(
            drops.get(),
            1,
            "the released value is destroyed during the unwind"
        );
        assert_eq!(graph.live_slot_count(), 0);
        let next = graph.signal(3u32);
        writer
            .write(|ctx| next.set(ctx, 5))
            .expect("next write after failed release");
        assert_eq!(next.peek(&graph, |value| *value), Ok(5));
        return true;
    }
    let (update, nested, callback_fails) = match case.as_str() {
        "update aggregate" => (true, false, true),
        "read aggregate" => (false, false, true),
        "update nested" => (true, true, true),
        "read nested" => (false, true, true),
        "update retirement" => (true, false, false),
        "read retirement" => (false, false, false),
        _ => panic!("unknown released-loan child case: {case}"),
    };
    struct Bomb(Rc<Cell<usize>>, bool);
    impl Drop for Bomb {
        fn drop(&mut self) {
            if self.1 {
                self.0.set(self.0.get() + 1);
                panic!("released value destructor");
            }
        }
    }
    struct ReleaseOnDrop {
        graph: flui_view::Reactive,
        slot: flui_view::SignalSlot,
        drops: Rc<Cell<usize>>,
    }
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            self.graph.release(self.slot);
        }
    }
    let owner = flui_view::__runtime::BuildOwner::new();
    let graph = owner.signal_graph().clone();
    let writer = owner.writer_source();
    let next = graph.signal(10u32);
    let drops = Rc::new(Cell::new(0));
    let nested_drops = Rc::new(Cell::new(0));
    let obligation = nested.then(|| ReleaseOnDrop {
        graph: graph.clone(),
        slot: next.slot(),
        drops: Rc::clone(&nested_drops),
    });
    let signal = graph.signal((Bomb(Rc::clone(&drops), true), obligation));
    let capture_drops = Rc::new(Cell::new(0));
    let capture = Bomb(Rc::clone(&capture_drops), true);
    let callback_graph = graph.clone();
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if update {
            writer.write(move |ctx| {
                signal.update(ctx, move |_| {
                    let _keep_capture = &capture;
                    callback_graph.release(signal.slot());
                    assert!(!callback_fails, "primary callback failure");
                })
            })
        } else {
            signal.peek(&graph, move |_| {
                let _keep_capture = &capture;
                callback_graph.release(signal.slot());
                assert!(!callback_fails, "primary callback failure");
            })
        }
    }))
    .expect_err("callback failed");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some(if callback_fails {
            "primary callback failure"
        } else {
            "released value destructor"
        })
    );
    assert_eq!(drops.get(), 1, "the released value is destroyed");
    assert_eq!(
        capture_drops.get(),
        1,
        "the callback's capture is destroyed under containment"
    );
    assert_eq!(
        nested_drops.get(),
        usize::from(nested),
        "a nested release obligation runs with its value"
    );
    assert!(matches!(
        signal.peek(&graph, |_| ()),
        Err(flui_view::SignalError::Released { .. })
    ));
    assert_eq!(
        next.peek(&graph, |value| *value).is_ok(),
        !nested,
        "a nested obligation released its slot"
    );
    let fresh = graph.signal(10u32);
    writer
        .write(|ctx| fresh.update(ctx, |value| *value += 1))
        .expect("next live update");
    assert_eq!(fresh.peek(&graph, |value| *value), Ok(11));
    true
}

// ============================================================================
// A read in a lifecycle hook records nothing (ADR-0549 §1)
// ============================================================================

/// The value an inherited view publishes, so a change runs `did_change_dependencies`.
#[derive(Clone)]
struct Tone {
    value: u32,
    child: BoxedView,
}

impl InheritedView for Tone {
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

flui_view::impl_inherited_view!(Tone);

/// Reads `sig` in each hook that receives a context, and depends on [`Tone`] in `build` so a
/// change of it runs `did_change_dependencies`. With `write_in_init`, `init_state` writes `sig`
/// after reading it, and `build` reads it.
#[derive(Clone, StatefulView)]
struct HookReader {
    sig: Signal<u32>,
    write_in_init: bool,
    hooks: Rc<RefCell<Vec<&'static str>>>,
    builds: Rc<RefCell<Vec<Option<u32>>>>,
}

struct HookReaderState {
    writer: flui_view::WriterSource,
}

impl StatefulView for HookReader {
    type State = HookReaderState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let _ = self.sig.get(ctx);
        self.hooks.borrow_mut().push("create_state");
        HookReaderState {
            writer: ctx.writer_source(),
        }
    }
}

impl ViewState<HookReader> for HookReaderState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let _ = self.sig_of(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let _ = self.sig_of(ctx);
    }

    fn apply_view(&mut self, view: &HookReader, ctx: &dyn BuildContext) {
        let _ = view.sig.get(ctx);
        view.hooks.borrow_mut().push("apply_view");
    }

    fn build(&self, view: &HookReader, ctx: &dyn BuildContext) -> impl IntoView {
        let _ = ctx.depend_on::<Tone, _>(|tone| tone.value);
        view.builds
            .borrow_mut()
            .push(view.write_in_init.then(|| view.sig.get(ctx)));
        Leaf
    }
}

thread_local! {
    /// The view whose hooks run now, for the hooks that receive only the state.
    static HOOK_VIEW: RefCell<Option<HookReader>> = const { RefCell::new(None) };
}

impl HookReaderState {
    /// Reads the signal of the view under test in a hook, and with `write_in_init` writes it
    /// once.
    fn sig_of(&self, ctx: &dyn LifecycleContext) -> u32 {
        let view = HOOK_VIEW
            .with(|view| view.borrow().clone())
            .expect("a view under test");
        let value = view.sig.get(ctx);
        view.hooks.borrow_mut().push("hook");
        if view.write_in_init && value == 1 {
            self.writer
                .write(|wctx| view.sig.set(wctx, 2))
                .expect("a hook may write");
        }
        value
    }
}

pub(crate) fn a_signal_read_in_a_lifecycle_hook_subscribes_nothing() {
    for write_in_init in [false, true] {
        let (mut laid, graph, writer) = runtime();
        let sig = graph.signal(1u32);
        let reader = HookReader {
            sig,
            write_in_init,
            hooks: Rc::default(),
            builds: Rc::default(),
        };
        HOOK_VIEW.with(|view| *view.borrow_mut() = Some(reader.clone()));
        let tree = |value| Tone {
            value,
            child: BoxedView::new(reader.clone()),
        };
        laid.pump_widget(tree(0));
        laid.pump_for(FRAME);
        assert_eq!(
            *reader.hooks.borrow(),
            ["create_state", "hook", "apply_view"],
            "write_in_init {write_in_init}"
        );
        if write_in_init {
            // The hook read 1 and wrote 2; the build after it read 2 and was not woken by the
            // write, which came before its read.
            assert_eq!(*reader.builds.borrow(), [Some(2)]);
            let element = graph.readers_of(sig.slot());
            assert_eq!(element.len(), 1, "the build's read is an edge");
            HOOK_VIEW.with(|view| *view.borrow_mut() = None);
            continue;
        }
        assert!(
            graph.readers_of(sig.slot()).is_empty(),
            "no read of create_state, init_state or apply_view is an edge"
        );
        // A change of the provider runs did_change_dependencies, which reads the signal too.
        laid.pump_widget(tree(1));
        laid.pump_for(FRAME);
        let hooks = reader.hooks.borrow().clone();
        assert_eq!(
            hooks.iter().filter(|hook| **hook == "hook").count(),
            2,
            "init_state and did_change_dependencies read the signal: {hooks:?}"
        );
        assert!(
            hooks.iter().filter(|hook| **hook == "apply_view").count() >= 2,
            "{hooks:?}"
        );
        assert_eq!(
            graph.readers_of(sig.slot()),
            [] as [flui_foundation::ElementId; 0]
        );
        let builds = reader.builds.borrow().len();
        writer.write(|ctx| sig.set(ctx, 7)).expect("live");
        laid.pump_for(FRAME);
        assert_eq!(
            reader.builds.borrow().len(),
            builds,
            "a write to a signal only a hook read wakes nobody"
        );
        HOOK_VIEW.with(|view| *view.borrow_mut() = None);
    }
}

// ============================================================================
// A write marks its source; the drain's fan-out wakes the readers (ADR-0549 §1)
// ============================================================================

/// The frames an owner asked for, counted.
fn count_frames(laid: &mut LaidOut) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    let frames = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&frames);
    laid.with_build_owner_mut(|owner| {
        owner.set_on_build_scheduled(move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
    });
    frames
}

fn frames(counted: &std::sync::atomic::AtomicUsize) -> usize {
    counted.load(std::sync::atomic::Ordering::Relaxed)
}

/// Readers in a row, each reading the signals its `count` names of `signals`.
fn reader_row(
    graph: &flui_view::Reactive,
    signals: &Rc<Vec<Signal<u32>>>,
    readers: usize,
    order: &Rc<RefCell<Vec<usize>>>,
) -> Vec<ManyReader> {
    (0..readers)
        .map(|label| ManyReader {
            signals: Rc::clone(signals),
            trigger: graph.signal(0u32),
            count: Rc::new(Cell::new(signals.len())),
            id: Rc::new(Cell::new(None)),
            order: Rc::clone(order),
            label,
        })
        .collect()
}

pub(crate) fn a_write_nobody_reads_asks_for_no_frame() {
    let (mut laid, graph, writer) = runtime();
    let sig = graph.signal(0u32);
    laid.pump_for(FRAME);
    let counted = count_frames(&mut laid);
    let premise = laid.with_build_owner_mut(|owner| owner.build_premise());
    writer.write(|ctx| sig.set(ctx, 1)).expect("live");
    assert_eq!(
        frames(&counted),
        0,
        "a write nobody reads asks for no frame"
    );
    laid.with_build_owner_mut(|owner| {
        assert!(
            owner.accepts_build_premise(&premise),
            "the build premise did not move"
        );
        assert!(!owner.has_dirty_elements(), "no pending build work");
    });
}

pub(crate) fn a_write_after_the_last_reader_left_asks_for_no_frame() {
    let (mut laid, graph, writer) = runtime();
    let signals = Rc::new(vec![graph.signal(0u32)]);
    let order = Rc::new(RefCell::new(Vec::new()));
    let readers = reader_row(&graph, &signals, 2, &order);
    laid.pump_widget(ReaderRow(
        readers.iter().cloned().map(BoxedView::new).collect(),
    ));
    laid.pump_for(FRAME);
    for reader in &readers {
        reader.count.set(0);
        writer
            .write(|ctx| reader.trigger.set(ctx, 1))
            .expect("live");
    }
    laid.pump_for(FRAME);
    assert_eq!(
        graph.readers_of(signals[0].slot()),
        [] as [flui_foundation::ElementId; 0]
    );
    let counted = count_frames(&mut laid);
    let premise = laid.with_build_owner_mut(|owner| owner.build_premise());
    writer.write(|ctx| signals[0].set(ctx, 1)).expect("live");
    assert_eq!(frames(&counted), 0);
    laid.with_build_owner_mut(|owner| {
        assert!(owner.accepts_build_premise(&premise));
        assert!(!owner.has_dirty_elements());
    });
}

/// A mark is build work before any id shows it: the frame gate counts it, the drain does not
/// return early over it, and the reader's pending reason names it.
pub(crate) fn a_pending_mark_is_pending_build_work() {
    let (mut laid, graph, writer) = runtime();
    let signals = Rc::new(vec![graph.signal(0u32)]);
    let order = Rc::new(RefCell::new(Vec::new()));
    let readers = reader_row(&graph, &signals, 1, &order);
    laid.pump_widget(ReaderRow(
        readers.iter().cloned().map(BoxedView::new).collect(),
    ));
    laid.pump_for(FRAME);
    let counted = count_frames(&mut laid);
    order.borrow_mut().clear();
    writer.write(|ctx| signals[0].set(ctx, 1)).expect("live");
    assert_eq!(
        frames(&counted),
        1,
        "a write somebody reads asks for one frame"
    );
    let reader = readers[0].id.get().expect("mounted");
    laid.with_build_owner_mut(|owner| {
        assert!(owner.has_dirty_elements(), "the frame gate counts the mark");
        assert_eq!(owner.dirty_count(), 0, "no id is queued before the absorb");
        assert_eq!(owner.pending_external_builds(), 0);
        assert!(
            owner
                .pending_rebuild_reasons(reader)
                .is_some_and(|reasons| reasons.contains(RebuildReason::SignalChange)),
            "the reader reports its pending reason"
        );
    });
    laid.pump_for(FRAME);
    assert_eq!(*order.borrow(), [0], "the drain built the reader");
}

/// A peer that a rebuild handle schedules: it records its label when it builds.
#[derive(Clone, StatefulView)]
struct HandledPeer {
    handle: Rc<RefCell<Option<flui_view::RebuildHandle>>>,
    order: Rc<RefCell<Vec<usize>>>,
    label: usize,
}

struct HandledPeerState;

impl StatefulView for HandledPeer {
    type State = HandledPeerState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.handle.borrow_mut() = Some(ctx.rebuild_handle());
        HandledPeerState
    }
}

impl ViewState<HandledPeer> for HandledPeerState {
    fn build(&self, view: &HandledPeer, _ctx: &dyn BuildContext) -> impl IntoView {
        view.order.borrow_mut().push(view.label);
        Leaf
    }
}

/// Readers woken by a signal stand ahead of the inbox ids the same absorb takes, though the id
/// landed before the write.
pub(crate) fn a_signals_readers_build_ahead_of_the_inbox_ids_of_their_absorb() {
    let (mut laid, graph, writer) = runtime();
    let signals = Rc::new(vec![graph.signal(0u32)]);
    let order = Rc::new(RefCell::new(Vec::new()));
    let peer = HandledPeer {
        handle: Rc::default(),
        order: Rc::clone(&order),
        label: 0,
    };
    let mut reader = reader_row(&graph, &signals, 1, &order).remove(0);
    reader.label = 1;
    laid.pump_widget(ReaderRow(vec![
        BoxedView::new(peer.clone()),
        BoxedView::new(reader),
    ]));
    laid.pump_for(FRAME);
    order.borrow_mut().clear();
    peer.handle
        .borrow()
        .as_ref()
        .expect("mounted")
        .schedule(RebuildReason::StateChange);
    writer.write(|ctx| signals[0].set(ctx, 1)).expect("live");
    laid.pump_for(FRAME);
    assert_eq!(*order.borrow(), [1, 0]);
}

/// The readers of two sources build in the order the sources were first marked.
pub(crate) fn the_readers_of_two_sources_build_in_the_order_the_sources_were_marked() {
    let (mut laid, graph, writer) = runtime();
    let order = Rc::new(RefCell::new(Vec::new()));
    let readers = reader_row(&graph, &Rc::new(Vec::new()), 3, &order);
    laid.pump_widget(ReaderRow(
        readers.iter().cloned().map(BoxedView::new).collect(),
    ));
    laid.pump_for(FRAME);
    order.borrow_mut().clear();
    for label in [2, 0, 1] {
        writer
            .write(|ctx| readers[label].trigger.set(ctx, 1))
            .expect("live");
    }
    laid.pump_for(FRAME);
    assert_eq!(
        *order.borrow(),
        [2, 0, 1],
        "peers of one depth, in the order marked"
    );
}

/// A frame request that panics leaves the mark pending and the wake owed: the next frame builds
/// the reader.
pub(crate) fn a_write_before_a_frame_request_that_panics_is_built_by_the_next_frame() {
    let (mut laid, graph, writer) = runtime();
    let signals = Rc::new(vec![graph.signal(0u32)]);
    let order = Rc::new(RefCell::new(Vec::new()));
    let readers = reader_row(&graph, &signals, 1, &order);
    laid.pump_widget(ReaderRow(
        readers.iter().cloned().map(BoxedView::new).collect(),
    ));
    laid.pump_for(FRAME);
    laid.with_build_owner_mut(|owner| {
        owner.set_on_build_scheduled(|| panic!("frame request probe"));
    });
    order.borrow_mut().clear();
    let outcome = writer.write(|ctx| signals[0].set(ctx, 1));
    assert_eq!(outcome, Ok(()), "the failing wake is contained");
    laid.with_build_owner_mut(|owner| owner.set_on_build_scheduled(|| {}));
    laid.pump_for(FRAME);
    assert_eq!(*order.borrow(), [0], "the next frame built the reader");
}

// ============================================================================
// A read is an edge from the read on (ADR-0549 §1, §4)
// ============================================================================

/// Reads `signal` in each build, counts its builds, and panics after the read while `fails` is
/// set.
#[derive(Clone, StatelessView)]
struct ReadsThenFails {
    signal: Signal<u32>,
    fails: Rc<Cell<bool>>,
    builds: Rc<Cell<u32>>,
    id: Rc<Cell<Option<ElementId>>>,
}

impl StatelessView for ReadsThenFails {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        self.id.set(Some(ctx.element_id()));
        let _ = self.signal.get(ctx);
        assert!(
            !self.fails.replace(false),
            "authored failure after the read"
        );
        Leaf
    }
}

/// Writes `signal` once, after the build of `reader` completed.
struct WritesAfterABuild {
    reader: Rc<Cell<Option<ElementId>>>,
    write: RefCell<Option<(flui_view::WriterSource, Signal<u32>)>>,
}

impl flui_foundation::observe::TreeObserver for WritesAfterABuild {
    fn element_rebuilt(&self, event: &flui_foundation::observe::ElementRebuilt) {
        if self.reader.get() != Some(event.element) {
            return;
        }
        if let Some((writer, signal)) = self.write.borrow_mut().take() {
            writer
                .write(|ctx| signal.set(ctx, 2))
                .expect("the observer runs with the write guard down");
        }
    }
}

thread_local! {
    /// The write the next error view makes, once.
    static WRITE_IN_THE_ERROR_VIEW: RefCell<Option<(flui_view::WriterSource, Signal<u32>)>> =
        const { RefCell::new(None) };
}

/// An error view that makes the write [`WRITE_IN_THE_ERROR_VIEW`] holds.
fn error_view_that_writes(_error: &flui_view::FrameworkError) -> BoxedView {
    if let Some((writer, signal)) = WRITE_IN_THE_ERROR_VIEW.with(|write| write.borrow_mut().take())
    {
        writer
            .write(|ctx| signal.set(ctx, 3))
            .expect("the error view runs with the write guard down");
    }
    BoxedView::new(Leaf)
}

/// A write made after a read and before the next pop finds the read's edge on its source: from
/// the tree observer after the reader's build, and from the error view of a build that read and
/// then panicked. The next fan-out wakes the reader, which builds again in the same frame.
pub(crate) fn a_write_between_a_read_and_the_next_pop_wakes_the_reader() {
    let (mut laid, graph, writer) = runtime();
    let signal = graph.signal(0u32);
    let reader = ReadsThenFails {
        signal,
        fails: Rc::new(Cell::new(false)),
        builds: Rc::new(Cell::new(0)),
        id: Rc::new(Cell::new(None)),
    };
    laid.pump_widget(ReaderRow(vec![BoxedView::new(reader.clone())]));
    laid.pump_for(FRAME);
    let built = reader.builds.get();

    let observer = Rc::new(WritesAfterABuild {
        reader: Rc::clone(&reader.id),
        write: RefCell::new(Some((writer.clone(), signal))),
    });
    laid.with_build_owner_mut(|owner| owner.set_tree_observer(observer));
    writer.write(|ctx| signal.set(ctx, 1)).expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        reader.builds.get(),
        built + 2,
        "the write from the tree observer woke the reader in the same frame"
    );

    laid.with_build_owner_mut(|owner| {
        owner.capabilities_mut().error_view_builder = Some(error_view_that_writes);
    });
    WRITE_IN_THE_ERROR_VIEW.with(|write| *write.borrow_mut() = Some((writer.clone(), signal)));
    reader.fails.set(true);
    writer.write(|ctx| signal.set(ctx, 4)).expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        reader.builds.get(),
        built + 4,
        "the write from the error view woke the reader whose build read and then panicked"
    );
    assert!(
        WRITE_IN_THE_ERROR_VIEW.with(|write| write.borrow().is_none()),
        "the error view ran"
    );
}

// ============================================================================
// A model is one source whose fields are its bits (ADR-0549 §2)
// ============================================================================

/// The model of the form in ADR-0074 §5.6.
#[derive(Clone, Debug, Default, PartialEq, Observable)]
struct Form {
    name: String,
    email: String,
    agree: bool,
}

/// What a [`ReadsWith`] reads in its build.
type Read = dyn Fn(&dyn BuildContext);

/// A reader whose `build` runs `read`, counted.
#[derive(Clone)]
struct ReadsWith {
    read: Rc<Read>,
    builds: Rc<Cell<u32>>,
}

impl ReadsWith {
    fn new(read: impl Fn(&dyn BuildContext) + 'static) -> Self {
        Self {
            read: Rc::new(read),
            builds: Rc::default(),
        }
    }

    fn builds(&self) -> u32 {
        self.builds.get()
    }
}

impl StatelessView for ReadsWith {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        (self.read)(ctx);
        Leaf
    }
}

impl View for ReadsWith {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    /// The same reader is the same view: a parent's rebuild does not build it.
    fn should_skip_rebuild(&self, prev: &Self) -> bool {
        Rc::ptr_eq(&self.builds, &prev.builds)
    }
}

fn mount_readers(laid: &mut LaidOut, readers: &[&ReadsWith]) {
    laid.pump_widget(ReaderRow(
        readers
            .iter()
            .map(|reader| BoxedView::new((*reader).clone()))
            .collect(),
    ));
    laid.pump_for(FRAME);
}

fn builds_of(readers: &[&ReadsWith]) -> Vec<u32> {
    readers.iter().map(|reader| reader.builds()).collect()
}

/// A write of one field builds the readers of that field and of the whole value, and not the
/// readers of another field of the same model.
pub(crate) fn a_field_write_wakes_the_readers_of_that_field_alone() {
    let (mut laid, graph, writer) = runtime();
    let form = graph.model(Form::default());
    let of_name = ReadsWith::new(move |ctx| {
        let _ = form.name().get(ctx);
    });
    let of_email = ReadsWith::new(move |ctx| {
        let _ = form.email().get(ctx);
    });
    let of_whole = ReadsWith::new(move |ctx| form.with(ctx, |_| ()));
    let readers = [&of_name, &of_email, &of_whole];
    mount_readers(&mut laid, &readers);
    assert_eq!(builds_of(&readers), [1, 1, 1]);

    writer
        .write(|ctx| form.name().set(ctx, "Ada".to_owned()))
        .expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        builds_of(&readers),
        [2, 1, 2],
        "the name's readers and the whole's"
    );

    writer
        .write(|ctx| form.update(ctx, |form| form.set(Form::FIELD_EMAIL, "a@b".to_owned())))
        .expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        builds_of(&readers),
        [2, 2, 3],
        "the email's readers and the whole's"
    );

    let changed = writer
        .write(|ctx| {
            form.set_if_changed(
                ctx,
                Form {
                    name: "Ada".to_owned(),
                    email: "a@b".to_owned(),
                    agree: true,
                },
            )
        })
        .expect("live");
    assert_eq!(changed, Form::FIELD_AGREE.mask(), "only `agree` changed");
    laid.pump_for(FRAME);
    assert_eq!(builds_of(&readers), [2, 2, 4], "the whole's reader alone");
}

/// `Model::read` depends on the fields its closure asked for: `&&` that stops at its left side
/// names that side alone, and a write to a field it did not ask for builds nothing.
pub(crate) fn a_model_read_depends_on_the_fields_it_asked_for() {
    let (mut laid, graph, writer) = runtime();
    let form = graph.model(Form::default());
    let ready = Rc::new(Cell::new(None));
    let seen = Rc::clone(&ready);
    let save = ReadsWith::new(move |ctx| {
        seen.set(Some(form.read(ctx, |form| {
            !form.get(Form::FIELD_NAME).is_empty() && *form.get(Form::FIELD_AGREE)
        })));
    });
    mount_readers(&mut laid, &[&save]);
    assert_eq!((save.builds(), ready.get()), (1, Some(false)));

    writer
        .write(|ctx| form.agree().set(ctx, true))
        .expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        save.builds(),
        1,
        "`agree` was not asked for while the name is empty"
    );
    writer
        .write(|ctx| form.email().set(ctx, "a@b".to_owned()))
        .expect("live");
    laid.pump_for(FRAME);
    assert_eq!(save.builds(), 1, "`email` is never asked for");
    writer
        .write(|ctx| form.name().set(ctx, "Ada".to_owned()))
        .expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        (save.builds(), ready.get()),
        (2, Some(true)),
        "the name was asked for"
    );

    writer
        .write(|ctx| form.agree().set(ctx, false))
        .expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        (save.builds(), ready.get()),
        (3, Some(false)),
        "`agree` is asked for once the name is not empty"
    );
}

/// A read inside a read of one model succeeds, in a build and outside one; a write inside a read
/// of the same model is refused as reentrant and changes nothing.
pub(crate) fn a_read_inside_a_read_of_one_model_succeeds_and_a_write_inside_it_is_refused() {
    let (mut laid, graph, writer) = runtime();
    let form = graph.model(Form {
        name: "Ada".to_owned(),
        ..Form::default()
    });
    let nested = Rc::new(Cell::new(None));
    let seen = Rc::clone(&nested);
    let reader = ReadsWith::new(move |ctx| {
        seen.set(Some(form.read(ctx, |outer| {
            outer.get(Form::FIELD_NAME).len() + form.name().with(ctx, String::len)
        })));
    });
    mount_readers(&mut laid, &[&reader]);
    assert_eq!(nested.get(), Some(6), "the inner read in a build succeeded");

    assert_eq!(
        form.peek(&graph, |outer| outer.name.len()
            + form
                .name()
                .peek(&graph, String::len)
                .expect("an inner read")),
        Ok(6)
    );
    let refused = writer
        .write(|ctx| form.peek(&graph, |_| form.agree().set(ctx, true)))
        .expect("live");
    assert!(
        matches!(refused, Err(flui_view::SignalError::Reentrant { .. })),
        "a write inside a read of its model, got {refused:?}"
    );
    assert_eq!(form.peek(&graph, |form| form.agree), Ok(false));
    laid.pump_for(FRAME);
    assert_eq!(reader.builds(), 1, "the refused write woke nobody");
}

/// A `ModelWriteExt::update` that panics keeps what it changed and marks the fields it borrowed
/// before the panic, and no other.
pub(crate) fn a_tracked_update_that_panics_marks_the_fields_it_borrowed() {
    let (mut laid, graph, writer) = runtime();
    let form = graph.model(Form::default());
    let of_name = ReadsWith::new(move |ctx| {
        let _ = form.name().get(ctx);
    });
    let of_agree = ReadsWith::new(move |ctx| {
        let _ = form.agree().get(ctx);
    });
    let readers = [&of_name, &of_agree];
    mount_readers(&mut laid, &readers);

    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        writer.write(|ctx| {
            form.update(ctx, |form| {
                form.set(Form::FIELD_NAME, "Ada".to_owned());
                panic!("an authored update failure");
            })
        })
    }));
    assert!(failure.is_err(), "the update's panic resumes");
    assert_eq!(
        form.peek(&graph, |form| form.name.clone()),
        Ok("Ada".to_owned())
    );
    laid.pump_for(FRAME);
    assert_eq!(
        builds_of(&readers),
        [2, 1],
        "the borrowed field alone was marked"
    );
}

/// A view input that reads a value and cannot write it.
#[derive(Clone, StatelessView)]
struct Greeting {
    name: flui_view::ReadSignal<String>,
}

thread_local! {
    static GREETINGS: Cell<u32> = const { Cell::new(0) };
}

impl StatelessView for Greeting {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        GREETINGS.with(|builds| builds.set(builds.get() + 1));
        let _ = self.name.get(ctx);
        Leaf
    }
}

/// Builds a [`Greeting`] of the field `pick` names, made again in each build.
#[derive(Clone, StatefulView)]
struct GreetingPage {
    form: flui_view::Model<Form>,
    pick: Signal<bool>,
}

struct GreetingPageState;

impl StatefulView for GreetingPage {
    type State = GreetingPageState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        GreetingPageState
    }
}

impl ViewState<GreetingPage> for GreetingPageState {
    fn build(&self, view: &GreetingPage, ctx: &dyn BuildContext) -> impl IntoView {
        let field = if view.pick.get(ctx) {
            view.form.email()
        } else {
            view.form.name()
        };
        Greeting { name: field.into() }
    }
}

/// A field and a read signal compare by the slot and the fields they name: the same field made
/// twice is equal, another field of the model and the same field of another model are not, and
/// a widget given the same field again is not built.
pub(crate) fn a_field_and_a_read_signal_compare_by_slot_and_field() {
    use flui_view::{ReadSignal, ViewValue as _};

    let (mut laid, graph, writer) = runtime();
    let form = graph.model(Form::default());
    let other = graph.model(Form::default());
    assert_eq!(form.name(), form.field(Form::FIELD_NAME));
    assert_ne!(form.name(), form.email());
    assert_ne!(form.name(), other.name());
    assert!(form.name().same(&form.name()));
    assert!(!form.name().same(&other.name()));
    let read = |field: flui_view::Field<Form, String>| ReadSignal::from(field);
    assert_eq!(read(form.name()), read(form.name()));
    assert_ne!(read(form.name()), read(form.email()));
    assert_ne!(read(form.name()), read(other.name()));
    let signal = graph.signal(String::new());
    assert_eq!(ReadSignal::from(signal), ReadSignal::from(signal));
    assert!(ReadSignal::from(signal).same(&ReadSignal::from(signal)));
    assert_ne!(
        ReadSignal::from(signal),
        ReadSignal::from(graph.signal(String::new()))
    );

    GREETINGS.with(|builds| builds.set(0));
    let pick = graph.signal(false);
    laid.pump_widget(GreetingPage { form, pick });
    laid.pump_for(FRAME);
    assert_eq!(GREETINGS.with(Cell::get), 1);
    // The page builds again and hands its child the same field.
    writer.write(|ctx| pick.set(ctx, false)).expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        GREETINGS.with(Cell::get),
        1,
        "the same field again builds nothing"
    );
    writer.write(|ctx| pick.set(ctx, true)).expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        GREETINGS.with(Cell::get),
        2,
        "another field builds the widget"
    );
}

/// A field that is not compared, a handle in a model.
#[derive(Clone)]
struct Opaque;

#[derive(Clone, Observable)]
struct Session {
    count: u32,
    #[observable(uncompared)]
    handle: Opaque,
}

/// A field marked `uncompared` counts as changed in every comparison, and the compared field
/// beside it only when it changed.
pub(crate) fn an_uncompared_field_counts_as_changed_in_every_comparison() {
    let session = Session {
        count: 1,
        handle: Opaque,
    };
    let same = session.clone();
    assert_eq!(same.changed_fields(&session), Session::FIELD_HANDLE.mask());
    let counted = Session {
        count: 2,
        handle: Opaque,
    };
    assert_eq!(
        counted.changed_fields(&session),
        Session::FIELD_HANDLE
            .mask()
            .union(Session::FIELD_COUNT.mask())
    );
}

mod visibility {
    use flui_view::Observable;

    /// A public model with a field private to this module.
    #[derive(Clone, PartialEq, Observable)]
    pub(crate) struct Account {
        pub(crate) name: String,
        secret: u32,
    }

    impl Account {
        pub(crate) const fn new() -> Self {
            Self {
                name: String::new(),
                secret: 7,
            }
        }
    }
}

/// A method named as the private field: were the derive's trait to name it too, the call
/// below would be ambiguous.
trait Secret {
    fn secret(self) -> &'static str;
}

impl Secret for flui_view::Model<visibility::Account> {
    fn secret(self) -> &'static str {
        "the test's own"
    }
}

/// A field less visible than its struct has its constant and no method of `<Type>Fields`, whose
/// methods are as visible as the trait.
pub(crate) fn a_field_less_visible_than_its_struct_has_its_constant_alone() {
    use visibility::AccountFields as _;

    let (_laid, graph, _writer) = runtime();
    let account = graph.model(visibility::Account::new());
    assert_eq!(
        account.name(),
        account.field(visibility::Account::FIELD_NAME)
    );
    assert_eq!(account.secret(), "the test's own");
}

/// A struct with a field of every name `Model` already answers.
#[derive(Clone, Debug, PartialEq, Hash, Observable)]
#[allow(
    clippy::struct_field_names,
    reason = "every name the derive passes over"
)]
struct Clashing {
    field: u8,
    read: u8,
    with: u8,
    peek: u8,
    detach: u8,
    try_read: u8,
    try_with: u8,
    slot: u8,
    set: u8,
    update: u8,
    set_if_changed: u8,
    same: u8,
    clone: u8,
    clone_from: u8,
    eq: u8,
    ne: u8,
    fmt: u8,
    hash: u8,
    into: u8,
    try_into: u8,
    borrow: u8,
    borrow_mut: u8,
    to_owned: u8,
    clone_into: u8,
    type_id: u8,
    plain: u8,
}

/// A field named as a method of its model has its constant alone: every method keeps its own
/// meaning with the prelude and `<Type>Fields` imported, and a field of another name has its
/// method.
#[allow(
    clippy::redundant_clone,
    clippy::clone_on_copy,
    clippy::useless_conversion,
    clippy::implicit_clone,
    reason = "each method is called by its own meaning"
)]
pub(crate) fn a_field_named_as_a_method_of_its_model_has_its_constant_alone() {
    use std::borrow::{Borrow as _, BorrowMut as _};
    use std::hash::{Hash as _, Hasher as _};

    use ClashingFields as _;
    use flui_view::ViewValue as _;

    let (mut laid, graph, writer) = runtime();
    let value = Clashing {
        field: 1,
        read: 2,
        with: 3,
        peek: 4,
        detach: 5,
        try_read: 6,
        try_with: 7,
        slot: 8,
        set: 9,
        update: 10,
        set_if_changed: 11,
        same: 12,
        clone: 13,
        clone_from: 14,
        eq: 15,
        ne: 16,
        fmt: 17,
        hash: 18,
        into: 19,
        try_into: 20,
        borrow: 21,
        borrow_mut: 22,
        to_owned: 23,
        clone_into: 24,
        type_id: 25,
        plain: 26,
    };
    let mut model = graph.model(value.clone());
    let plain = model.plain();
    assert_eq!(plain, model.field(Clashing::FIELD_PLAIN));
    assert_eq!(
        model.field(Clashing::FIELD_TYPE_ID).peek(&graph, |v| *v),
        Ok(25)
    );
    assert_eq!(model.peek(&graph, |m| m.read), Ok(2));
    assert_eq!(model.detach().attach(), model);
    assert_eq!(model.slot(), model.detach().slot());
    assert!(model.same(&model.clone()));
    assert!(model.eq(&model) && !model.ne(&model));
    let mut copy = model;
    copy.clone_from(&model);
    assert_eq!(format!("{model:?}"), format!("{copy:?}"));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    let _ = hasher.finish();
    let read: flui_view::ReadSignal<u8> = plain.into();
    assert_eq!(read, plain.into());
    let _: Result<flui_view::Model<Clashing>, _> = model.try_into();
    let _: &flui_view::Model<Clashing> = model.borrow();
    let _: &mut flui_view::Model<Clashing> = model.borrow_mut();
    let owned = model.to_owned();
    let mut into = owned;
    owned.clone_into(&mut into);
    assert_eq!(
        std::any::Any::type_id(&model),
        std::any::TypeId::of::<flui_view::Model<Clashing>>()
    );

    let reader = ReadsWith::new(move |ctx| {
        let _ = model.read(ctx, |fields| *fields.get(Clashing::FIELD_SAME));
        let _ = model.with(ctx, |m| m.with);
        let _ = model.try_read(ctx, |fields| *fields.get(Clashing::FIELD_FIELD));
        let _ = model.try_with(ctx, |m| m.try_with);
    });
    mount_readers(&mut laid, &[&reader]);
    writer
        .write(|ctx| {
            model.set(ctx, value.clone())?;
            model.update(ctx, |m| m.set(Clashing::FIELD_SET, 0))?;
            model.set_if_changed(ctx, value.clone()).map(drop)
        })
        .expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        reader.builds(),
        2,
        "the writes woke the reader of the whole"
    );
}

/// A write of a field no read names, while another field of the model is read, stores its
/// value and does nothing else: no frame, the build premise unmoved, no pending build work.
pub(crate) fn a_field_write_no_reader_names_asks_for_no_frame() {
    let (mut laid, graph, writer) = runtime();
    let form = graph.model(Form::default());
    let of_name = ReadsWith::new(move |ctx| {
        let _ = form.name().get(ctx);
    });
    mount_readers(&mut laid, &[&of_name]);
    let counted = count_frames(&mut laid);
    let premise = laid.with_build_owner_mut(|owner| owner.build_premise());
    writer
        .write(|ctx| form.email().set(ctx, "a@b".to_owned()))
        .expect("live");
    assert_eq!(
        frames(&counted),
        0,
        "a write of a field nobody reads asks for no frame"
    );
    laid.with_build_owner_mut(|owner| {
        assert!(
            owner.accepts_build_premise(&premise),
            "the build premise did not move"
        );
        assert!(!owner.has_dirty_elements(), "no pending build work");
    });
    assert_eq!(
        form.peek(&graph, |form| form.email.clone()),
        Ok("a@b".to_owned())
    );
}

/// The fields a source counts as read are exact only after a fan-out: the first write to a field
/// whose last reader left, while another field is still read, asks for one frame in which nobody
/// builds, and the next asks for none.
pub(crate) fn a_field_whose_last_reader_left_costs_one_frame_and_then_none() {
    let (mut laid, graph, writer) = runtime();
    let form = graph.model(Form::default());
    let stop = graph.signal(false);
    let of_name = ReadsWith::new(move |ctx| {
        if !stop.get(ctx) {
            let _ = form.name().get(ctx);
        }
    });
    let of_email = ReadsWith::new(move |ctx| {
        let _ = form.email().get(ctx);
    });
    let readers = [&of_name, &of_email];
    mount_readers(&mut laid, &readers);
    writer.write(|ctx| stop.set(ctx, true)).expect("live");
    laid.pump_for(FRAME);
    assert_eq!(
        builds_of(&readers),
        [2, 1],
        "the name's reader stopped reading it"
    );

    let counted = count_frames(&mut laid);
    writer
        .write(|ctx| form.name().set(ctx, "Ada".to_owned()))
        .expect("live");
    assert_eq!(frames(&counted), 1, "the first write asks for one frame");
    laid.pump_for(FRAME);
    assert_eq!(builds_of(&readers), [2, 1], "in which nobody builds");

    writer
        .write(|ctx| form.name().set(ctx, "Grace".to_owned()))
        .expect("live");
    assert_eq!(frames(&counted), 1, "the next asks for none");
    laid.with_build_owner_mut(|owner| assert!(!owner.has_dirty_elements()));
}
