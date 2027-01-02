//! Perf scenarios of the element tree: what a build costs, counted rather than
//! timed (ADR-0396 §5).
//!
//! The tree is the view layer's own shape with nothing of a catalog in it: a
//! column of rows, each row a stateful element over one leaf whose render
//! object a rebuild leaves alone, so a frame's layout and paint stay out of
//! what a scenario's change costs. A frame is one a [`Tester`] presents for a
//! window with no agent ([`Tester::mount_unobserved`]), after a pump or a
//! replacement of its root: what an application runs, without text or a
//! catalog widget.
//!
//! Each `perf_scaling_` scenario makes the same change, frame after frame, on
//! a tree of 500 rows and on one of 5 000, and holds both windows with
//! `Baselines::hold_scaling`: the window's work counters equal on both
//! trees and held in both files, equal heap counts, and instructions within
//! 5% when `perf.yml`'s `perf-gates` job counts them (ADR-0396 §3). A build whose
//! cost grows with elements it does not touch fails there, though its counts
//! of elements rebuilt stay put. The mount scenario holds the cost of replacing a leaf with a
//! tree of 1 000 rows.
//!
//! The counts are held to one file per scenario in
//! `crates/flui-view/perf/baseline/` as `FLUI_PERF_BASELINE` says; the header
//! of `flui-widgets`' `perf` target says how CI checks and blesses them.
//!
//! A target of its own, not a module of `tests/main.rs`: it installs the
//! kit's counting global allocator and reads the environment. The flush
//! registry's settle is held to zero allocations here too, since only this
//! target counts the heap.

// A scenario's `perf::Held` writes a bless when it drops; `let _ =` would
// drop it before the scenario's assertions run.
#![deny(let_underscore_drop)]

use flui_rendering::layout::Mounted;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Waker};
use std::time::{Duration, Instant};

use flui_foundation::testing::CountingWaker;
use flui_objects::{RenderFlex, RenderSizedBox};
use flui_platform::testing::MemoryStorage;
use flui_platform::{Storage, StorageName, WriteMode};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_testing::FrameReport;
use flui_testing::heap::{CountingAllocator, HeapCounts};
use flui_testing::perf::{Baselines, Cost, Held, measure};
use flui_testing::scenario::{Headless, TestWindow, Tester, Unobserved};
use flui_testing::widgets::SharedSignal;
use flui_view::__runtime::{FlushHost, OwnerNotify};
use flui_view::element::{ElementKind, ItemBuilder};
use flui_view::persist::Revision;
use flui_view::testing::lazy_page::LazyPage;
use flui_view::testing::lazy_window::{LazyWindow, lazy_window};
use flui_view::{
    BoxedView, BuildContext, BuildContextExt as _, InheritedView, IntoView, KeepAliveHandle,
    KeepAliveLease, LifecycleContext, Provided, ProvidedValue, RenderObjectContext, RenderView,
    Signal, SignalWriteExt as _, StatefulView, StatelessView, View, ViewExt as _, ViewState,
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Every scenario that may hold a file, kept sorted.
const SCENARIOS: &[&str] = &[
    "clean_frame_10000_readers",
    "clean_frame_100_readers",
    "equal_write_compared_large",
    "equal_write_compared_small",
    "equal_write_large",
    "equal_write_small",
    "inherited_change_large",
    "inherited_change_small",
    "lazy_list_settled_pass",
    "mount_1000_rows",
    "published_change_large",
    "published_change_small",
    "rebuild_one_large",
    "rebuild_one_small",
    "release_under_10000_reads",
    "release_under_100_reads",
    "signal_write_600_readers",
    "signal_write_6_readers",
];

/// This target's baseline files.
fn baselines() -> Baselines {
    Baselines::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("perf/baseline"),
        SCENARIOS,
    )
}

/// The directory holds a file for each scenario of [`SCENARIOS`] and no other,
/// and each one parses.
#[test]
fn every_baseline_file_is_a_scenario() {
    baselines().assert_files_are_scenarios();
}

/// The rows of the small and the large tree of a `perf_scaling_` scenario.
const SCALING_ROWS: [usize; 2] = [500, 5_000];

/// The changed frames a `perf_scaling_` window holds.
const SCALING_FRAMES: u32 = 8;

/// The rows of the inherited scenario that depend on the provider above them.
const DEPENDENTS: usize = 10;

type UnobservedTester = Tester<Headless<Unobserved>>;

/// Stacks its children top to bottom.
#[derive(Clone)]
struct Column {
    children: Vec<BoxedView>,
}

impl RenderView for Column {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderFlex>;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        Mounted::new(RenderFlex::column())
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.children.iter().for_each(visitor);
    }
}

impl View for Column {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A box of fixed size and no height, the same whatever built it: a rebuild
/// of its parent updates it and asks nothing of layout or paint.
#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::fixed(10.0, 0.0)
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
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// One row: a stateful element over a [`Leaf`]. A row given a signal reads it
/// in its build, so a write to it rebuilds this row alone.
#[derive(Clone, StatefulView)]
struct Row {
    value: Option<SharedSignal<u32>>,
}

struct RowState {
    value: Option<Signal<u32>>,
}

impl StatefulView for Row {
    type State = RowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        RowState {
            value: self.value.as_ref().map(|value| value.bind(ctx)),
        }
    }
}

impl ViewState<Row> for RowState {
    fn build(&self, _view: &Row, ctx: &dyn BuildContext) -> impl IntoView {
        // The read subscribes this element; the leaf is the same whatever the
        // value, so a write costs this row's build and the leaf's update.
        if let Some(value) = &self.value {
            value.with(ctx, |_| ());
        }
        Leaf
    }
}

/// A row that depends on the [`Shade`] above it, so a change of the shade
/// rebuilds it.
#[derive(Clone, StatelessView)]
struct Dependent;

impl StatelessView for Dependent {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        assert!(
            ctx.depend_on::<Shade, _>(|_| ()).is_some(),
            "a Shade is above every dependent row"
        );
        Leaf
    }
}

/// The value a [`Dependent`] row depends on.
#[derive(Clone)]
struct Shade {
    value: u32,
    child: BoxedView,
}

impl InheritedView for Shade {
    type Data = u32;

    fn data(&self) -> &Self::Data {
        &self.value
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.value != old.value
    }
}

impl View for Shade {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::inherited(self)
    }
}

/// Provides a [`Shade`] read from a signal over a child built once: each
/// rebuild hands the provider the same child view, so the subtree below it
/// is kept as it is and only the rows that depend on the shade rebuild.
#[derive(Clone, StatefulView)]
struct ShadeHost {
    value: SharedSignal<u32>,
    child: BoxedView,
}

struct ShadeHostState {
    value: Signal<u32>,
}

impl StatefulView for ShadeHost {
    type State = ShadeHostState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ShadeHostState {
            value: self.value.bind(ctx),
        }
    }
}

impl ViewState<ShadeHost> for ShadeHostState {
    fn build(&self, view: &ShadeHost, ctx: &dyn BuildContext) -> impl IntoView {
        Shade {
            value: self.value.get(ctx),
            child: view.child.clone(),
        }
    }
}

/// A column of `rows` rows; the middle one reads `changed`.
fn rows(rows: usize, changed: Option<&SharedSignal<u32>>) -> Column {
    Column {
        children: (0..rows)
            .map(|index| {
                Row {
                    value: changed.filter(|_| index == rows / 2).cloned(),
                }
                .boxed()
            })
            .collect::<Vec<BoxedView>>(),
    }
}

/// A [`ShadeHost`] column of `rows` rows, [`DEPENDENTS`] of them spread through
/// it depending on the shade. `rows` is a multiple of [`DEPENDENTS`], as both
/// of [`SCALING_ROWS`] are, so exactly that many depend.
fn shaded_rows(rows: usize, shade: &SharedSignal<u32>) -> ShadeHost {
    assert!(
        rows.is_multiple_of(DEPENDENTS) && rows > 0,
        "BUG: {rows} rows hold no whole spacing of {DEPENDENTS} dependents"
    );
    let spacing = rows / DEPENDENTS;
    ShadeHost {
        value: shade.clone(),
        child: Column {
            children: (0..rows)
                .map(|index| {
                    if index % spacing == 0 {
                        Dependent.boxed()
                    } else {
                        Row { value: None }.boxed()
                    }
                })
                .collect::<Vec<BoxedView>>(),
        }
        .boxed(),
    }
}

/// The value a [`Reader`] row depends on, published by a [`Publisher`].
struct Tint(u32);

impl ProvidedValue for Tint {
    fn update_should_notify(&self, old: &Self) -> bool {
        self.0 != old.0
    }
}

/// A second value a [`Publisher`] publishes beside its [`Tint`].
struct Grain(u32);

impl ProvidedValue for Grain {
    fn update_should_notify(&self, old: &Self) -> bool {
        self.0 != old.0
    }
}

/// A row that depends on the [`Tint`] above it, so a change of the tint
/// rebuilds it.
#[derive(Clone, StatelessView)]
struct Reader;

impl StatelessView for Reader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        assert!(
            ctx.depend_on::<Tint, _>(|_| ()).is_some(),
            "a Tint is above every reader row"
        );
        Leaf
    }
}

/// Publishes a [`Tint`] and a [`Grain`] read from a signal from its own
/// element, over a child built once: each rebuild publishes new values of the
/// same two types and hands back the same child, so only the rows that read
/// the tint rebuild.
#[derive(Clone, StatefulView)]
struct Publisher {
    value: SharedSignal<u32>,
    child: BoxedView,
}

struct PublisherState {
    value: Signal<u32>,
}

impl StatefulView for Publisher {
    type State = PublisherState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PublisherState {
            value: self.value.bind(ctx),
        }
    }
}

impl ViewState<Publisher> for PublisherState {
    fn build(&self, view: &Publisher, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }

    fn provide(&self, _view: &Publisher, ctx: &dyn BuildContext, values: &mut Provided<'_>) {
        let value = self.value.get(ctx);
        values.value(Tint(value));
        // A second type no row reads, so a rebuild fills both spare slots.
        values.value(Grain(value));
    }
}

/// A [`Publisher`] column of `rows` rows, [`DEPENDENTS`] of them spread
/// through it reading the tint, as [`shaded_rows`] spreads its dependents.
fn tinted_rows(rows: usize, tint: &SharedSignal<u32>) -> Publisher {
    let spacing = rows / DEPENDENTS;
    Publisher {
        value: tint.clone(),
        child: Column {
            children: (0..rows)
                .map(|index| {
                    if index % spacing == 0 {
                        Reader.boxed()
                    } else {
                        Row { value: None }.boxed()
                    }
                })
                .collect::<Vec<BoxedView>>(),
        }
        .boxed(),
    }
}

/// Writes [`SCALING_FRAMES`] values to `signal`, one per frame, after two warm
/// frames, and returns what the last measured frame did, what the window did
/// and what it cost.
fn change_cost(
    t: &mut UnobservedTester,
    signal: &SharedSignal<u32>,
) -> (FrameReport, FrameReport, Cost) {
    for value in 1..=2 {
        signal.set(value);
        t.pump();
    }
    let measured = t.measure(|t| {
        for value in 3..3 + SCALING_FRAMES {
            signal.set(value);
            t.pump();
        }
    });
    let window = measured
        .report()
        .expect("the tester's window has a host at both ends")
        .clone();
    (t.frame().report().clone(), window, measured.cost())
}

/// Runs `cost` on the small and the large tree, holds both windows with their
/// work counters, which the hold asserts equal, and asserts that the last
/// frame's whole report, with the rebuilds by reason and the pipeline's
/// steps no file holds, is equal too.
fn hold_on_both_sizes(
    small_name: &str,
    large_name: &str,
    cost: impl Fn(usize) -> (FrameReport, FrameReport, Cost),
) -> ([Held; 2], FrameReport) {
    let [small_rows, large_rows] = SCALING_ROWS;
    let (small_work, small_window, small) = cost(small_rows);
    let (large_work, large_window, large) = cost(large_rows);
    let held = baselines().hold_scaling(
        (small_name, &small_window.counters(), &small),
        (large_name, &large_window.counters(), &large),
    );
    assert_eq!(
        small_work, large_work,
        "the change does the same work over {small_rows} rows as over {large_rows}"
    );
    (held, small_work)
}

/// One row's signal changes: that row rebuilds and updates its leaf, and
/// nothing else builds, lays out or paints. The same over 500 rows as over
/// 5 000.
#[test]
fn perf_scaling_a_rebuild_of_one_element_costs_the_same_on_any_tree_size() {
    let (_held, work) = hold_on_both_sizes("rebuild_one_small", "rebuild_one_large", |count| {
        let changed = SharedSignal::new(0);
        let mut t = Tester::mount_unobserved(rows(count, Some(&changed)), TestWindow::default());
        let measured = change_cost(&mut t, &changed);
        t.finish();
        measured
    });
    assert_eq!(
        work.build.elements_built, 2,
        "the changed row and the leaf it updates"
    );
    assert_eq!(work.build.builds_run, 2, "each of the two, once");
    assert_eq!(
        work.pipeline.nodes_laid_out, 0,
        "a leaf left alone lays nothing out"
    );
    assert_eq!(
        work.pipeline.nodes_painted, 0,
        "a leaf left alone paints nothing"
    );
}

/// The shade above the rows changes: its host rebuilds, the provider tells the
/// rows that depend on it, and those rebuild; the rows that do not, and the
/// column between them, are kept. The same over 500 rows as over 5 000.
#[test]
fn perf_scaling_an_inherited_change_rebuilds_only_its_dependents() {
    let (_held, work) = hold_on_both_sizes(
        "inherited_change_small",
        "inherited_change_large",
        |count| {
            let shade = SharedSignal::new(0);
            let mut t = Tester::mount_unobserved(shaded_rows(count, &shade), TestWindow::default());
            let measured = change_cost(&mut t, &shade);
            t.finish();
            measured
        },
    );
    assert_eq!(
        work.build.elements_built,
        2 + 2 * DEPENDENTS,
        "the shade's host, the provider, and each dependent row and its leaf"
    );
    assert_eq!(
        work.build.builds_run,
        2 + 2 * DEPENDENTS,
        "each of them, once"
    );
    assert_eq!(
        work.pipeline.nodes_laid_out, 0,
        "leaves left alone lay nothing out"
    );
    assert_eq!(
        work.pipeline.nodes_painted, 0,
        "leaves left alone paint nothing"
    );
}

/// The tint a stateful element publishes changes: the element rebuilds, its
/// new value takes the slot the value before it left, and the rows that read
/// it rebuild; the rows that do not, and the column between them, are kept.
/// The same over 500 rows as over 5 000, and a commit of a value of a type
/// already published allocates nothing for it.
#[test]
fn perf_scaling_a_published_value_change_rebuilds_only_its_readers() {
    let (_held, work) = hold_on_both_sizes(
        "published_change_small",
        "published_change_large",
        |count| {
            let tint = SharedSignal::new(0);
            let mut t = Tester::mount_unobserved(tinted_rows(count, &tint), TestWindow::default());
            let measured = change_cost(&mut t, &tint);
            t.finish();
            measured
        },
    );
    assert_eq!(
        work.build.elements_built,
        1 + 2 * DEPENDENTS,
        "the publisher, and each reader row and its leaf"
    );
    assert_eq!(
        work.build.builds_run,
        1 + 2 * DEPENDENTS,
        "each of them, once"
    );
    assert_eq!(
        work.pipeline.nodes_laid_out, 0,
        "leaves left alone lay nothing out"
    );
}

/// Writes the value `signal` already holds, one write a frame, after two warm
/// frames, through `set` or, with `compared`, through `set_if_changed`; returns
/// what the last measured frame did, what the window did and what it cost.
fn equal_write_cost(
    t: &mut UnobservedTester,
    signal: &SharedSignal<u32>,
    compared: bool,
) -> (FrameReport, FrameReport, Cost) {
    let write = |signal: &SharedSignal<u32>| {
        if compared {
            assert!(
                !signal.set_if_changed(signal.value()),
                "an equal value is not written"
            );
        } else {
            signal.set(signal.value());
        }
    };
    for _ in 0..2 {
        write(signal);
        t.pump();
    }
    let measured = t.measure(|t| {
        for _ in 0..SCALING_FRAMES {
            write(signal);
            t.pump();
        }
    });
    let window = measured
        .report()
        .expect("the tester's window has a host at both ends")
        .clone();
    (t.frame().report().clone(), window, measured.cost())
}

/// A row's signal is written the value it already holds, through `set`. The
/// write marks its readers whatever the value (`SignalWriteExt::set`, as
/// Flutter 3.50.1's `setState` marks its element dirty without comparing,
/// `packages/flutter/lib/src/widgets/framework.dart:1223`), so
/// the row rebuilds and updates its leaf as for a real change: what an equal
/// write costs is that row's build, the same over 500 rows as over 5 000, not
/// a walk of the tree.
#[test]
fn perf_scaling_an_equal_write_rebuilds_its_reader_alone() {
    let (_held, work) = hold_on_both_sizes("equal_write_small", "equal_write_large", |count| {
        let value = SharedSignal::new(0);
        let mut t = Tester::mount_unobserved(rows(count, Some(&value)), TestWindow::default());
        let measured = equal_write_cost(&mut t, &value, false);
        t.finish();
        measured
    });
    assert_eq!(
        work.build.elements_built, 2,
        "the row that reads the signal and the leaf it updates"
    );
    assert_eq!(work.pipeline.nodes_laid_out, 0, "{work:#?}");
    assert_eq!(work.pipeline.nodes_painted, 0, "{work:#?}");
}

/// The same equal write through `set_if_changed`, as Flutter 3.50.1's
/// `ValueNotifier.value` skips an equal value (its `change_notifier_test.dart`,
/// "Value notifier"), compared by the type's `PartialEq` rather than Dart's
/// default identity: the comparison finds the
/// value unchanged and marks nobody, so no element builds.
#[test]
fn perf_scaling_an_equal_write_compared_first_builds_nothing() {
    let (_held, work) = hold_on_both_sizes(
        "equal_write_compared_small",
        "equal_write_compared_large",
        |count| {
            let value = SharedSignal::new(0);
            let mut t = Tester::mount_unobserved(rows(count, Some(&value)), TestWindow::default());
            let measured = equal_write_cost(&mut t, &value, true);
            t.finish();
            measured
        },
    );
    assert_eq!(work.build.elements_built, 0, "{work:#?}");
    assert_eq!(work.build.builds_run, 0, "{work:#?}");
}

/// A leaf replaced by a column of 1 000 rows: every row's element mounts and
/// builds, and the frame lays out and paints the new tree.
#[test]
fn perf_mounting_1000_rows() {
    let mut t = Tester::mount_unobserved(Leaf, TestWindow::default());
    let tree = rows(1_000, None);
    let cost = t.measure(|t| t.replace_root(tree)).cost();
    let work = t.frame().report().clone();
    let _held = baselines().hold_measured("mount_1000_rows", &work.counters(), &cost);
    assert_eq!(
        work.build.elements_built, 2_002,
        "the root that takes the new view, the column, and each row and its leaf"
    );
    t.finish();
}

/// An owner turn settles the flush registry while a document's
/// `FlushChanged` is still pending: the settle asks the heap for nothing,
/// and the waiter it keeps is the one the next finished write wakes.
#[test]
fn settling_the_flush_registry_with_a_pending_waiter_asks_the_heap_for_nothing() {
    let host = FlushHost::new(Box::new(Err), OwnerNotify::new(|_| Ok(())));
    let registry = host.registry();
    let woken = CountingWaker::new().shared();
    let waker = Waker::from(Arc::clone(&woken));
    let mut ctx = Context::from_waker(&waker);
    let mut changed = std::pin::pin!(registry.changed());
    assert!(changed.as_mut().poll(&mut ctx).is_pending());

    let (idle, idle_wakers) = HeapCounts::during(|| host.settle());

    let storage: Arc<dyn Storage> = Arc::new(MemoryStorage::new());
    registry
        .publisher(StorageName::from_static("notes"), storage)
        .publish(Arc::from(&b"one"[..]), WriteMode::Replace, Revision::NONE);
    let report = host.flush_within(Instant::now() + Duration::from_secs(5));
    let after_write = host.settle();

    assert_eq!(idle.allocations, 0, "a settle that wakes nothing: {idle:?}");
    assert!(
        idle_wakers.is_empty(),
        "nothing finished before the first settle"
    );
    assert!(
        report.is_complete(),
        "the flush wrote the value: {report:?}"
    );
    assert_eq!(
        after_write.len(),
        1,
        "the waiter kept across the idle settle is returned once"
    );
    for waker in after_write {
        waker.wake();
    }
    assert_eq!(woken.count(), 1);
    assert!(changed.as_mut().poll(&mut ctx).is_ready());
}

#[derive(Clone, StatefulView)]
struct ManySignalReader {
    trigger: SharedSignal<u32>,
    extras: Vec<SharedSignal<u32>>,
}

struct ManySignalReaderState {
    trigger: Signal<u32>,
    extras: Vec<Signal<u32>>,
}

impl StatefulView for ManySignalReader {
    type State = ManySignalReaderState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ManySignalReaderState {
            trigger: self.trigger.bind(ctx),
            extras: self.extras.iter().map(|s| s.bind(ctx)).collect(),
        }
    }
}

impl ViewState<ManySignalReader> for ManySignalReaderState {
    fn build(&self, _view: &ManySignalReader, ctx: &dyn BuildContext) -> impl IntoView {
        self.trigger.with(ctx, |_| ());
        for signal in &self.extras {
            signal.with(ctx, |_| ());
        }
        Leaf
    }
}

#[test]
fn clean_frame_with_live_layout_builder_asks_the_heap_for_nothing() {
    use flui_view::element::LayoutBuilder;

    let trigger_plain = SharedSignal::new(0_u32);
    let plain = Column {
        children: vec![
            Row {
                value: Some(trigger_plain.clone()),
            }
            .boxed(),
            Leaf.boxed(),
        ],
    };
    let mut t_plain = Tester::mount_unobserved(plain, TestWindow::default());
    trigger_plain.set(1);
    t_plain.pump();
    let (plain_counts, ()) = HeapCounts::during(|| {
        trigger_plain.set(2);
        t_plain.pump();
    });
    t_plain.finish();

    let trigger_builder = SharedSignal::new(0_u32);
    let with_builder = Column {
        children: vec![
            Row {
                value: Some(trigger_builder.clone()),
            }
            .boxed(),
            LayoutBuilder::new(|_ctx, _constraints| Leaf).boxed(),
        ],
    };
    let mut t_builder = Tester::mount_unobserved(with_builder, TestWindow::default());
    trigger_builder.set(1);
    t_builder.pump();
    let (builder_counts, ()) = HeapCounts::during(|| {
        trigger_builder.set(2);
        t_builder.pump();
    });
    t_builder.finish();

    assert_eq!(
        builder_counts.allocations, plain_counts.allocations,
        "a clean live LayoutBuilder must allocate 0 extra heap blocks during frame pump: builder={builder_counts:?} vs plain={plain_counts:?}"
    );
}

#[test]
fn rebuilding_element_with_unchanged_signal_dependencies_asks_the_heap_for_nothing() {
    let trigger_one = SharedSignal::new(0_u32);
    let mut t_one = Tester::mount_unobserved(
        Row {
            value: Some(trigger_one.clone()),
        },
        TestWindow::default(),
    );
    trigger_one.set(1);
    t_one.pump();
    trigger_one.set(2);
    t_one.pump();
    let (one_counts, ()) = HeapCounts::during(|| {
        trigger_one.set(3);
        t_one.pump();
    });
    t_one.finish();

    let trigger_many = SharedSignal::new(0_u32);
    let extras: Vec<SharedSignal<u32>> = (0..8).map(SharedSignal::new).collect();
    let mut t_many = Tester::mount_unobserved(
        ManySignalReader {
            trigger: trigger_many.clone(),
            extras,
        },
        TestWindow::default(),
    );
    trigger_many.set(1);
    t_many.pump();
    trigger_many.set(2);
    t_many.pump();
    let (many_counts, ()) = HeapCounts::during(|| {
        trigger_many.set(3);
        t_many.pump();
    });
    t_many.finish();

    assert_eq!(
        many_counts.allocations, one_counts.allocations,
        "rebuilding an element with 9 unchanged signal dependencies must allocate no more than 1 signal: many={many_counts:?} vs one={one_counts:?}"
    );
}

/// The rows a settled list has; past them its builder declines.
const LAZY_ROWS: usize = 24;

/// A lazy row that lends the test the capability to hold it.
#[derive(Clone)]
struct HeldRow {
    handles: Rc<RefCell<Vec<KeepAliveHandle>>>,
}

impl StatefulView for HeldRow {
    type State = HeldRowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> HeldRowState {
        self.handles.borrow_mut().push(ctx.keep_alive_handle());
        HeldRowState
    }
}

struct HeldRowState;

impl ViewState<HeldRow> for HeldRowState {
    fn build(&self, _view: &HeldRow, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf.boxed()
    }
}

impl View for HeldRow {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

/// A page of one lazy list whose window stands at rows 8 to 24, with three leases on the rows
/// before it, one of them a pin, and `declined` more rows asked for that the builder has not.
fn settled_lazy_page(declined: usize) -> (LazyPage, Vec<KeepAliveLease>) {
    let handles = Rc::new(RefCell::new(Vec::new()));
    let row = HeldRow {
        handles: Rc::clone(&handles),
    };
    let builder: ItemBuilder<usize> =
        Rc::new(move |index| (index < LAZY_ROWS).then(|| row.clone().boxed()));
    let list = |window| {
        let count = LAZY_ROWS + declined;
        vec![lazy_window(window, count, Rc::clone(&builder)).boxed()]
    };
    let mut page = LazyPage::new(list(LazyWindow::new(0..8)));
    page.frame();
    let leases = {
        let handles = handles.borrow();
        vec![handles[0].hold(), handles[2].hold(), handles[4].pin()]
    };
    page.show(list(LazyWindow::new(8..LAZY_ROWS + declined)));
    page.frame();
    let window: Vec<usize> = (8..LAZY_ROWS).collect();
    assert_eq!(page.rows(0), [&[0, 2, 4], &window[..]].concat());
    // The first passes over a window size every buffer.
    for _ in 0..4 {
        settled_lazy_pass(&mut page);
    }
    (page, leases)
}

/// A layout pass of the list and the service that takes what it states.
fn settled_lazy_pass(page: &mut LazyPage) {
    page.mark_needs_layout(0);
    page.layout();
    assert!(page.is_owed(0), "the pass stated a demand");
    assert!(!page.service(), "nothing changed");
    assert!(!page.is_owed(0));
}

/// A pass of a lazy list that changes no child, and the service that follows it, ask the heap for
/// nothing, with leases held outside the window and with rows the builder declined in it.
#[test]
fn a_settled_lazy_pass_allocates_nothing() {
    for declined in [0, 5] {
        let (mut page, _leases) = settled_lazy_page(declined);
        let (heap, ()) = HeapCounts::during(|| settled_lazy_pass(&mut page));
        assert_eq!(
            (heap.allocations, heap.reallocations),
            (0, 0),
            "with {declined} rows declined: {heap:?}"
        );
    }
}

/// The cost of that pass, held to its file.
#[test]
fn perf_a_settled_lazy_pass_is_free() {
    let (mut page, _leases) = settled_lazy_page(5);
    let ((), cost) = measure(|| settled_lazy_pass(&mut page));
    let _held = baselines().hold_measured("lazy_list_settled_pass", &[], &cost);
}

// ============================================================================
// A write marks its source (ADR-0549 §1)
// ============================================================================

/// A leaf that reads one signal and counts its builds.
#[derive(Clone, StatelessView)]
struct SignalLeaf {
    sig: Signal<u32>,
    builds: Rc<std::cell::Cell<usize>>,
}

impl StatelessView for SignalLeaf {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        let _ = self.sig.get(ctx);
        Leaf
    }
}

/// `readers` leaves that read one signal, with the frames the owner asked for counted.
struct OneSignal {
    laid: flui_testing::widgets::LaidOut,
    sig: Signal<u32>,
    writer: flui_view::WriterSource,
    builds: Rc<std::cell::Cell<usize>>,
    frames: Arc<std::sync::atomic::AtomicUsize>,
}

impl OneSignal {
    fn mount(readers: usize) -> Self {
        let mut laid =
            flui_testing::widgets::lay_out(Leaf, flui_testing::widgets::tight(100.0, 100.0));
        let (graph, writer) = laid
            .with_build_owner_mut(|owner| (owner.signal_graph().clone(), owner.writer_source()));
        let sig = graph.signal(0u32);
        let builds = Rc::new(std::cell::Cell::new(0));
        laid.pump_widget(Column {
            children: (0..readers)
                .map(|_| {
                    BoxedView::new(SignalLeaf {
                        sig,
                        builds: Rc::clone(&builds),
                    })
                })
                .collect(),
        });
        let frames = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&frames);
        laid.with_build_owner_mut(|owner| {
            owner.set_on_build_scheduled(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
        });
        laid.pump_for(Duration::from_millis(16));
        Self {
            laid,
            sig,
            writer,
            builds,
            frames,
        }
    }

    fn write(&self, value: u32) {
        self.writer
            .write(|ctx| self.sig.set(ctx, value))
            .expect("the signal is alive");
    }

    fn frames(&self) -> usize {
        self.frames.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// The writes each window of the scaling scenario makes in one turn.
const WRITES_PER_TURN: u32 = 8;

/// The cost of [`WRITES_PER_TURN`] writes to a signal of `readers` readers, in one turn, after
/// two warm turns with their frames.
fn write_cost(readers: usize) -> Cost {
    let mut mounted = OneSignal::mount(readers);
    for turn in 0..2 {
        mounted.write(turn + 1);
        mounted.laid.pump_for(Duration::from_millis(16));
    }
    let ((), cost) = measure(|| {
        for value in 0..WRITES_PER_TURN {
            mounted.write(10 + value);
        }
    });
    mounted.laid.pump_for(Duration::from_millis(16));
    cost
}

/// A write marks its source and schedules nobody, so its cost does not depend on its readers:
/// the same allocations, none, and the same instructions within `hold_scaling`'s 5% at 6 readers
/// and at 600 (ADR-0549, Targets).
#[test]
fn perf_scaling_a_write_costs_the_same_for_any_number_of_readers() {
    assert!(
        CountingAllocator::is_installed(),
        "the counts need the counting allocator"
    );
    let small = write_cost(6);
    let large = write_cost(600);
    let _baseline = baselines().hold_scaling(
        ("signal_write_6_readers", &[], &small),
        ("signal_write_600_readers", &[], &large),
    );
    for (readers, cost) in [(6, small), (600, large)] {
        assert_eq!(
            cost.heap().allocations,
            0,
            "{WRITES_PER_TURN} writes to a signal of {readers} readers allocate"
        );
    }
}

/// A burst of writes to one source in one turn asks for one frame and builds its reader once,
/// and the writes ask the heap for nothing (ADR-0549, Targets).
#[test]
fn a_thousand_writes_in_one_turn_ask_for_one_frame_and_build_once() {
    assert!(
        CountingAllocator::is_installed(),
        "the counts need the counting allocator"
    );
    let mut mounted = OneSignal::mount(1);
    mounted.write(1);
    mounted.laid.pump_for(Duration::from_millis(16));
    let (frames, builds) = (mounted.frames(), mounted.builds.get());
    let ((), cost) = measure(|| {
        for value in 0..1_000 {
            mounted.write(100 + value);
        }
    });
    assert_eq!(mounted.frames() - frames, 1, "the burst asks for one frame");
    assert_eq!(cost.heap().allocations, 0, "the writes allocate");
    mounted.laid.pump_for(Duration::from_millis(16));
    assert_eq!(
        mounted.builds.get() - builds,
        1,
        "the burst builds its reader once"
    );
}

/// A row that owns one signal and reads it, or, without `reads`, owns and reads nothing and
/// keeps a state as large.
#[derive(Clone, StatefulView)]
struct OwningRow {
    reads: bool,
}

/// The state of an [`OwningRow`]: the signal, or as many bytes of nothing.
enum OwningRowState {
    Reads(Signal<()>),
    Plain(#[allow(dead_code, reason = "as large as the signal, read by no one")] [u32; 3]),
}

impl StatefulView for OwningRow {
    type State = OwningRowState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> OwningRowState {
        if self.reads {
            OwningRowState::Reads(ctx.signal(()))
        } else {
            OwningRowState::Plain([0; 3])
        }
    }
}

impl ViewState<OwningRow> for OwningRowState {
    fn build(&self, _view: &OwningRow, ctx: &dyn BuildContext) -> impl IntoView {
        if let Self::Reads(signal) = self {
            let () = signal.get(ctx);
        }
        Leaf
    }
}

/// The bytes live after `rows` rows are mounted and the owner gave back its spare room.
fn live_bytes_of_rows(rows: usize, reads: bool) -> u64 {
    let before = HeapCounts::now();
    let mut laid = flui_testing::widgets::lay_out(Leaf, flui_testing::widgets::tight(100.0, 100.0));
    laid.pump_widget(Column {
        children: (0..rows)
            .map(|_| BoxedView::new(OwningRow { reads }))
            .collect(),
    });
    laid.pump_for(Duration::from_millis(16));
    laid.with_build_owner_mut(|owner| {
        owner.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    });
    let live = HeapCounts::now().since(before).live_bytes;
    drop(laid);
    live
}

/// The ledger keeps 48 bytes an edge and 76 a source (64 in the arena, 4 of its generation, 8
/// of its owner's links), and 8 for each element slot: a row that owns and reads its own signal
/// adds at most that, and its value's own allocation, to what a row of the same state that owns
/// and reads nothing keeps. The difference of two tree sizes leaves out every room that does not
/// grow with the rows, so a table keyed by a row would exceed it (ADR-0549, Targets).
#[test]
fn ten_thousand_rows_keep_the_ledger_within_its_bytes() {
    assert!(
        CountingAllocator::is_installed(),
        "the counts need the counting allocator"
    );
    let (small, large) = (1_000_u64, 10_000_u64);
    let per_row = |reads: bool| {
        let grew = live_bytes_of_rows(large as usize, reads)
            .wrapping_sub(live_bytes_of_rows(small as usize, reads));
        grew / (large - small)
    };
    let (reading, plain) = (per_row(true), per_row(false));
    let value = HeapCounts::during(|| {
        let value: Rc<RefCell<dyn std::any::Any>> = Rc::new(RefCell::new(()));
        std::hint::black_box(value)
    })
    .0
    .allocated_bytes;
    // Two element slots a row: the row and its leaf.
    let bar = 124 + 2 * 8 + value;
    assert!(
        reading.saturating_sub(plain) <= bar,
        "a row that owns and reads a signal keeps {reading} bytes, one that does not {plain}: \
         {} more, over the bar of {bar}",
        reading.saturating_sub(plain)
    );
}

/// `readers` mounted leaves, each reading a signal of its own.
fn clean_frame_cost(readers: usize) -> (FrameReport, Cost) {
    let mut t = Tester::mount_unobserved(
        Column {
            children: (0..readers)
                .map(|_| BoxedView::new(OwningRow { reads: true }))
                .collect(),
        },
        TestWindow::default(),
    );
    for _ in 0..2 {
        t.pump();
    }
    let measured = t.measure(|t| t.pump());
    let work = measured
        .report()
        .expect("the tester's window has a host at both ends")
        .clone();
    t.finish();
    (work, measured.cost())
}

/// A frame with no change over 10 000 mounted readers builds nothing, asks the heap for
/// nothing, and costs what it costs over 100: no pass over the readers asks whether one moved
/// (ADR-0549, Targets).
#[test]
fn perf_scaling_a_clean_frame_costs_the_same_over_any_number_of_readers() {
    assert!(
        CountingAllocator::is_installed(),
        "the counts need the counting allocator"
    );
    let (small_work, small) = clean_frame_cost(100);
    let (large_work, large) = clean_frame_cost(10_000);
    let _baseline = baselines().hold_scaling(
        ("clean_frame_100_readers", &small_work.counters(), &small),
        ("clean_frame_10000_readers", &large_work.counters(), &large),
    );
    for (work, cost) in [(&small_work, &small), (&large_work, &large)] {
        assert_eq!(work.build.elements_built, 0, "a clean frame builds nothing");
        assert_eq!(
            cost.heap().allocations,
            0,
            "a clean frame asks the heap for nothing"
        );
    }
}

/// A row that owns a signal and hands it to the totals element, which reads every row's.
#[derive(Clone, StatefulView)]
struct SourceRow {
    sources: Rc<RefCell<Vec<Signal<u32>>>>,
}

struct SourceRowState;

impl StatefulView for SourceRow {
    type State = SourceRowState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> SourceRowState {
        self.sources.borrow_mut().push(ctx.signal(0));
        SourceRowState
    }
}

impl ViewState<SourceRow> for SourceRowState {
    fn build(&self, _view: &SourceRow, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

/// Shows its row while `shown` reads true.
#[derive(Clone, StatelessView)]
struct ShownRow {
    shown: Signal<bool>,
    row: SourceRow,
}

impl StatelessView for ShownRow {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Column {
            children: if self.shown.get(ctx) {
                vec![BoxedView::new(self.row.clone())]
            } else {
                Vec::new()
            },
        }
    }
}

/// Reads every row's signal; `trigger` builds it again.
#[derive(Clone, StatelessView)]
struct Totals {
    sources: Rc<RefCell<Vec<Signal<u32>>>>,
    trigger: Signal<u32>,
}

impl StatelessView for Totals {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let _ = self.trigger.get(ctx);
        let total: u32 = self
            .sources
            .borrow()
            .iter()
            .filter_map(|source| source.try_get(ctx).ok())
            .sum();
        let _ = std::hint::black_box(total);
        Leaf
    }
}

/// The cost of the build pass that unmounts one of `rows` rows whose signals a totals element
/// reads, its work, and the tombstones the ledger holds after the totals element builds again.
/// The tree is driven by its owner alone, with no layout or paint, which a row's removal would
/// make walk the column of every row.
fn release_cost(rows: usize) -> ([(&'static str, u64); 2], Cost, usize) {
    let mut owner = flui_view::__runtime::BuildOwner::new();
    let mut tree = flui_view::__runtime::ElementTree::new();
    let pipeline =
        flui_rendering::pipeline::PipelineCell::new(flui_rendering::pipeline::PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ));
    let (graph, writer) = (owner.signal_graph().clone(), owner.writer_source());
    let sources = Rc::new(RefCell::new(Vec::new()));
    let shown: Vec<Signal<bool>> = (0..rows).map(|_| graph.signal(true)).collect();
    let trigger = graph.signal(0u32);
    let mut children: Vec<BoxedView> = shown
        .iter()
        .map(|&shown| {
            BoxedView::new(ShownRow {
                shown,
                row: SourceRow {
                    sources: Rc::clone(&sources),
                },
            })
        })
        .collect();
    children.push(BoxedView::new(Totals {
        sources: Rc::clone(&sources),
        trigger,
    }));
    let root = tree.mount_root_with_pipeline_owner(
        &Column { children }.boxed(),
        Some(pipeline),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    owner.finalize_tree(&mut tree);
    // A warm release grows what the measured one reuses.
    writer.write(|ctx| shown[1].set(ctx, false)).expect("live");
    owner.build_scope(&mut tree);
    owner.finalize_tree(&mut tree);
    let ((), cost) = measure(|| {
        writer.write(|ctx| shown[0].set(ctx, false)).expect("live");
        owner.build_scope(&mut tree);
        owner.finalize_tree(&mut tree);
    });
    let report = owner.last_frame_build_report();
    let work = [
        ("elements_rebuilt", report.elements_built as u64),
        ("elements_unmounted", report.elements_unmounted as u64),
    ];
    let tombstones = graph.tombstones();
    assert!(
        tombstones > 0,
        "the released row left its edge on the totals element"
    );
    writer.write(|ctx| trigger.set(ctx, 1)).expect("live");
    owner.build_scope(&mut tree);
    owner.finalize_tree(&mut tree);
    (work, cost, graph.tombstones())
}

/// A release costs the edges of the source released, whatever else their readers read: one row
/// unmounted under a totals element that reads 100 rows costs what it costs under one that reads
/// 10 000, and the totals element's next build frees the tombstone (ADR-0549, Targets).
#[test]
fn perf_scaling_a_release_costs_the_same_whatever_else_its_readers_read() {
    assert!(
        CountingAllocator::is_installed(),
        "the counts need the counting allocator"
    );
    let (small_work, small, small_left) = release_cost(100);
    let (large_work, large, large_left) = release_cost(10_000);
    let _baseline = baselines().hold_scaling(
        ("release_under_100_reads", &small_work, &small),
        ("release_under_10000_reads", &large_work, &large),
    );
    assert_eq!(small_work[1].1, large_work[1].1, "one row left");
    assert_eq!(
        (small_left, large_left),
        (0, 0),
        "the totals element's next build freed the tombstones"
    );
}

/// A model of twenty fields, the form of ADR-0074 §8.1.
#[derive(Clone, Default, PartialEq, flui_view::Observable)]
struct Twenty {
    f0: u32,
    f1: u32,
    f2: u32,
    f3: u32,
    f4: u32,
    f5: u32,
    f6: u32,
    f7: u32,
    f8: u32,
    f9: u32,
    f10: u32,
    f11: u32,
    f12: u32,
    f13: u32,
    f14: u32,
    f15: u32,
    f16: u32,
    f17: u32,
    f18: u32,
    f19: u32,
}

/// Reads every field of a [`Twenty`] in one `Model::read`.
#[derive(Clone)]
struct ReadsTwenty {
    model: flui_view::Model<Twenty>,
}

impl StatelessView for ReadsTwenty {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let _sum: u32 = self.model.read(ctx, |form| {
            [
                Twenty::FIELD_F0,
                Twenty::FIELD_F1,
                Twenty::FIELD_F2,
                Twenty::FIELD_F3,
                Twenty::FIELD_F4,
                Twenty::FIELD_F5,
                Twenty::FIELD_F6,
                Twenty::FIELD_F7,
                Twenty::FIELD_F8,
                Twenty::FIELD_F9,
                Twenty::FIELD_F10,
                Twenty::FIELD_F11,
                Twenty::FIELD_F12,
                Twenty::FIELD_F13,
                Twenty::FIELD_F14,
                Twenty::FIELD_F15,
                Twenty::FIELD_F16,
                Twenty::FIELD_F17,
                Twenty::FIELD_F18,
                Twenty::FIELD_F19,
            ]
            .into_iter()
            .map(|field| *form.get(field))
            .sum()
        });
        Leaf.boxed()
    }
}

impl View for ReadsTwenty {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

/// Twenty fields of one model read by one element are one edge of the ledger; the model is one
/// allocation, and a field of it none (ADR-0549 Targets).
#[test]
fn twenty_fields_of_one_model_are_one_edge_and_one_allocation() {
    assert!(CountingAllocator::is_installed());
    let mut laid = flui_testing::widgets::lay_out(Leaf, flui_testing::widgets::tight(100.0, 100.0));
    let graph = laid.with_build_owner_mut(|owner| owner.signal_graph().clone());
    // A slot made and given back, so the model's creation finds the arena's room.
    let warm = graph.model(Twenty::default());
    graph.release(warm.slot());

    let (made, model) = HeapCounts::during(|| graph.model(Twenty::default()));
    assert_eq!(made.allocations, 1, "the model is one allocation: {made:?}");
    let (fielded, field) = HeapCounts::during(|| model.field(Twenty::FIELD_F19));
    assert_eq!(fielded.allocations, 0, "a field is none: {fielded:?}");
    assert_eq!(field.slot(), model.slot());

    laid.pump_widget(ReadsTwenty { model });
    laid.pump_for(Duration::from_millis(16));
    assert_eq!(
        graph.readers_of(model.slot()).len(),
        1,
        "one element reading twenty fields holds one edge"
    );
}

/// A [`Leaf`] carrying a `ValueKey<u64>` so the reconciler indexes its slot by
/// key hash.
#[derive(Clone)]
struct KeyedLeaf(flui_foundation::ValueKey<u64>);

impl RenderView for KeyedLeaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::fixed(10.0, 0.0)
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for KeyedLeaf {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn flui_foundation::ViewKey> {
        Some(&self.0)
    }
}

/// Visits one of two prebuilt lists of keyed children according to a signal,
/// so a write to the signal measures the build and reconcile scratch alone.
#[derive(Clone)]
struct PrebuiltColumn {
    lists: [Rc<[BoxedView]>; 2],
    which: usize,
}

impl RenderView for PrebuiltColumn {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderFlex>;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        Mounted::new(RenderFlex::column())
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.lists[self.which].is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.lists[self.which].iter().for_each(visitor);
    }
}

impl View for PrebuiltColumn {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

#[derive(Clone, StatefulView)]
struct SwitchedKeyedHost {
    lists: [Rc<[BoxedView]>; 2],
    step: SharedSignal<u32>,
}

struct SwitchedKeyedHostState {
    step: Signal<u32>,
}

impl StatefulView for SwitchedKeyedHost {
    type State = SwitchedKeyedHostState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SwitchedKeyedHostState {
            step: self.step.bind(ctx),
        }
    }
}

impl ViewState<SwitchedKeyedHost> for SwitchedKeyedHostState {
    fn build(&self, view: &SwitchedKeyedHost, ctx: &dyn BuildContext) -> impl IntoView {
        let which = (self.step.get(ctx) as usize) & 1;
        PrebuiltColumn {
            lists: view.lists.clone(),
            which,
        }
    }
}

/// After one warm pass over more than eight keyed children, reconciling the
/// keyed children again reuses both the child-view vector and the keyed
/// reconciler's buffers without allocating on the heap, and critical memory
/// pressure releases those scratch buffers cleanly.
#[test]
fn wide_keyed_reconcile_reuses_scratch_and_releases_on_reclaim() {
    assert!(CountingAllocator::is_installed());
    let forward: Rc<[BoxedView]> = (0_u64..32)
        .map(|k| KeyedLeaf(flui_foundation::ValueKey::new(k)).boxed())
        .collect::<Vec<_>>()
        .into();
    let same_order: Rc<[BoxedView]> = (0_u64..32)
        .map(|k| KeyedLeaf(flui_foundation::ValueKey::new(k)).boxed())
        .collect::<Vec<_>>()
        .into();
    let reversed: Rc<[BoxedView]> = (0_u64..32)
        .rev()
        .map(|k| KeyedLeaf(flui_foundation::ValueKey::new(k)).boxed())
        .collect::<Vec<_>>()
        .into();

    let step = SharedSignal::new(0_u32);
    let mut t = Tester::mount_unobserved(
        SwitchedKeyedHost {
            lists: [Rc::clone(&forward), same_order],
            step: step.clone(),
        },
        TestWindow::default(),
    );
    // First rebuild warms `child_views_scratch` and `ReconcileScratch`.
    step.set(1);
    t.pump();

    // Second rebuild over 32 keyed children allocates only the single `PrebuiltColumn`
    // view `Rc` produced by `SwitchedKeyedHostState::build`; `ChildViews`,
    // `ScratchBuf`, and `KeyHashIndex` allocate nothing.
    let (same_order_heap, ()) = HeapCounts::during(|| {
        step.set(2);
        t.pump();
    });
    assert_eq!(
        same_order_heap.allocations, 1,
        "only the rebuilt parent view allocates; scratch and key index reuse room: {same_order_heap:?}"
    );
    assert_eq!(
        same_order_heap.reallocations, 0,
        "child view collection does not grow from scratch: {same_order_heap:?}"
    );
    t.finish();

    // Full keyed reversal across 32 children also synchronizes and reorders the
    // render parent's child list without allocating scratch vectors or hash sets
    // once the frame arena has settled.
    let reorder_step = SharedSignal::new(0_u32);
    let mut t_reorder = Tester::mount_unobserved(
        SwitchedKeyedHost {
            lists: [Rc::clone(&forward), Rc::clone(&reversed)],
            step: reorder_step.clone(),
        },
        TestWindow::default(),
    );
    reorder_step.set(1);
    t_reorder.pump();
    reorder_step.set(2);
    t_reorder.pump();
    let (reorder_heap, ()) = HeapCounts::during(|| {
        reorder_step.set(3);
        t_reorder.pump();
    });
    assert_eq!(
        reorder_heap.allocations, 2,
        "reversing 32 keyed children allocates only the rebuilt parent view and the republished scene BoundaryContent: {reorder_heap:?}"
    );
    assert_eq!(
        reorder_heap.reallocations, 0,
        "reordering 32 render children makes zero reallocations: {reorder_heap:?}"
    );
    t_reorder.finish();

    // Reclaim under critical pressure frees the retained scratch buffers on
    // both `BuildOwner` and `ElementTree`, and a subsequent keyed reorder
    // still reconciles every keyed child.
    let step2 = SharedSignal::new(0_u32);
    let binding = flui_view::__runtime::WidgetsBinding::new();
    binding
        .attach_root_widget(&SwitchedKeyedHost {
            lists: [forward, reversed],
            step: step2.clone(),
        })
        .expect("fresh binding attaches root");
    step2.set(1);
    binding.draw_frame();
    let live_before = HeapCounts::now().live_bytes;
    binding.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    let live_after = HeapCounts::now().live_bytes;
    assert!(
        live_after < live_before,
        "reclaim releases held scratch buffers ({live_before} -> {live_after})"
    );
    step2.set(2);
    binding.draw_frame();
}
