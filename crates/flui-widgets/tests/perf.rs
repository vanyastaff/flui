//! Perf scenarios: what a frame costs, counted rather than timed.
//!
//! Each scenario mounts the same small app — a fixed-height label over a lazy
//! 10 000-row list — applies one change, pumps, and asserts bounds on the
//! frame's [`FrameReport`]. The bounds are the budget and hold on every host;
//! the exact values are held to the checked-in baseline (one file per scenario
//! in `crates/flui-widgets/perf/baseline/`) when `FLUI_PERF_BASELINE` is
//! `check`, and rewritten from the run when it is `bless` ([`baseline`]). Each
//! scenario holds its counts **before** asserting its budget, so a broken
//! budget under `check` still reports every counter.
//!
//! Every record also carries what the scenario's measured frames, the window
//! of `flui_testing::perf::measure`, asked of the heap on the test thread,
//! counted by this target's `#[global_allocator]`:
//! `allocations` (a `realloc` included), `reallocations` (the buffers among
//! them that outgrew their capacity) and `allocated_bytes`. Like the frame
//! counters they are a function of the tree and the change, not of the host;
//! they only have to stay at or under the baseline, which a bless ratchets.
//! Nothing else may move them, neither a seed drawn per run nor what an
//! earlier test left in the process. `measured_frames_ask_the_heap_the_same_on_every_run`
//! checks that over the list scrolls, the frames that build and drop the most;
//! the other scenarios rely on the same code paths but are not repeated.
//!
//! `perf.yml`'s `perf-gates` job, run every night over main and on request, runs the target again in release with
//! `FLUI_PERF_INSTRUCTIONS=callgrind`, and each window's instructions are held
//! to the `instructions` line of its file (ADR-0396 §3). A `perf_scaling_`
//! scenario runs the same change on a small and a large tree and holds both
//! with `Baselines::hold_scaling`, which asserts that the two did and cost the
//! same: equal work counters, equal allocations, and instructions within a
//! tolerance when they are counted. A frame whose cost grows with nodes it does not touch fails there,
//! though no counter of its work moves.
//!
//! The plateau tests at the end hold the heap level instead of a frame's cost: an
//! application mounted, driven and dropped again and again leaves no more bytes live each
//! time (`flui_testing::heap::assert_rounds_plateau`).
//!
//! A target of its own, not a module of `tests/main.rs`: it pins the
//! process-global font system, reads the environment and installs the kit's counting
//! global allocator (`flui_testing::heap`). It lives here rather
//! than in `flui-testing`, which owns the frame driver, because the app is a
//! widget tree: a `flui-testing` → `flui-widgets` dev edge would make every
//! crate that dev-depends on `flui-testing` a dependent of the widget catalog,
//! widening every change's CI scope.

// A scenario's `perf::Held` writes a bless when it drops; `let _ =` would
// drop it before the scenario's budget assertions run.
#![deny(let_underscore_drop)]
// The scenarios count their frames with `LaidOut::pump_report` until they move.
#![expect(
    deprecated,
    reason = "ADR-0400: moves to Tester::measure with its lay_out harness"
)]

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::Listenable;
use flui_layer::TextureRegistration;
use flui_painting::DrawOp;
use flui_painting::paint::{Image as PixelImage, TextureId};
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::view::{OffsetWriteCause, ScrollOffsetWriter, ScrollPosition};
use flui_testing::FrameReport;
use flui_testing::control_cost::control_over_text;
use flui_testing::fixture::SharedSignal;
use flui_testing::heap::{CountingAllocator, HeapCounts, assert_rounds_plateau};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::perf::{Cost, Held, measure};
use flui_testing::scenario::gesture::{Gesture, Pointer, Wheel};
use flui_testing::scenario::{Headless, TestWindow, Tester, Unobserved, WindowSpec};
use flui_testing::widgets::{LaidOut, lay_out, tight};
use flui_widgets::prelude::*;
use flui_widgets::{
    AnchoredText, ColoredBox, Column, DragSlot, Expanded, GeometryObserver, MotionBuilder,
    MouseRegion, Padding, PinnedHeaderSliver, Positioned, RawButton, RepaintBoundary, Row,
    ScrollController, ScrollListener, ScrollView, SingleChildScrollView, SizedBox, SliverList,
    Stack, Text, TextAnchor, TextFollower, Texture, Viewport, WidgetState, WidgetStates,
    WidgetStatesController,
};

#[path = "perf/gradient_text.rs"]
mod gradient_text;
#[path = "perf/long_field.rs"]
mod long_field;
#[path = "perf/setting_readers.rs"]
mod setting_readers;

#[path = "perf/wheel_scroll.rs"]
mod wheel_scroll;

#[path = "perf/baseline.rs"]
mod baseline;

#[path = "../benches/support/scrolled_pages.rs"]
mod scrolled_pages;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// One 60 Hz frame of virtual time.
const FRAME: Duration = Duration::from_nanos(16_666_667);
const ROWS: usize = 10_000;
const ROW_HEIGHT: f64 = 20.0;
const WIDTH: f64 = 800.0;
const HEIGHT: f64 = 600.0;
/// The label's fixed height: the list below it is `HEIGHT - LABEL_HEIGHT`
/// tall whatever the text measures, so font metrics cannot move the band.
const LABEL_HEIGHT: f64 = 20.0;

/// The one stateful piece: a label whose change rebuilds only itself and the
/// text below it.
#[derive(Clone, StatefulView)]
struct Label {
    text: SharedSignal<String>,
}

struct LabelState {
    text: Signal<String>,
}

impl StatefulView for Label {
    type State = LabelState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        LabelState {
            text: self.text.bind(ctx),
        }
    }
}

impl ViewState<Label> for LabelState {
    fn build(&self, _view: &Label, ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.text.get(ctx))
    }
}

/// The app: a fixed-height label over a lazy list of fixed-height rows,
/// scrolled by a shared position.
#[derive(Clone, StatelessView)]
struct PerfApp {
    label: SharedSignal<String>,
    position: ScrollPosition,
}

thread_local! {
    /// Rows [`PerfApp`]'s list has built on this thread, so a scenario can see
    /// that a scroll reached new rows. A thread-local rather than a captured
    /// handle: the row builder stays a zero-sized closure, so counting adds
    /// nothing to what a rebuild of the app allocates.
    static ROWS_BUILT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl StatelessView for PerfApp {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        // Each row paints, so a retained row carries a picture layer that a
        // graft reuses; an empty row would retain nothing to count. The
        // viewport is passive: the scenario moves the shared position itself.
        let rows = SliverList::new(
            ROWS,
            ROW_HEIGHT,
            std::rc::Rc::new(|index| {
                (index < ROWS).then(|| {
                    ROWS_BUILT.with(|built| built.set(built.get() + 1));
                    RepaintBoundary::new()
                        .child(
                            SizedBox::new(WIDTH, ROW_HEIGHT)
                                .child(ColoredBox::new(Color::rgb(40, 80, 120))),
                        )
                        .boxed()
                })
            }),
        );
        let list = Viewport::new(self.position.clone(), (rows,));
        Column::new(vec![
            SizedBox::height(LABEL_HEIGHT)
                .child(Label {
                    text: self.label.clone(),
                })
                .boxed(),
            Expanded::new(list).boxed(),
        ])
    }
}

struct Mounted {
    laid: LaidOut,
    writer: ScrollOffsetWriter,
}
impl Mounted {
    /// Pumps `frames` frames and sums their reports.
    fn pump_many(&mut self, frames: usize) -> FrameReport {
        let mut total = FrameReport::default();
        for _ in 0..frames {
            total += &self.laid.pump_report(FRAME);
        }
        total
    }

    fn render_nodes(&self) -> usize {
        self.laid
            .pipeline_owner()
            .with(|owner: &PipelineOwner| owner.render_tree().len())
    }
}

/// Mounts [`PerfApp`] at 800×600 with semantics on.
fn mount() -> Mounted {
    let label = SharedSignal::new(String::from("label"));
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let app = PerfApp { label, position };
    let mut laid = lay_out(app, tight(WIDTH, HEIGHT));
    laid.enable_semantics();
    // The scenario counts the frame, not the debug build's check of what it kept.
    laid.pipeline_owner()
        .with_mut(|owner| owner.set_semantics_full_walk_check(false));
    Mounted { laid, writer }
}

/// Holds `report` and the `cost` of the window it was measured in to the
/// scenario's baseline file ([`baseline::baselines`]). Called before a
/// scenario asserts, so a failing budget still reports its numbers; the
/// scenario keeps the returned hold to its end, so a bless waits for its
/// assertions.
fn hold_report(scenario: &str, report: &FrameReport, cost: &Cost) -> Held {
    baseline::baselines().hold_measured(scenario, &report.counters(), cost)
}

fn counter(report: &FrameReport, name: &str) -> u64 {
    report
        .counters()
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, value)| *value)
        .expect("a known counter name")
}

/// A full reassemble (every element rebuilt and every render object laid
/// out and repainted, with semantics on) touches every phase, so every
/// counter moves but these: the damage ones, since the repaint records what
/// was on screen and its chunks are kept (the full one moves only on a frame
/// with no base on screen), the depth one, which only a reparented boundary
/// moves, the mount and creation ones, since a reassemble keeps every element
/// and render object, the measuring one, since each row of the list is a repaint
/// boundary, which a paint serves out of view too (ADR-0490 §6), the hit-test
/// one, since it delivers no input, and the shaping one, since every paragraph is
/// laid out again from the shape cache. Removing any other increment site fails
/// here.
#[test]
fn perf_counters_are_live_on_a_full_reassemble() {
    let mut app = mount();
    app.laid.perform_reassemble();
    app.laid.reassemble_render_tree();
    let (report, cost) = measure(|| app.laid.pump_report(FRAME));
    let _baseline = hold_report("full_reassemble", &report, &cost);

    for (name, value) in report.counters() {
        if matches!(
            name,
            "damage_rects"
                | "damage_full"
                | "scene_depth_updates"
                | "elements_mounted"
                | "elements_unmounted"
                | "render_objects_created"
                | "nodes_measured"
                | "hit_test_nodes_visited"
                | "paragraphs_shaped"
        ) {
            continue;
        }
        assert!(
            value > 0,
            "{name} must move on a full reassemble: {report:#?}"
        );
    }
    assert_eq!(report.pipeline.frames_produced, 1, "{report:#?}");
}

/// Scrolling one screen of a 10 000-row lazy list lays out the newly visible
/// band, not the list.
#[test]
fn perf_scrolling_a_10k_list_one_screen_lays_out_only_the_band() {
    let mut app = mount();
    // Semantics reach the tree on the frame after the mount, which the
    // scenario does not measure.
    app.laid.pump_for(FRAME);
    let band = app.render_nodes();

    app.writer
        .set_pixels(HEIGHT, OffsetWriteCause::Programmatic);
    // Two frames: a lazy band that first appears is built after that frame's
    // paint and lands on the next (the ListView first-frame divergence).
    let (report, cost) = measure(|| app.pump_many(2));
    let _baseline = hold_report("list_10k_scroll_one_screen", &report, &cost);

    assert!(
        band < 400,
        "sanity: the mount built only a band of the 10 000 rows, got {band} render nodes"
    );
    let visible_rows = ((HEIGHT - LABEL_HEIGHT) / ROW_HEIGHT) as u64;
    let laid_out = counter(&report, "nodes_laid_out");
    assert!(
        laid_out >= visible_rows,
        "every newly visible row lays out ({visible_rows}), got {laid_out}: {report:#?}"
    );
    assert!(
        laid_out <= band as u64,
        "no more nodes lay out than one mounted band holds ({band}), got {laid_out}: {report:#?}"
    );
    assert!(report.pipeline.layout_passes >= 1, "{report:#?}");
    assert!(report.pipeline.nodes_painted >= 1, "{report:#?}");
    assert!(report.pipeline.frames_produced >= 1, "{report:#?}");
}

/// Frames that scroll a page by less than a row describe the way to the rows, and deliver the
/// scrollable and the rows that an edge of the window cuts: a row that only moved is neither walked
/// nor sent, one that is cut keeps its nodes, and a pane beside the list costs nothing (ADR-0483).
#[test]
fn perf_a_scrolled_page_describes_and_delivers_only_what_changed() {
    // The scrollable and what is around it are described. Two rows are cut by the window: a row of three
    // texts keeps its nodes, and a shelf of cards, which clips them itself, is described. A shelf that
    // comes into the window tells of its six cards past the side besides: a reader stops at its edge
    // (ADR-0483 §7).
    const MOST: [(usize, u64); 4] = [(16, 12), (16, 12), (17, 12), (80, 26)];
    const COUNTS: [[&str; 2]; 4] = [
        ["column_described", "column_delivered"],
        ["list_described", "list_delivered"],
        [
            "list_beside_a_pane_described",
            "list_beside_a_pane_delivered",
        ],
        ["feed_described", "feed_delivered"],
    ];
    let pages = scrolled_pages::PAGES.map(|(name, build)| {
        let controller = ScrollController::new();
        let mut t = Tester::mount_in(
            build(controller.clone()),
            TestWindow::new(WindowSpec::new(
                scrolled_pages::WIDTH,
                scrolled_pages::HEIGHT,
            )),
        );
        let mut scroll_to = |to: f64| {
            controller.jump_to(to).expect("no build is running");
            t.pump();
            let frame = t.frame();
            let assembly = frame
                .semantics_assembly()
                .expect("a scrolled page is assembled");
            (assembly, frame.report().pipeline.semantics_nodes_updated)
        };
        // The jump leaves the rows of the mount; from there two steps bring no row in.
        scroll_to(644.0);
        let steps =
            [scrolled_pages::STEP, 1.5 * scrolled_pages::STEP].map(|step| scroll_to(644.0 + step));
        t.finish();
        (name, steps)
    });
    let counts: Vec<(&str, u64)> = std::iter::zip(COUNTS, &pages)
        .flat_map(|([described, delivered], (_, steps))| {
            [
                (
                    described,
                    steps
                        .iter()
                        .map(|(assembly, _)| assembly.described as u64)
                        .sum(),
                ),
                (
                    delivered,
                    steps.iter().map(|&(_, delivered)| delivered).sum(),
                ),
            ]
        })
        .collect();
    let _baseline = baseline::baselines().hold("scrolled_page_steps", &counts);

    for ((name, steps), (most_described, most_delivered)) in std::iter::zip(&pages, MOST) {
        for (assembly, delivered) in steps {
            assert!(
                (1..=most_delivered).contains(delivered),
                "{name}: a step that brings no row in delivers {delivered} nodes"
            );
            assert!(
                assembly.described <= most_described && assembly.kept > 20,
                "{name}: a step describes {assembly:?}"
            );
        }
    }
    let [_, (_, list), (_, beside_a_pane), _] = &pages;
    for ((list, _), (beside_a_pane, _)) in std::iter::zip(list, beside_a_pane) {
        assert_eq!(
            beside_a_pane.described,
            list.described + 1,
            "the row that holds the list and the pane is all a pane of 200 rows adds"
        );
    }
}

/// Four frames that scroll a page of rows of text by a part of a row each, while something reads the
/// tree. The rows that only moved are told by one look at each, which asks nothing of the heap, so a
/// column of 200 rows asks for less than one allocation, in all the frames together, for each row it has
/// more than a list that mounts those in view (ADR-0483 §2).
#[test]
fn perf_a_row_that_only_moved_costs_the_semantics_walk_no_allocation() {
    const FRAMES: usize = 4;
    /// The column has 200, the list mounts fewer than 40.
    const MORE_ROWS: u64 = 160;
    const SCENARIOS: [&str; 2] = ["column_of_texts_scroll", "list_of_texts_scroll"];
    let pages = std::iter::zip(SCENARIOS, scrolled_pages::PAGES).map(|(scenario, (_, build))| {
        let controller = ScrollController::new();
        let mut host = HeadlessHost::new(HeadlessWindow::new(
            scrolled_pages::WIDTH,
            scrolled_pages::HEIGHT,
        ));
        host.attach(&build(controller.clone()))
            .expect("a fresh host takes a root");
        host.enable_semantics();
        host.set_semantics_full_walk_check(false);
        let mut at = 644.0;
        let mut tick = || {
            at += 3.0;
            controller.jump_to(at).expect("no build is running");
            let _ = host.pump(FRAME);
        };
        // The first jump brings its rows in; the next frames let the tables take their room.
        for _ in 0..FRAMES {
            tick();
        }
        let ((), cost) = measure(|| (0..FRAMES).for_each(|_| tick()));
        let held = baseline::baselines().hold_measured(scenario, &[], &cost);
        (cost.heap(), held)
    });
    let [(column, _column_held), (list, _list_held)] = pages
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_else(|_| unreachable!("a page for each scenario"));
    assert!(
        column.allocations < list.allocations + MORE_ROWS,
        "a row that only moved asks for memory: {column:?} for a column, {list:?} for a list"
    );
}

/// A list scrolled within a row, by whole pixels a frame: its rows stand still in the space the
/// list holds its scroll in, so none is placed in the scene again (ADR-0622).
///
/// Red-check: paint the rows where the scroll puts them.
/// ```diff
/// /crates/flui-objects/src/sliver/viewport/core.rs
/// -            |ctx: &mut PaintContext<'_, Variable>| ctx.in_moved_space(by, in_order);
/// +            |ctx: &mut PaintContext<'_, Variable>| ctx.in_moved_space(by * 0.0, in_order);
/// ```
#[test]
fn perf_scrolling_a_list_within_a_row_places_none_of_its_rows_again() {
    const FRAMES: usize = 4;
    let mut app = mount();
    let mut at = 10.0 * ROW_HEIGHT;
    let mut tick = |app: &mut Mounted| {
        at += 3.0;
        app.writer.set_pixels(at, OffsetWriteCause::Programmatic);
        app.pump_many(1)
    };
    app.laid.pump_for(FRAME);
    app.writer
        .set_pixels(10.0 * ROW_HEIGHT, OffsetWriteCause::Programmatic);
    app.pump_many(2);
    tick(&mut app);
    let (report, cost) = measure(|| {
        let mut total = FrameReport::default();
        for _ in 0..FRAMES {
            total += &tick(&mut app);
        }
        total
    });
    let _baseline = hold_report("list_10k_scroll_within_a_row", &report, &cost);
    // Each row stands in a repaint boundary, so what a scroll costs it is its place in the scene.
    // The scene is told of the list's content, and of the rows that come in.
    let visible_rows = ((HEIGHT - LABEL_HEIGHT) / ROW_HEIGHT) as u64;
    let ops = counter(&report, "scene_ops");
    assert!(
        ops < visible_rows,
        "{FRAMES} frames of a scroll tell the scene of less than one frame's rows \
         ({visible_rows}), got {ops}: {report:#?}"
    );
}

/// A list scrolled within a row under a pinned header of [`HEADER_PARTS`] texts: the header stands still
/// in the window, so its parts keep their recordings and none is painted (ADR-0622 §5).
///
/// Red-check: paint the header in the space of the rows.
/// ```diff
/// /crates/flui-objects/src/sliver/child_sized_header.rs
/// -        // It stands still while the space around it scrolls (ADR-0622 §5).
/// -        ctx.paint_child_in_own_space(self.stays);
/// +        ctx.paint_child();
/// ```
#[test]
fn perf_scrolling_a_list_under_a_pinned_header_paints_none_of_the_header() {
    const FRAMES: usize = 4;
    const HEADER_PARTS: usize = 24;
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let parts = (0..HEADER_PARTS).map(|part| {
        let label = Text::new(format!("part {part}"));
        let label = Padding::all(2.0).child(label);
        ColoredBox::new(Color::rgb(200, 210, 220))
            .child(label)
            .boxed()
    });
    let header = SizedBox::height(3.0 * ROW_HEIGHT).child(Row::new(parts.collect::<Vec<_>>()));
    let rows = SliverList::new(
        ROWS,
        ROW_HEIGHT,
        Rc::new(|index| {
            let row = ColoredBox::new(Color::rgb(40, 80, 120));
            let row = SizedBox::new(WIDTH, ROW_HEIGHT).child(row);
            (index < ROWS).then(|| RepaintBoundary::new().child(row).boxed())
        }),
    );
    let page = Viewport::new(position, (PinnedHeaderSliver::new(header), rows));
    let mut laid = lay_out(page, tight(WIDTH, HEIGHT));
    let mut at = 10.0 * ROW_HEIGHT;
    let mut tick = |laid: &mut LaidOut| {
        at += 3.0;
        writer.set_pixels(at, OffsetWriteCause::Programmatic);
        laid.pump_report(FRAME)
    };
    for _ in 0..3 {
        tick(&mut laid);
    }
    let (report, cost) = measure(|| {
        let mut total = FrameReport::default();
        for _ in 0..FRAMES {
            total += &tick(&mut laid);
        }
        total
    });
    let _baseline = hold_report("list_scroll_under_a_pinned_header", &report, &cost);
    let painted = counter(&report, "nodes_painted");
    assert!(
        painted < HEADER_PARTS as u64,
        "{FRAMES} frames of a scroll paint fewer nodes than one paint of the header \
         ({HEADER_PARTS} parts), got {painted}: {report:#?}"
    );
}

/// One-screen scrolls a scenario pumps before it measures a steady one: enough
/// for the scene owner's spare contents to take the sizes of the band's
/// contents (ADR-0304 §7), which takes about nine. The scenario asserts that
/// the two scrolls after it cost the same within [`STEADY_SLACK`], so a pool
/// that stops settling, or a warm-up that grows past this one, fails there.
const WARM_SCROLLS: u32 = 12;

/// How many allocations or reallocations two steady scrolls may differ by: the
/// rows a band rebuilds are not the same rows from one screen to the next.
const STEADY_SLACK: u64 = 2;

/// A one-screen scroll after [`WARM_SCROLLS`] others, driven through the UI
/// runtime's frame transaction: what every scroll after the first few asks of
/// the heap, and the baseline's ratchet fails a change that makes it cost
/// more. The first-scroll row above runs on another driver, so the two rows'
/// counts are not comparable.
#[test]
fn perf_a_warm_scroll_reuses_what_the_earlier_ones_kept() {
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let app = PerfApp {
        label: SharedSignal::new(String::from("label")),
        position,
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.attach(&app).expect("a fresh host takes a root");
    host.enable_semantics();
    host.set_semantics_full_walk_check(false);
    let visible_rows = ((HEIGHT - LABEL_HEIGHT) / ROW_HEIGHT) as u64;
    // One frame a screen: the runtime's frame transaction lands the lazy band
    // in the frame that shows it. The frame after must cost what a later, idle
    // one does and build no row, so no work of the scroll slips past the frame
    // it measures.
    let rows_built = || ROWS_BUILT.with(std::cell::Cell::get);
    let mut scroll_to = |screen: u32| {
        writer.set_pixels(HEIGHT * f64::from(screen), OffsetWriteCause::Programmatic);
        let before = rows_built();
        let ((), cost) = measure(|| {
            let _ = host.pump(FRAME);
        });
        let built = rows_built() - before;
        let ((), after) = measure(|| {
            let _ = host.pump(FRAME);
        });
        let ((), idle) = measure(|| {
            let _ = host.pump(FRAME);
        });
        let (after, idle) = (after.heap(), idle.heap());
        assert!(
            rows_built() - before == built
                && after.allocations == idle.allocations
                && after.allocated_bytes == idle.allocated_bytes,
            "screen {screen}'s scroll did work after the frame it measures: \
             the next frame asked {after:?} of the heap against an idle {idle:?}"
        );
        (cost, built)
    };
    for screen in 0..=WARM_SCROLLS {
        scroll_to(screen);
    }
    let (first, first_built) = scroll_to(WARM_SCROLLS + 1);
    let (next, next_built) = scroll_to(WARM_SCROLLS + 2);
    let _baseline = baseline::baselines().hold_measured("list_10k_scroll_warm", &[], &first);
    let (first, next) = (first.heap(), next.heap());

    assert!(
        first_built >= visible_rows && next_built >= visible_rows,
        "a warm scroll builds every newly visible row ({visible_rows}): built {first_built}, then {next_built}"
    );
    assert!(
        first.allocations.abs_diff(next.allocations) <= STEADY_SLACK
            && first.reallocations.abs_diff(next.reallocations) <= STEADY_SLACK,
        "a warm scroll is still warming up: one asked {first:?} of the heap, the next {next:?}"
    );
}

/// What each frame of `ROUNDS` scrolls down a screen and back asks of the
/// heap, from a fresh mount.
fn scroll_round_trips() -> Vec<HeapCounts> {
    const ROUNDS: u32 = 100;
    let mut app = mount();
    app.laid.pump_for(FRAME);
    (0..ROUNDS)
        .flat_map(|_| [1, 0])
        .map(|screen: u32| {
            app.writer
                .set_pixels(HEIGHT * f64::from(screen), OffsetWriteCause::Programmatic);
            measure(|| app.pump_many(2)).1.heap()
        })
        .collect()
}

/// The same frames ask the heap the same on every run, whatever ran before
/// them in the process: the gate compares exact figures from one process per
/// scenario, `cargo test` runs every scenario in one. The first run here is
/// the first in its process under nextest, so state a measured frame fills
/// lazily (a `static`, a cache, a `thread_local!`) shows as a difference from
/// the later runs; and every map built with a random seed draws a fresh one,
/// so a figure that depends on where its keys land differs somewhere among
/// these frames.
#[test]
fn measured_frames_ask_the_heap_the_same_on_every_run() {
    let first = scroll_round_trips();
    for run in 1..3 {
        let again = scroll_round_trips();
        let differs = first.iter().zip(&again).position(|(was, now)| was != now);
        assert!(
            differs.is_none(),
            "run {run} differs from the first at frame {differs:?}: {:?} against {:?}",
            differs.map(|frame| again[frame]),
            differs.map(|frame| first[frame]),
        );
    }
}

/// Rows under the sliding panel: enough painted content that a subtree
/// repaint and a layer patch differ visibly in `nodes_painted`.
const PANEL_ROWS: usize = 30;

/// One tick of a `SlideTransition` over a painted panel: the transition
/// follows the animation through a transform layer, so the tick rebuilds no
/// element and does not repaint the panel — only the layer moves.
#[test]
fn perf_a_slide_transition_tick_moves_a_layer_without_rebuilding() {
    use flui_animation::Animatable;
    use flui_animation::{Animation, AnimationController, Tween};
    use flui_objects::TranslationFraction;
    use flui_widgets::{Align, RepaintBoundary, SlideTransition};

    let controller = AnimationController::builder(Duration::from_millis(300)).build();
    let position: std::rc::Rc<dyn Animation<TranslationFraction>> = std::rc::Rc::new(
        Tween::new(
            TranslationFraction::new(-1.0, 0.0),
            TranslationFraction::ZERO,
        )
        .animate(std::rc::Rc::new(controller.clone()) as std::rc::Rc<dyn Animation<f64>>),
    );
    let panel = Column::new(
        (0..PANEL_ROWS)
            .map(|_| {
                SizedBox::new(WIDTH / 2.0, ROW_HEIGHT)
                    .child(ColoredBox::new(Color::rgb(40, 80, 120)))
                    .boxed()
            })
            .collect::<Vec<_>>(),
    );
    let app = Align::new(flui_painting::Alignment::TOP_LEFT)
        .child(RepaintBoundary::new().child(SlideTransition::new(position).child(panel)));
    let mut laid = lay_out(app, tight(WIDTH, HEIGHT));
    laid.enable_semantics();
    // The scenario counts the frame, not the debug build's check of what it kept.
    laid.pipeline_owner()
        .with_mut(|owner| owner.set_semantics_full_walk_check(false));
    // The first frame assembles the semantics tree; the first tick after it
    // grows the buffers a moved subtree's pass keeps. The measured tick is
    // the steady one every later frame of the slide repeats.
    for value in [0.25, 0.375] {
        controller.set_value(value).expect("no build is running");
        laid.pump_for(FRAME);
    }

    let (report, cost) = measure(|| {
        controller.set_value(0.5).expect("no build is running");
        laid.pump_report(FRAME)
    });
    let _baseline = hold_report("slide_transition_tick", &report, &cost);
    assert_eq!(
        cost.heap(),
        HeapCounts::default(),
        "a steady slide tick allocates nothing"
    );

    assert_eq!(report.build.elements_built, 0, "{report:#?}");
    assert!(
        report.pipeline.nodes_painted < PANEL_ROWS as u64,
        "a tick must not repaint the panel's rows: {report:#?}"
    );
    assert_eq!(report.pipeline.nodes_laid_out, 0, "{report:#?}");
    assert_eq!(
        report.scene.scene_depth_updates, 0,
        "a slide moves the panel's node without reparenting it: {report:#?}"
    );
    assert_eq!(report.scene.damage_full, 0, "{report:#?}");
}

/// The rows of the small and the large tree a `perf_scaling_` scenario
/// compares. Ten times apart, so a cost that follows the tree shows up as a
/// multiple rather than as noise.
const SCALING_ROWS: [usize; 2] = [500, 5_000];

/// The frames a scaling scenario measures.
const SCALING_FRAMES: usize = 4;

/// A fixed-height label over `buttons` pressable rows in one eager column:
/// every row is mounted, laid out and painted once, so a frame that changes
/// only the label has the whole tree to pay for if it walks it.
#[derive(Clone, StatelessView)]
struct ButtonColumn {
    label: SharedSignal<String>,
    buttons: usize,
}

impl StatelessView for ButtonColumn {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let rows: Vec<_> = (0..self.buttons)
            .map(|row| {
                RawButton::new(Text::new(format!("Row {row}")))
                    .on_pressed(|_ctx| {})
                    .boxed()
            })
            .collect();
        Column::new(vec![
            SizedBox::height(LABEL_HEIGHT)
                .child(Label {
                    text: self.label.clone(),
                })
                .boxed(),
            Expanded::new(
                SingleChildScrollView::new().child(RepaintBoundary::new().child(Column::new(rows))),
            )
            .boxed(),
        ])
    }
}

/// Mounts [`ButtonColumn`] in a scenario tester, settles it, and returns what
/// [`SCALING_FRAMES`] label changes, each to one of two strings in turn, did
/// and cost. With `warm`, the label first toggles between them for as many
/// frames, so the text context has kept both laid out and the measured
/// changes share those layouts; without, the measured changes include each
/// string's first and second layout.
fn label_change_cost(buttons: usize, warm: bool) -> (FrameReport, Cost) {
    let label = SharedSignal::new(String::from("label 0"));
    let mut t = Tester::mount_unobserved(
        ButtonColumn {
            label: label.clone(),
            buttons,
        },
        TestWindow::default(),
    );
    for _ in 0..3 {
        t.pump();
    }
    // The first small layout after the mount grows the buffers every later one reuses. It goes to a
    // string of its own, whose layouts the measured changes do not share.
    label.set(String::from("label 0 again"));
    t.pump();
    let texts: Vec<String> = (0..SCALING_FRAMES)
        .map(|frame| format!("label {}", frame % 2 + 1))
        .collect();
    if warm {
        for text in &texts {
            label.set(text.clone());
            t.pump();
        }
    }
    let measured = t.measure(|t| {
        for text in texts {
            label.set(text);
            t.pump();
        }
    });
    t.finish();
    let work = measured
        .report()
        .expect("the tester's window has a host at both ends")
        .clone();
    (work, measured.cost())
}

/// A label change does and costs the same over 500 rows as over 5 000: equal
/// work counters, equal heap counts, and equal instructions within a
/// tolerance when `perf.yml`'s `perf-gates` counts them (`Baselines::hold_scaling`). A
/// frame that clears a table the mount grew, or walks the tree to collect
/// something only a few nodes report, fails the last while every counter of
/// its work stays put. Each frame, the label's shaping included, allocates at
/// most [`LABEL_CHANGE_ALLOCATIONS_PER_FRAME`] times on either tree.
#[test]
fn perf_scaling_a_label_change_costs_the_same_on_any_tree_size() {
    let [small_rows, large_rows] = SCALING_ROWS;
    let (small_work, small) = label_change_cost(small_rows, false);
    let (large_work, large) = label_change_cost(large_rows, false);
    let _baseline = baseline::baselines().hold_scaling(
        ("label_change_small", &small_work.counters(), &small),
        ("label_change_large", &large_work.counters(), &large),
    );
    let budget = LABEL_CHANGE_ALLOCATIONS_PER_FRAME * SCALING_FRAMES as u64;
    for (rows, cost) in [(small_rows, &small), (large_rows, &large)] {
        let allocations = cost.heap().allocations;
        assert!(
            allocations <= budget,
            "a label change over {rows} rows allocates {allocations} times in \
             {SCALING_FRAMES} frames, over the budget of {budget}"
        );
    }
}

/// The allocations a frame that changes one label may make: its shaping, the
/// shaped paragraph it paints, and the frame around them.
const LABEL_CHANGE_ALLOCATIONS_PER_FRAME: u64 = 40;

/// A label toggling between two strings the text context has kept: each
/// change shares a kept layout instead of shaping (flui-painting's shape
/// cache). Held to its own file, so a change that stops the label's layouts
/// from being shared raises its counts even where the first window above,
/// which pays for keeping them, stays put.
#[test]
fn perf_a_label_toggling_between_kept_strings_shares_their_layouts() {
    let [buttons, _] = SCALING_ROWS;
    let (work, cost) = label_change_cost(buttons, true);
    let _baseline =
        baseline::baselines().hold_measured("label_change_kept", &work.counters(), &cost);
}

/// The buttons [`RebuiltButtons`] rebuilds on each frame of its scenario.
const REBUILT_BUTTONS: usize = 100;

/// A column of [`REBUILT_BUTTONS`] pressable rows that a signal rebuilds
/// whole: every button gets a new view and the states controller it had.
#[derive(Clone, StatefulView)]
struct RebuiltButtons {
    generation: SharedSignal<u32>,
}

struct RebuiltButtonsState {
    generation: Signal<u32>,
    /// One controller per button, kept across rebuilds.
    controllers: Vec<flui_widgets::WidgetStatesController>,
}

impl StatefulView for RebuiltButtons {
    type State = RebuiltButtonsState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        RebuiltButtonsState {
            generation: self.generation.bind(ctx),
            controllers: (0..REBUILT_BUTTONS)
                .map(|_| flui_widgets::WidgetStatesController::default())
                .collect(),
        }
    }
}

impl ViewState<RebuiltButtons> for RebuiltButtonsState {
    fn build(&self, _view: &RebuiltButtons, ctx: &dyn BuildContext) -> impl IntoView {
        let _generation = self.generation.get(ctx);
        let rows: Vec<_> = self
            .controllers
            .iter()
            .enumerate()
            .map(|(row, controller)| {
                RawButton::new(Text::new(format!("Row {row}")))
                    .states_controller(controller.clone())
                    .on_pressed(|_ctx| {})
                    .boxed()
            })
            .collect();
        Column::new(rows)
    }
}

/// What rebuilding [`REBUILT_BUTTONS`] buttons costs, over
/// [`SCALING_FRAMES`] frames. A button rebuilt with the controller it already
/// writes to keeps the hover callbacks the interaction lane holds: building
/// and registering them again on each rebuild raises the allocations here by
/// four for each button and frame.
#[test]
fn perf_rebuilt_buttons_keep_their_hover_callbacks() {
    let generation = SharedSignal::new(0_u32);
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.attach(&RebuiltButtons {
        generation: generation.clone(),
    })
    .expect("a fresh host takes a root");
    for _ in 0..3 {
        let _ = host.pump(FRAME);
    }
    let frames = u32::try_from(SCALING_FRAMES).expect("a handful of frames");
    let ((), cost) = measure(|| {
        for frame in 1..=frames {
            generation.set(frame);
            let _ = host.pump(FRAME);
        }
    });
    let heap = cost.heap();
    let _baseline = baseline::baselines().hold(
        "buttons_rebuilt",
        &[
            ("allocations", heap.allocations),
            ("reallocations", heap.reallocations),
            ("allocated_bytes", heap.allocated_bytes),
        ],
    );
}

/// A column of [`REBUILT_BUTTONS`] rows that are tapped and dragged, which a signal rebuilds whole.
#[derive(Clone, StatefulView)]
struct RebuiltDetectors {
    generation: SharedSignal<u32>,
}

struct RebuiltDetectorsState {
    generation: Signal<u32>,
}

impl StatefulView for RebuiltDetectors {
    type State = RebuiltDetectorsState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        RebuiltDetectorsState {
            generation: self.generation.bind(ctx),
        }
    }
}

impl ViewState<RebuiltDetectors> for RebuiltDetectorsState {
    fn build(&self, _view: &RebuiltDetectors, ctx: &dyn BuildContext) -> impl IntoView {
        let _generation = self.generation.get(ctx);
        let rows: Vec<_> = (0..REBUILT_BUTTONS)
            .map(|_| {
                GestureDetector::new()
                    .on_tap(|_ctx| {})
                    .drag(DragSlot::horizontal().on_update(|_ctx, _details| {}))
                    .child(SizedBox::new(WIDTH, 2.0))
                    .boxed()
            })
            .collect();
        Column::new(rows)
    }
}

/// What rebuilding [`REBUILT_BUTTONS`] gesture detectors costs, over [`SCALING_FRAMES`] frames. A
/// detector that keeps its gestures keeps the factories of its recognizers: making them again
/// raises the allocations here by four for each detector and frame, a key and a factory for each of
/// the two recognizers.
#[test]
fn perf_rebuilt_gesture_detectors_keep_their_factories() {
    let generation = SharedSignal::new(0_u32);
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.attach(&RebuiltDetectors {
        generation: generation.clone(),
    })
    .expect("a fresh host takes a root");
    for _ in 0..3 {
        let _ = host.pump(FRAME);
    }
    let frames = u32::try_from(SCALING_FRAMES).expect("a handful of frames");
    let ((), cost) = measure(|| {
        for frame in 1..=frames {
            generation.set(frame);
            let _ = host.pump(FRAME);
        }
    });
    let _baseline = baseline::baselines().hold_measured("gesture_detectors_rebuilt", &[], &cost);
    let rebuilds = u64::from(frames) * REBUILT_BUTTONS as u64;
    // Five views; the handler of the listener; the semantics and its tap; the two recognizers listed
    // by the detector, by the set and by the handler; the two callbacks of the row.
    let per_rebuild = cost.heap().allocations / rebuilds;
    assert!(
        per_rebuild <= 13,
        "a rebuild asked the heap {per_rebuild} times"
    );
}

/// The rows a filter or sort scenario mounts, all eager, so every one is an
/// element, a render object and a paragraph before the edit runs.
const FILTER_ROWS: u32 = 3_000;

/// A row keyed by its id: a parent that drops the rows around it keeps its
/// element, its render object and its paragraph. Its fields are all data and
/// it is `PartialEq`, so its derive skips the rebuild of an equal row
/// (ADR-0412).
#[derive(Clone, PartialEq, StatelessView)]
struct FilterRow {
    #[view(key)]
    key: flui_foundation::ValueKey<u32>,
}
/// What a row of the filter and sort scenarios shows.
fn row_content(id: u32) -> impl IntoView {
    SizedBox::new(WIDTH, ROW_HEIGHT).child(Text::new(format!("Row {id}")))
}

impl StatelessView for FilterRow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        row_content(*self.key.value())
    }
}

/// The same row as a type that declines the comparison, as a row holding a
/// callback does: a parent that makes it again has it built again.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct UncomparedRow {
    #[view(key)]
    key: flui_foundation::ValueKey<u32>,
}

impl StatelessView for UncomparedRow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        row_content(*self.key.value())
    }
}

/// How a scenario's rows answer a parent that makes them again.
#[derive(Clone, Copy, PartialEq)]
enum Rows {
    /// [`UncomparedRow`]: built again.
    Uncompared,
    /// [`FilterRow`]: skipped by its derive when equal.
    Equal,
    /// [`FilterRow`] in a [`Memo`].
    Memo,
}

/// What the one measured frame does to the rows.
#[derive(Clone, Copy, PartialEq)]
enum Edit {
    /// Keeps the rows with an even id.
    KeepEven,
    /// Reverses the order of the rows.
    Reverse,
    /// Puts a row of another id in the second row's place.
    ReplaceOne,
}

/// [`FILTER_ROWS`] keyed rows in a scrolled column; with `edited` set, as
/// `edit` leaves them.
#[derive(Clone, StatefulView)]
struct FilteredRows {
    edited: SharedSignal<bool>,
    rows: Rows,
    edit: Edit,
}

struct FilteredRowsState {
    edited: Signal<bool>,
}

impl StatefulView for FilteredRows {
    type State = FilteredRowsState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FilteredRowsState {
            edited: self.edited.bind(ctx),
        }
    }
}

impl ViewState<FilteredRows> for FilteredRowsState {
    fn build(&self, view: &FilteredRows, ctx: &dyn BuildContext) -> impl IntoView {
        let edited = self.edited.get(ctx);
        let mut ids: Vec<u32> = (0..FILTER_ROWS).collect();
        match view.edit {
            Edit::KeepEven if edited => ids.retain(|id| id % 2 == 0),
            Edit::Reverse if edited => ids.reverse(),
            Edit::ReplaceOne if edited => ids[1] = FILTER_ROWS,
            Edit::KeepEven | Edit::Reverse | Edit::ReplaceOne => {}
        }
        let rows: Vec<BoxedView> = ids
            .into_iter()
            .map(|id| {
                let key = flui_foundation::ValueKey::new(id);
                match view.rows {
                    Rows::Uncompared => UncomparedRow { key }.boxed(),
                    Rows::Equal => FilterRow { key }.boxed(),
                    Rows::Memo => Memo::new(FilterRow { key }).boxed(),
                }
            })
            .collect();
        SingleChildScrollView::new().child(Column::new(rows))
    }
}

/// Mounts [`FilteredRows`], settles it, and returns the report and the cost
/// of the one frame that makes the edit.
fn edit_frame(rows: Rows, edit: Edit) -> (FrameReport, Cost) {
    let edited = SharedSignal::new(false);
    let mut laid = lay_out(
        FilteredRows {
            edited: edited.clone(),
            rows,
            edit,
        },
        tight(WIDTH, HEIGHT),
    );
    laid.pump_for(FRAME);
    measure(|| {
        edited.set(true);
        laid.pump_report(FRAME)
    })
}

/// Filtering 3 000 keyed rows down to their even half, the kind of edit a
/// search field makes. The column drops the odd rows and keeps the even ones
/// by key, and a kept row's size does not change, so layout stops at the
/// column. The rows are of a type that does not compare, so each kept row is
/// handed a new view by the rebuilt parent and rebuilds with the box it returns,
/// as a Flutter widget that is not `const` does; the text in the box is equal to
/// the one before and is not built. The file holds that work.
#[test]
fn perf_filtering_3000_keyed_rows_keeps_the_rows_that_stay() {
    let (report, cost) = edit_frame(Rows::Uncompared, Edit::KeepEven);
    let _baseline = hold_report("filter_3000_keyed_rows", &report, &cost);

    let kept = u64::from(FILTER_ROWS / 2);
    assert_eq!(report.pipeline.frames_produced, 1, "{report:#?}");
    assert!(
        report.pipeline.nodes_laid_out < kept,
        "a kept row keeps its size, so its layout is not redone: {report:#?}"
    );
    assert!(
        report.build.elements_built as u64 >= 2 * kept,
        "a kept row that does not compare is built again with its box: {report:#?}"
    );
    assert!(
        (report.build.elements_built as u64) < 3 * kept,
        "the text in it is equal, so it is not: {report:#?}"
    );
    assert_eq!(
        report.build.builds_run, report.build.elements_built,
        "no element builds twice in one frame: {report:#?}"
    );
}

/// The same filter over rows whose type is `PartialEq`: a kept row compares
/// equal to the view it was built from and its derive skips the rebuild
/// (ADR-0412), so the frame builds the filter's own element and nothing per
/// row.
#[test]
fn perf_filtering_3000_equal_rows_rebuilds_none_of_the_rows_that_stay() {
    let (report, cost) = edit_frame(Rows::Equal, Edit::KeepEven);
    let _baseline = hold_report("filter_3000_equal_rows", &report, &cost);

    let kept = u64::from(FILTER_ROWS / 2);
    assert_eq!(report.pipeline.frames_produced, 1, "{report:#?}");
    assert!(
        (report.build.elements_built as u64) < kept,
        "a kept row that compares equal is not built again: {report:#?}"
    );
}

/// The same filter over rows in a [`Memo`], the wrapper for a view type the
/// caller does not own: it skips as the derive does. The memo carries its
/// row's key, so the column still matches each kept row by key and not by
/// position.
#[test]
fn perf_filtering_3000_memo_rows_rebuilds_none_of_the_rows_that_stay() {
    let (report, cost) = edit_frame(Rows::Memo, Edit::KeepEven);
    let _baseline = hold_report("filter_3000_memo_rows", &report, &cost);

    let kept = u64::from(FILTER_ROWS / 2);
    assert_eq!(report.pipeline.frames_produced, 1, "{report:#?}");
    assert!(
        report.pipeline.nodes_laid_out < kept,
        "a kept row keeps its size, so its layout is not redone: {report:#?}"
    );
    assert!(
        (report.build.elements_built as u64) < kept,
        "a kept row in a memo is not built again: {report:#?}"
    );
}

/// Reversing 3 000 keyed rows that compare equal, the edit a click on a sort
/// header makes. Every row keeps its element by key and is offered an equal
/// view, so none is built again (ADR-0412); the column lays its rows out in
/// their new order, and the paint walks the rows the viewport shows
/// (ADR-0490).
#[test]
fn perf_sorting_3000_equal_rows_builds_none_and_paints_the_ones_in_view() {
    let (report, cost) = edit_frame(Rows::Equal, Edit::Reverse);
    let _baseline = hold_report("sort_3000_equal_rows", &report, &cost);

    let rows = u64::from(FILTER_ROWS);
    assert_eq!(report.pipeline.frames_produced, 1, "{report:#?}");
    assert!(
        (report.build.elements_built as u64) < rows / 100,
        "no row is built again: {report:#?}"
    );
    assert!(
        report.pipeline.nodes_painted < rows / 10,
        "the rows the clip hides are not painted: {report:#?}"
    );
}

/// One row of 3 000 eager rows is replaced, as the row a hover or a selection changes is:
/// the frame builds that row and paints the rows in view, not the 3 000.
#[test]
fn perf_replacing_one_of_3000_equal_rows_builds_it_and_paints_the_ones_in_view() {
    let (report, cost) = edit_frame(Rows::Equal, Edit::ReplaceOne);
    let _baseline = hold_report("replace_one_of_3000_equal_rows", &report, &cost);

    let rows = u64::from(FILTER_ROWS);
    assert_eq!(report.pipeline.frames_produced, 1, "{report:#?}");
    assert!(
        (report.build.elements_built as u64) < rows / 100,
        "the rows that stay are not built again: {report:#?}"
    );
    assert!(
        report.pipeline.nodes_painted < rows / 10,
        "the rows the clip hides are not painted: {report:#?}"
    );
}

/// What a `RawButton` adds to the `Text` it holds, per button: the four
/// numbers ADR-0322's drivers count a control's cost by. The `Text` alone is
/// recorded beside them.
#[test]
fn perf_raw_button_over_text() {
    let cost = control_over_text(|row| {
        RawButton::new(Text::new(format!("Row {row}")))
            .on_pressed(|_ctx| {})
            .boxed()
    });
    let mut counts = cost.counts().to_vec();
    counts.extend([
        ("text_allocations", cost.bare.allocations),
        ("text_reallocations", cost.bare.reallocations),
        ("text_bytes", cost.bare.live_bytes),
    ]);
    let _baseline = baseline::baselines().hold("raw_button_over_text", &counts);

    // One element for the button and one for its behaviours; one render
    // object. The allocations and bytes are held by the baseline, which
    // only falls.
    assert!(
        cost.elements <= 2,
        "a button adds {} elements to its child",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 1,
        "a button adds {} render nodes to its child",
        cost.render_nodes
    );
}

/// A caret standing in for a text field's: a thin box under a repaint
/// boundary of its own, shown or hidden by a signal, as a blink toggles it.
#[derive(Clone, StatefulView)]
struct Caret {
    shown: SharedSignal<bool>,
}

struct CaretState {
    shown: Signal<bool>,
}

impl StatefulView for Caret {
    type State = CaretState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CaretState {
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<Caret> for CaretState {
    fn build(&self, _view: &Caret, ctx: &dyn BuildContext) -> impl IntoView {
        let color = if self.shown.get(ctx) {
            Color::rgb(0, 0, 0)
        } else {
            Color::rgb(255, 255, 255)
        };
        SizedBox::new(2.0, LABEL_HEIGHT).child(ColoredBox::new(color))
    }
}

/// A caret over `rows` painted rows in one eager column under a boundary of
/// their own: every row is mounted, laid out and painted once.
#[derive(Clone, StatelessView)]
struct CaretOverRows {
    shown: SharedSignal<bool>,
    rows: usize,
}

impl StatelessView for CaretOverRows {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let rows: Vec<BoxedView> = (0..self.rows)
            .map(|row| {
                let shade = (row % 200) as u8;
                SizedBox::new(WIDTH, ROW_HEIGHT)
                    .child(ColoredBox::new(Color::rgb(shade, 80, 120)))
                    .boxed()
            })
            .collect();
        Column::new(vec![
            RepaintBoundary::new()
                .child(Caret {
                    shown: self.shown.clone(),
                })
                .boxed(),
            Expanded::new(
                SingleChildScrollView::new().child(RepaintBoundary::new().child(Column::new(rows))),
            )
            .boxed(),
        ])
    }
}

/// The report of [`SCALING_FRAMES`] caret blinks over `rows` rows, with the
/// cost of their window.
fn caret_blinks(rows: usize) -> (FrameReport, Cost) {
    let shown = SharedSignal::new(true);
    let mut laid = lay_out(
        CaretOverRows {
            shown: shown.clone(),
            rows,
        },
        tight(WIDTH, HEIGHT),
    );
    for _ in 0..2 {
        laid.pump_for(FRAME);
    }
    measure(|| {
        let mut total = FrameReport::default();
        for blink in 0..SCALING_FRAMES {
            shown.set(blink % 2 == 1);
            total += &laid.pump_report(FRAME);
        }
        total
    })
}

/// A caret blink repaints the caret's boundary alone and patches one node,
/// over 1 000 rows as over 10 000: the frame names no other boundary, so
/// nothing it does grows with the tree (ADR-0304 §8).
#[test]
fn perf_a_caret_blink_in_a_10k_list_costs_the_same_on_any_tree_size() {
    let (small, small_cost) = caret_blinks(1_000);
    let (large, large_cost) = caret_blinks(10_000);
    let _baseline = hold_report("caret_blink_in_10k_list", &large, &large_cost);

    for name in [
        "nodes_painted",
        "scene_ops",
        "scene_nodes_visited",
        "damage_rects",
    ] {
        assert_eq!(
            counter(&small, name),
            counter(&large, name),
            "{name}: {small:#?} over 1 000 rows, {large:#?} over 10 000"
        );
    }
    let blinks = SCALING_FRAMES as u64;
    assert_eq!(
        counter(&large, "scene_ops"),
        blinks,
        "one Publish of the caret's boundary per blink: {large:#?}"
    );
    assert_eq!(counter(&large, "damage_full"), 0, "{large:#?}");
    assert_eq!(
        small_cost.heap(),
        large_cost.heap(),
        "{small_cost:?} over 1 000 rows, {large_cost:?} over 10 000"
    );
}

/// Frames requested with nothing changed in the tree, as a ticker that
/// changes nothing asks for them, driven through the UI runtime's frame
/// transaction: none publishes or submits a scene, because the retained scene
/// already holds what the window shows (ADR-0304 §8), and none asks anything
/// of the heap: every buffer a frame uses is one the runtime keeps.
#[test]
fn perf_an_idle_frame_leaves_the_retained_scene_alone() {
    // Enough frames to show the steady state, not only the first few after
    // the mount.
    const IDLE_FRAMES: usize = 100;
    let (position, _writer) = ScrollPosition::with_writer(0.0);
    let app = PerfApp {
        label: SharedSignal::new(String::from("label")),
        position,
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.attach(&app).expect("a fresh host takes a root");
    host.enable_semantics();
    // The lazy band lands a frame after the mount's paint.
    for _ in 0..3 {
        let _ = host.pump(FRAME);
    }
    let shown = host
        .sink()
        .version()
        .expect("the mount submitted a scene")
        .id();
    let submits = host.sink().submits();
    let ((), cost) = measure(|| {
        for _ in 0..IDLE_FRAMES {
            host.request_frame();
            let _ = host.pump(FRAME);
        }
    });
    let _baseline = baseline::baselines().hold_measured("idle_frame_retained_scene", &[], &cost);
    assert_eq!(
        cost.heap(),
        HeapCounts::default(),
        "an idle frame allocates nothing"
    );

    assert!(
        host.sink()
            .version()
            .is_some_and(|version| version.id() == shown),
        "an idle frame publishes no new scene version"
    );
    assert_eq!(
        host.sink().submits(),
        submits,
        "an idle frame submits nothing"
    );
}

/// The retry of a frame its surface withheld (`SubmitVerdict::NotShown`)
/// publishes the version the scene already holds (ADR-0304 §7): it builds,
/// lays out and paints nothing and applies no patch, and the withheld change
/// reaches the screen. The engine's half, a retry that records no chunk, is
/// `flui-engine`'s `a_frame_not_shown_is_retried_without_recording`.
#[test]
fn perf_a_not_shown_retry_republishes_the_held_version() {
    let label = SharedSignal::new(String::from("label"));
    let (position, _writer) = ScrollPosition::with_writer(0.0);
    let mut laid = lay_out(
        PerfApp {
            label: label.clone(),
            position,
        },
        tight(WIDTH, HEIGHT),
    );
    laid.enable_semantics();
    // The lazy band lands a frame after the mount's paint.
    for _ in 0..3 {
        laid.pump_for(FRAME);
    }
    // A shown change first: the scene owner reclaims the chunk it replaced
    // only when the version that held it retires, two frames on, and its first
    // reclaim grows the buffer it collects chunks in, which the retry would
    // otherwise count.
    label.set(String::from("shown"));
    for _ in 0..3 {
        laid.pump_for(FRAME);
    }
    label.set(String::from("withheld"));
    laid.leave_unshown(1, flui_testing::host::UnshownFrame::Withdrawn);
    let withheld = laid.pump_report(FRAME);
    assert!(
        counter(&withheld, "nodes_painted") > 0,
        "the withheld frame paints the change: {withheld:#?}"
    );
    let shown = laid.painted_frame_count();

    let (retry, cost) = measure(|| laid.pump_report(FRAME));
    let _baseline = hold_report("not_shown_retry", &retry, &cost);
    assert_eq!(
        laid.painted_frame_count(),
        shown + 1,
        "the retry shows the withheld frame"
    );
    for name in [
        "builds_run",
        "nodes_laid_out",
        "nodes_painted",
        "layers_produced",
        "scene_ops",
    ] {
        assert_eq!(counter(&retry, name), 0, "{name}: {retry:#?}");
    }
}

/// The registrations of [`Videos`]' two textures, which the test feeds.
type Feeds = std::rc::Rc<std::cell::RefCell<Vec<TextureRegistration>>>;

/// Two 40×40 external textures, registered when the state is created.
#[derive(Clone, StatefulView)]
struct Videos {
    feeds: Feeds,
}

struct VideosState {
    ids: [TextureId; 2],
}

impl StatefulView for Videos {
    type State = VideosState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let registry = ctx
            .texture_registry()
            .expect("a window offers external textures");
        let mut feeds = self.feeds.borrow_mut();
        let ids = [(); 2].map(|()| {
            let registration = registry.register().expect("a texture id");
            let id = registration.id();
            feeds.push(registration);
            id
        });
        VideosState { ids }
    }
}

impl ViewState<Videos> for VideosState {
    fn build(&self, _view: &Videos, _ctx: &dyn BuildContext) -> impl IntoView {
        Column::new(
            self.ids
                .iter()
                .map(|id| SizedBox::new(40.0, 40.0).child(Texture::new(*id)).boxed())
                .collect::<Vec<BoxedView>>(),
        )
    }
}

/// A label over two textures.
#[derive(Clone, StatelessView)]
struct VideoApp {
    label: SharedSignal<String>,
    feeds: Feeds,
}

impl StatelessView for VideoApp {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Column::new(vec![
            SizedBox::height(LABEL_HEIGHT)
                .child(Label {
                    text: self.label.clone(),
                })
                .boxed(),
            Videos {
                feeds: self.feeds.clone(),
            }
            .boxed(),
        ])
    }
}

/// [`VideoApp`] mounted and settled, with its label and its textures' feeds.
fn mount_videos() -> (LaidOut, SharedSignal<String>, Feeds) {
    let label = SharedSignal::new(String::from("label"));
    let feeds = Feeds::default();
    let mut laid = lay_out(
        VideoApp {
            label: label.clone(),
            feeds: feeds.clone(),
        },
        tight(WIDTH, HEIGHT),
    );
    for _ in 0..3 {
        laid.pump_for(FRAME);
    }
    assert_eq!(feeds.borrow().len(), 2, "both textures registered");
    (laid, label, feeds)
}

/// Feeds texture `index` of `feeds` a one-pixel frame of `shade`.
fn feed(feeds: &Feeds, index: usize, shade: u8) {
    feeds.borrow()[index].submit_frame(PixelImage::from_rgba8(
        1,
        1,
        vec![shade, shade, shade, 255],
    ));
}

/// The texture frames the sink took with the frame it presented last, as
/// `(texture index, shade)` in the order the textures were registered.
fn frames_taken(laid: &LaidOut, feeds: &Feeds) -> Vec<(usize, u8)> {
    let feeds = feeds.borrow();
    let mut frames: Vec<(usize, u8)> = laid
        .sink()
        .textures()
        .frames
        .iter()
        .map(|(id, image)| {
            let index = feeds
                .iter()
                .position(|registration| registration.id() == *id)
                .expect("a frame of a registered texture");
            let pixels = image.content().pixel_bytes().expect("a frame is pixels");
            (index, pixels[0])
        })
        .collect();
    frames.sort_unstable();
    frames
}

fn shown_version(laid: &LaidOut) -> flui_layer::SceneVersionId {
    laid.sink().version().expect("a version was presented").id()
}

/// A texture frame with nothing changed in the tree publishes the version the
/// scene holds, with that frame for the raster host and no scene damage
/// (ADR-0304 §8): it builds, lays out and paints nothing, applies no patch,
/// and the sink takes the frame with it into the buffer it keeps, so a
/// video's steady frames ask nothing of the heap. The raster host's half,
/// which damages the texture's users alone, is `flui-app`'s
/// `a_texture_frame_reaches_the_slot_as_its_users_damage`.
#[test]
fn perf_a_texture_frame_republishes_the_held_version() {
    let (mut laid, _label, feeds) = mount_videos();
    // The first frame grows the sink's buffer to its working size.
    feed(&feeds, 0, 8);
    laid.pump_for(FRAME);
    let shown = shown_version(&laid);
    let submits = laid.painted_frame_count();

    feed(&feeds, 0, 9);
    let (report, cost) = measure(|| laid.pump_report(FRAME));
    let _baseline = hold_report("texture_frame", &report, &cost);
    assert_eq!(
        cost.heap(),
        HeapCounts::default(),
        "a steady texture frame allocates nothing"
    );
    for name in [
        "builds_run",
        "elements_rebuilt",
        "nodes_laid_out",
        "nodes_painted",
        "layers_produced",
        "scene_ops",
        "damage_rects",
        "damage_full",
    ] {
        assert_eq!(counter(&report, name), 0, "{name}: {report:#?}");
    }
    assert_eq!(
        laid.painted_frame_count(),
        submits + 1,
        "the texture frame is published"
    );
    assert_eq!(shown_version(&laid), shown, "as the version already held");
    assert_eq!(frames_taken(&laid, &feeds), [(0, 9)]);

    laid.pump_for(FRAME);
    assert_eq!(
        laid.painted_frame_count(),
        submits + 1,
        "a frame with no texture frame waiting publishes nothing"
    );
}

/// Frames requested with nothing changed after a texture frame went out
/// publish nothing and ask nothing of the heap: the registry has no frame
/// waiting, so the held version is not sent again (ADR-0304 §8).
#[test]
fn an_idle_frame_after_a_texture_frame_publishes_nothing() {
    let feeds = Feeds::default();
    let app = VideoApp {
        label: SharedSignal::new(String::from("label")),
        feeds: feeds.clone(),
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.attach(&app).expect("a fresh host takes a root");
    for _ in 0..3 {
        let _ = host.pump(FRAME);
    }
    feed(&feeds, 1, 4);
    let _ = host.pump(FRAME);
    assert_eq!(host.sink().textures().frames.len(), 1, "the frame went out");
    let submits = host.sink().submits();
    let ((), cost) = measure(|| {
        for _ in 0..10 {
            host.request_frame();
            let _ = host.pump(FRAME);
        }
    });
    assert_eq!(
        host.sink().submits(),
        submits,
        "an idle frame submits nothing"
    );
    assert_eq!(
        cost.heap(),
        HeapCounts::default(),
        "an idle frame allocates nothing"
    );
}

/// Several texture frames fed between two frames go out in one publication,
/// which carries the newest frame of each texture and builds nothing.
#[test]
fn texture_frames_between_two_frames_go_out_in_one_publication() {
    let (mut laid, _label, feeds) = mount_videos();
    let shown = shown_version(&laid);
    let submits = laid.painted_frame_count();

    feed(&feeds, 0, 1);
    feed(&feeds, 0, 2);
    feed(&feeds, 1, 3);
    let report = laid.pump_report(FRAME);
    assert_eq!(counter(&report, "builds_run"), 0, "{report:#?}");
    assert_eq!(counter(&report, "nodes_painted"), 0, "{report:#?}");
    assert_eq!(laid.painted_frame_count(), submits + 1, "one publication");
    assert_eq!(shown_version(&laid), shown);
    assert_eq!(
        frames_taken(&laid, &feeds),
        [(0, 2), (1, 3)],
        "the newest frame of each texture"
    );
    laid.pump_for(FRAME);
    assert_eq!(laid.painted_frame_count(), submits + 1, "and no other");
}

/// A texture frame fed while the tree has a change to draw goes out with that
/// change's frame, which paints what the change alone paints: no second
/// publication, and no repaint of the texture.
#[test]
fn a_texture_frame_rides_the_frame_of_a_tree_change() {
    let (mut laid, label, feeds) = mount_videos();
    label.set(String::from("first"));
    let alone = laid.pump_report(FRAME);
    assert!(
        counter(&alone, "nodes_painted") > 0,
        "the label repaints: {alone:#?}"
    );
    let submits = laid.painted_frame_count();
    let before = shown_version(&laid);

    label.set(String::from("other"));
    feed(&feeds, 1, 7);
    let report = laid.pump_report(FRAME);
    assert_eq!(laid.painted_frame_count(), submits + 1, "one publication");
    assert_ne!(shown_version(&laid), before, "of the label's new version");
    assert_eq!(frames_taken(&laid, &feeds), [(1, 7)]);
    assert_eq!(
        counter(&report, "nodes_painted"),
        counter(&alone, "nodes_painted"),
        "the texture does not repaint: {report:#?}"
    );
    laid.pump_for(FRAME);
    assert_eq!(laid.painted_frame_count(), submits + 1, "and no other");
}

/// What a `Semantics` with one action adds to the `Text` it holds in a
/// window that collects no semantics: its element and render object, and no
/// action route (ADR-0322 §8).
#[test]
fn perf_semantics_action_over_text() {
    let cost = control_over_text(|row| {
        Semantics::new()
            .on_click(|_ctx| {})
            .child(Text::new(format!("Row {row}")))
            .boxed()
    });
    let _baseline = baseline::baselines().hold("semantics_action_over_text", &cost.counts());
}

/// A press counter, driven the way an application's test drives it.
#[derive(Clone, StatefulView)]
struct PressCounter;

struct PressCounterState {
    presses: Signal<u32>,
}

impl StatefulView for PressCounter {
    type State = PressCounterState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PressCounterState {
            presses: ctx.signal(0),
        }
    }
}

impl ViewState<PressCounter> for PressCounterState {
    fn build(&self, _view: &PressCounter, ctx: &dyn BuildContext) -> impl IntoView {
        let presses = self.presses;
        Column::new(vec![
            Text::new(format!("{} presses", self.presses.get(ctx))).boxed(),
            RawButton::new(Text::new("Press"))
                .on_pressed(move |ctx| presses.update(ctx, |count| *count += 1))
                .boxed(),
        ])
    }
}

/// Eager rows under signals, with semantics on: every row's element, render object, layer and
/// semantics node is made and dropped each round.
fn round_of_eager_rows() {
    let label = SharedSignal::new(String::from("label 0"));
    let shown = SharedSignal::new(true);
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.enable_semantics();
    host.attach(&Column::new(vec![
        Expanded::new(ButtonColumn {
            label: label.clone(),
            buttons: 40,
        })
        .boxed(),
        Expanded::new(CaretOverRows {
            shown: shown.clone(),
            rows: 40,
        })
        .boxed(),
    ]))
    .expect("a fresh host takes a root");
    for frame in 0..4 {
        label.set(format!("label {frame}"));
        shown.set(frame % 2 == 0);
        let _ = host.pump(FRAME);
    }
}

/// A lazy list scrolled three screens: rows are built, retained and evicted while it runs.
fn round_of_a_scrolled_lazy_list() {
    let label = SharedSignal::new(String::from("label"));
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.enable_semantics();
    host.attach(&PerfApp { label, position })
        .expect("a fresh host takes a root");
    for screen in 1..=3 {
        writer.set_pixels(HEIGHT * f64::from(screen), OffsetWriteCause::Programmatic);
        for _ in 0..2 {
            let _ = host.pump(FRAME);
        }
    }
}

/// Presses through the window's agent: the gesture arena, the recognizers, a state's signal
/// and the semantics tree the locators read.
fn round_of_presses() {
    use flui_testing::scenario::matcher::exists;
    use flui_testing::scenario::{Tester, find};

    let mut tester = Tester::mount(PressCounter);
    for presses in 1..=3 {
        tester.tap(&find::button("Press"));
        tester.expect(&find::text(format!("{presses} presses")), exists());
    }
    tester.finish();
}

/// A transition whose controller the round steps by hand: each value repaints the
/// transition's layer. No frame drives this controller: the fade rounds below run a motion on
/// the host's frames, and flui-material's plateau test runs a route transition, which is an
/// `AnimationController` on the presentation's vsync.
fn round_of_a_transition_stepped_by_hand() {
    use flui_animation::Animatable;
    use flui_animation::{Animation, AnimationController, Tween};
    use flui_objects::TranslationFraction;
    use flui_widgets::{Align, SlideTransition};

    let controller = AnimationController::builder(Duration::from_millis(300)).build();
    let position: std::rc::Rc<dyn Animation<TranslationFraction>> = std::rc::Rc::new(
        Tween::new(
            TranslationFraction::new(-1.0, 0.0),
            TranslationFraction::ZERO,
        )
        .animate(std::rc::Rc::new(controller.clone()) as std::rc::Rc<dyn Animation<f64>>),
    );
    let panel =
        SizedBox::new(WIDTH / 2.0, ROW_HEIGHT).child(ColoredBox::new(Color::rgb(40, 80, 120)));
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.attach(
        &Align::new(flui_painting::Alignment::TOP_LEFT)
            .child(RepaintBoundary::new().child(SlideTransition::new(position).child(panel))),
    )
    .expect("a fresh host takes a root");
    for step in 1..=4 {
        controller
            .set_value(f64::from(step) / 4.0)
            .expect("no build is running");
        let _ = host.pump(FRAME);
    }
}

/// The default easing as a curve no motion track states.
#[derive(Debug)]
struct Untold;

impl flui_animation::Curve for Untold {
    fn transform(&self, t: f64) -> f64 {
        flui_animation::curves::EASE_IN_OUT.transform(t)
    }
}

/// A panel that fades out when `shown` turns false. `AnimatedOpacity` owns an implicit motion
/// bound to the presentation's vsync, and no track states its curve, so the host's frames run the
/// fade.
#[derive(Clone, StatefulView)]
struct Fade {
    shown: SharedSignal<bool>,
}

struct FadeState {
    shown: Signal<bool>,
}

impl StatefulView for Fade {
    type State = FadeState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FadeState {
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<Fade> for FadeState {
    fn build(&self, _view: &Fade, ctx: &dyn BuildContext) -> impl IntoView {
        let opacity = if self.shown.get(ctx) { 1.0 } else { 0.0 };
        flui_widgets::AnimatedOpacity::new(opacity)
            .curve(Untold)
            .child(
                SizedBox::new(WIDTH / 2.0, ROW_HEIGHT)
                    .child(ColoredBox::new(Color::rgb(40, 80, 120))),
            )
    }
}

/// Mounts [`Fade`] and starts its fade: the host that comes back has the run in flight.
fn host_with_a_fade_started() -> HeadlessHost {
    let shown = SharedSignal::new(true);
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.attach(&Fade {
        shown: shown.clone(),
    })
    .expect("a fresh host takes a root");
    let _ = host.pump(FRAME);
    shown.set(false);
    for _ in 0..2 {
        let _ = host.pump(FRAME);
    }
    assert!(
        host.pump_until_settled(FRAME, 0).is_err(),
        "two frames into a fade the host still has its run to drive"
    );
    host
}

/// An animation the host's frames run to its end: the motion registers with the vsync,
/// is ticked frame after frame and settles before the application is dropped.
fn round_of_an_animation_run_to_its_end() {
    let mut host = host_with_a_fade_started();
    host.pump_until_settled(FRAME, 60)
        .expect("a fade ends within a second");
}

/// The same animation dropped in flight: the vsync registration and the frame the run asked
/// for are still held when the application goes.
fn round_of_an_animation_dropped_in_flight() {
    drop(host_with_a_fade_started());
}

/// An application mounted, driven and dropped leaves the heap where the round before left it
/// (`flui_testing::heap::assert_rounds_plateau`): an `Rc` cycle through an element, a state, a
/// listener or a signal would leave one more tree behind each round, and nothing else reports
/// it. A round that drops its application with work in flight holds the retirement path to
/// the same level.
#[test]
fn an_app_mounted_driven_and_dropped_again_and_again_holds_no_more_heap() {
    let rounds: [(&str, fn()); 6] = [
        ("eager rows under signals", round_of_eager_rows),
        ("a scrolled lazy list", round_of_a_scrolled_lazy_list),
        ("presses through the agent", round_of_presses),
        (
            "a transition stepped by hand",
            round_of_a_transition_stepped_by_hand,
        ),
        (
            "an animation run to its end",
            round_of_an_animation_run_to_its_end,
        ),
        (
            "an animation dropped in flight",
            round_of_an_animation_dropped_in_flight,
        ),
    ];
    for (name, round) in rounds {
        eprintln!("round: {name}");
        assert_rounds_plateau(round);
    }
}

/// The plateau assertion sees a round that keeps 100 bytes: without this, a target that
/// counts nothing, or an assertion that compares nothing, would pass every scenario above.
#[test]
#[should_panic(expected = "more bytes live")]
fn a_round_that_keeps_its_allocation_breaks_the_plateau() {
    assert_rounds_plateau(|| {
        std::hint::black_box(Box::leak(std::hint::black_box(Box::new([0_u8; 100]))));
    });
}

/// A round that allocates nothing on this thread is refused: its flat readings would pass
/// for a plateau while measuring nothing.
#[test]
#[should_panic(expected = "no round allocated on this thread")]
fn a_round_that_allocates_nothing_is_refused() {
    assert_rounds_plateau(|| {});
}

/// The lengths of the hover list: a short one and one as long as an inbox or
/// a log view shows through a lazy list.
const HOVER_ROWS: [usize; 2] = [300, 3_000];
/// Pointer moves the hover scenario measures.
const HOVER_MOVES: usize = 8;
/// A hover row's colour while the mouse is over it, and otherwise.
const HOVERED: Color = Color::rgb(70, 110, 150);
const RESTING: Color = Color::rgb(40, 80, 120);

thread_local! {
    /// Builds of [`HoverRow`] on this thread. A thread-local rather than a
    /// captured handle, as [`ROWS_BUILT`] is: an action's frames are not a
    /// pump's, so the frame report does not count them.
    static HOVER_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A row that shades itself while the mouse is over it. Its hover is a signal
/// of its own, written by its region's enter and exit and read in `build`, so
/// an enter or an exit rebuilds this row alone.
#[derive(Clone, StatefulView)]
struct HoverRow;

struct HoverRowState {
    hovered: flui_view::Signal<bool>,
}

impl StatefulView for HoverRow {
    type State = HoverRowState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        HoverRowState {
            hovered: ctx.signal(false),
        }
    }
}

impl ViewState<HoverRow> for HoverRowState {
    fn build(&self, _view: &HoverRow, ctx: &dyn BuildContext) -> impl IntoView {
        HOVER_BUILDS.with(|built| built.set(built.get() + 1));
        let hovered = self.hovered;
        let shade = if hovered.get(ctx) { HOVERED } else { RESTING };
        MouseRegion::new()
            .on_enter(move |ctx, _pointer, _position| hovered.set(ctx, true))
            .on_exit(move |ctx, _pointer, _position| hovered.set(ctx, false))
            .child(SizedBox::new(WIDTH, ROW_HEIGHT).child(ColoredBox::new(shade)))
    }
}

/// `rows` hover rows in a lazy list that fills the window.
#[derive(Clone, StatelessView)]
struct HoverList {
    rows: usize,
    position: ScrollPosition,
}

impl StatelessView for HoverList {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.rows;
        let rows = SliverList::new(
            count,
            ROW_HEIGHT,
            std::rc::Rc::new(move |index| (index < count).then(|| HoverRow.boxed())),
        );
        Viewport::new(self.position.clone(), (rows,))
    }
}

/// Moves the mouse to the middle of row `row`. The host plays the move on its
/// clock, a frame at the end of each tick, and drains what those frames queued.
fn hover_row(t: &mut Tester<Headless<Unobserved>>, row: usize) {
    let at = LogicalPoint::new(WIDTH / 2.0, (row as f64 + 0.5) * ROW_HEIGHT);
    t.perform(&Gesture::new().pointer(Pointer::mouse(at)).build());
}

/// Mounts a hover list of `rows` rows, puts the mouse over its second and
/// third rows, and returns the cost of [`HOVER_MOVES`] moves, each to the next
/// row, with how many rows those moves rebuilt and how many rows the frame
/// after them paints hovered, and the window's report of their work.
fn hover_cost(rows: usize) -> (u64, usize, FrameReport, Cost) {
    let (position, _writer) = ScrollPosition::with_writer(0.0);
    let mut t = Tester::mount_unobserved(HoverList { rows, position }, TestWindow::default());
    for row in [1, 2] {
        hover_row(&mut t, row);
    }
    let before = HOVER_BUILDS.with(std::cell::Cell::get);
    let measured = t.measure(|t| {
        for step in 0..HOVER_MOVES {
            hover_row(t, 3 + step);
        }
    });
    let rebuilt = HOVER_BUILDS.with(std::cell::Cell::get) - before;
    t.pump();
    let shown_hovered = t
        .frame()
        .draw_list()
        .iter()
        .filter(
            |command| matches!(&command.op, DrawOp::Rect { paint, .. } if paint.color == HOVERED),
        )
        .count();
    t.finish();
    let work = measured
        .report()
        .expect("the tester's window has a host at both ends")
        .clone();
    (rebuilt, shown_hovered, work, measured.cost())
}

/// The mouse moves down a lazy list one row at a time: each move rebuilds the
/// row it leaves and the row it enters, and costs the same over 3 000 rows as
/// over 300 (`Baselines::hold_scaling`), since hit-testing reaches only the
/// rows the list has built. Flutter 3.50.1 does the same work: its
/// `MouseTracker` compares the regions under the pointer before and after the
/// move and calls `onExit` and `onEnter` (`flutter/flutter@3.50.1`
/// `packages/flutter/lib/src/rendering/mouse_tracker.dart:410-427`), whose
/// `setState` marks the two rows.
#[test]
fn perf_scaling_hovering_down_a_list_rebuilds_the_two_rows_it_crosses() {
    let [short, long] = HOVER_ROWS;
    let (short_rebuilt, short_shown, short_work, short_cost) = hover_cost(short);
    let (long_rebuilt, long_shown, long_work, long_cost) = hover_cost(long);
    let _baseline = baseline::baselines().hold_scaling(
        ("hover_300_rows", &short_work.counters(), &short_cost),
        ("hover_3000_rows", &long_work.counters(), &long_cost),
    );
    let moves = u64::try_from(HOVER_MOVES).expect("BUG: a handful of moves fits u64");
    assert_eq!(
        (short_rebuilt, long_rebuilt),
        (2 * moves, 2 * moves),
        "each move rebuilds the row left and the row entered"
    );
    // A host that let go of the pointer after each move would also rebuild
    // two rows a move, the one entered and then left again, and show none.
    assert_eq!(
        (short_shown, long_shown),
        (1, 1),
        "the row under the mouse is the one row shown hovered"
    );
}

/// Labelled rows below the spinner in [`SpinnerScreen`]: a small screen and
/// one ten times larger.
const SPINNER_ROWS: [usize; 2] = [100, 1_000];
/// Spinner frames each window of [`spinner_cost`] measures.
const SPINNER_FRAMES: usize = 30;

/// A spinner: a square that a repeating controller, bound to the window's
/// frame registry, turns once a second, as a loading indicator does.
#[derive(Clone, StatefulView)]
struct Spinner;

struct SpinnerState {
    /// Owns the controller's seat on the frame registry; dropping it stops
    /// the spin.
    turns: flui_animation::DrivenController,
}

impl StatefulView for Spinner {
    type State = SpinnerState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        use flui_animation::{AnimationController, RepeatMode, RepeatSpec};
        let turns = AnimationController::builder(Duration::from_secs(1))
            .debug_label("perf.spinner")
            .build_on(flui_view::environment::VsyncScope::maybe_of(ctx).as_ref());
        // An infinite repeat's future resolves only when the run is replaced
        // or the controller retires; the spin needs nothing from it.
        let _spin = turns
            .controller()
            .repeat(RepeatSpec::new(RepeatMode::Restart))
            .expect("BUG: a fresh controller with a 1 s period repeats");
        SpinnerState { turns }
    }
}

impl ViewState<Spinner> for SpinnerState {
    fn build(&self, _view: &Spinner, _ctx: &dyn BuildContext) -> impl IntoView {
        let turns: std::rc::Rc<dyn flui_animation::Animation<f64>> =
            std::rc::Rc::new(self.turns.controller().clone());
        flui_widgets::RotationTransition::new(turns).child(
            SizedBox::new(LABEL_HEIGHT, LABEL_HEIGHT)
                .child(ColoredBox::new(Color::rgb(220, 120, 40))),
        )
    }
}

/// The spinner while `loading` holds, an empty slot of its size once the load
/// is done: a test ends after the load, so nothing repeats at its settle.
#[derive(Clone, StatefulView)]
struct LoadingSlot {
    loading: SharedSignal<bool>,
}

struct LoadingSlotState {
    loading: Signal<bool>,
}

impl StatefulView for LoadingSlot {
    type State = LoadingSlotState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        LoadingSlotState {
            loading: self.loading.bind(ctx),
        }
    }
}

impl ViewState<LoadingSlot> for LoadingSlotState {
    fn build(&self, _view: &LoadingSlot, ctx: &dyn BuildContext) -> impl IntoView {
        if self.loading.get(ctx) {
            Spinner.boxed()
        } else {
            SizedBox::new(LABEL_HEIGHT, LABEL_HEIGHT).boxed()
        }
    }
}

/// What each row of a [`SpinnerScreen`] holds.
#[derive(Clone)]
enum RowHolds {
    /// Its label.
    Label,
    /// Its label under a `GeometryObserver` that counts its reports here.
    Observer(std::rc::Rc<std::cell::Cell<usize>>),
    /// Its label, and a mark that stands by a word of it.
    Follower,
}

/// The label of a row with a mark at its second word, as a comment has beside the text it is on.
fn marked(row: usize, shade: u8) -> SizedBox {
    let word = TextAnchor::new();
    let label = Text::new(format!("row {row}")).anchor(&word, AnchoredText::Range(4..5));
    let mark = ColoredBox::new(Color::RED).child(SizedBox::new(4.0, 2.0));
    SizedBox::new(WIDTH, ROW_HEIGHT).child(Stack::new((
        ColoredBox::new(Color::rgb(shade, 80, 120)).child(label),
        Positioned::new(TextFollower::new(&word, mark))
            .left(0.0)
            .top(0.0),
    )))
}

/// A spinner over `rows` labelled rows in one eager column, none of them
/// under a boundary of its own: the screen an application shows while one
/// part of it loads. What stands in each row beside its label, `row_holds`
/// says.
#[derive(Clone, StatelessView)]
struct SpinnerScreen {
    loading: SharedSignal<bool>,
    rows: usize,
    row_holds: RowHolds,
    /// Whether the spinner is the first of the rows, in the boundary that paints them.
    among: bool,
}

impl StatelessView for SpinnerScreen {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let mut rows: Vec<BoxedView> = (0..self.rows)
            .map(|row| {
                let shade = (row % 200) as u8;
                let label = SizedBox::new(WIDTH, ROW_HEIGHT).child(
                    ColoredBox::new(Color::rgb(shade, 80, 120))
                        .child(Text::new(format!("row {row}"))),
                );
                match &self.row_holds {
                    RowHolds::Observer(heard) => {
                        let heard = std::rc::Rc::clone(heard);
                        GeometryObserver::new(
                            move |_ctx, _geometry| heard.set(heard.get() + 1),
                            label,
                        )
                        .boxed()
                    }
                    RowHolds::Follower => marked(row, shade).boxed(),
                    RowHolds::Label => label.boxed(),
                }
            })
            .collect();
        let spinner = LoadingSlot {
            loading: self.loading.clone(),
        }
        .boxed();
        let mut column = Vec::with_capacity(2);
        if self.among {
            rows.insert(0, spinner);
        } else {
            column.push(spinner);
        }
        column.push(Expanded::new(SingleChildScrollView::new().child(Column::new(rows))).boxed());
        Column::new(column)
    }
}

/// What [`SPINNER_FRAMES`] frames of the spinner over `rows` rows did, summed,
/// and the cost of their window. The frames before the window let the mount's
/// work and the first ticks' buffers settle. Every observer of a row
/// has reported once before the window and none reports inside it.
fn spinner_cost(rows: usize, row_holds: RowHolds, among: bool) -> (FrameReport, Cost) {
    let loading = SharedSignal::new(true);
    let mut t = Tester::mount_unobserved(
        SpinnerScreen {
            loading: loading.clone(),
            rows,
            row_holds: row_holds.clone(),
            among,
        },
        TestWindow::default(),
    );
    for _ in 0..3 {
        t.pump();
    }
    let reports = || match &row_holds {
        RowHolds::Observer(heard) => Some(heard.get()),
        RowHolds::Label | RowHolds::Follower => None,
    };
    let before = reports();
    let mut total = FrameReport::default();
    let measured = t.measure(|t| {
        for _ in 0..SPINNER_FRAMES {
            t.pump();
            total += t.frame().report();
        }
    });
    if let Some(before) = before {
        assert_eq!(
            (before, reports()),
            (rows, Some(rows)),
            "each of {rows} observers reported once before the window, and none in it"
        );
    }
    // The load ends, so the end's settle finds nothing repeating.
    loading.set(false);
    if let RowHolds::Follower = row_holds {
        t.pump();
        assert_eq!(
            t.frame().report().probes.followers_read,
            if among { rows as u64 } else { 0 },
            "the frame without the spinner slides the rows whole, their marks with them, or paints \
             them anew where the spinner was among them"
        );
    }
    t.finish();
    (total, measured.cost())
}

/// A spinner turning over a screen of labelled rows costs the same over
/// 1 000 rows as over 100: its controller's tick patches the transform layer
/// of `RenderAnimatedTransform` (`RotationTransition`), so a frame builds,
/// lays out and paints nothing else, and the scene it publishes and the
/// damage it reports are the spinner's alone. Rune shipped a spinner whose
/// tick ran a full frame at display rate (anomalyco/rune#3016).
#[test]
fn perf_scaling_a_spinner_costs_the_same_on_any_screen_size() {
    let [small_rows, large_rows] = SPINNER_ROWS;
    let (small, small_cost) = spinner_cost(small_rows, RowHolds::Label, false);
    let (large, large_cost) = spinner_cost(large_rows, RowHolds::Label, false);
    let _baseline = baseline::baselines().hold_scaling(
        ("spinner_over_100_rows", &small.counters(), &small_cost),
        ("spinner_over_1000_rows", &large.counters(), &large_cost),
    );

    assert_eq!(counter(&large, "elements_rebuilt"), 0, "{large:#?}");
    assert_eq!(counter(&large, "nodes_laid_out"), 0, "{large:#?}");
    assert_eq!(counter(&large, "damage_full"), 0, "{large:#?}");
    // The spinner turned on every measured frame: one patch of its transform
    // layer and one damage rect each, so the counts above are not those of
    // frames that did nothing.
    let frames = SPINNER_FRAMES as u64;
    assert_eq!(
        (
            counter(&large, "scene_ops"),
            counter(&large, "damage_rects")
        ),
        (frames, frames),
        "{large:#?}"
    );
    assert_eq!(
        large_cost.heap(),
        HeapCounts::default(),
        "a steady spinner frame allocates nothing"
    );
}

/// Observed rows below the spinner in [`SpinnerScreen`]: a few hundred
/// observers, and a third of that.
const OBSERVED_ROWS: [usize; 2] = [100, 300];

/// A spinner turning over rows that each sit under a `GeometryObserver`
/// builds, lays out, paints and patches what it does over plain rows: no row
/// moves, so no observer reports. The observers reported once each, after the
/// first frame, and never in the measured frames.
///
/// Each observer watches its leader, and an applied scene reads the watches under what it
/// changed, so the spinner reads none. A steady frame asks the heap for nothing, as over plain
/// rows, and costs the same over a hundred observed rows as over three hundred.
#[test]
fn perf_scaling_observers_under_a_spinner_report_nothing_while_nothing_moves() {
    let [small_rows, large_rows] = OBSERVED_ROWS;
    let small_heard = std::rc::Rc::new(std::cell::Cell::new(0));
    let large_heard = std::rc::Rc::new(std::cell::Cell::new(0));
    let (small, small_cost) = spinner_cost(
        small_rows,
        RowHolds::Observer(std::rc::Rc::clone(&small_heard)),
        false,
    );
    let (large, large_cost) = spinner_cost(
        large_rows,
        RowHolds::Observer(std::rc::Rc::clone(&large_heard)),
        false,
    );
    let (plain, plain_cost) = spinner_cost(small_rows, RowHolds::Label, false);
    let _baseline = baseline::baselines().hold_scaling(
        ("spinner_over_100_observed_rows", &[], &small_cost),
        ("spinner_over_300_observed_rows", &[], &large_cost),
    );

    assert_eq!(
        (small_heard.get(), large_heard.get()),
        (small_rows, large_rows),
        "each observer reported its first frame alone"
    );
    assert_eq!(
        (small.probes.leaders_read, large.probes.leaders_read),
        (0, 0),
        "no leader stands under the spinner's transform"
    );
    for name in [
        "elements_rebuilt",
        "nodes_laid_out",
        "nodes_painted",
        "scene_ops",
        "scene_nodes_visited",
        "damage_rects",
        "damage_full",
    ] {
        assert_eq!(
            (counter(&small, name), counter(&large, name)),
            (counter(&plain, name), counter(&plain, name)),
            "{name}: {small:#?} over {small_rows} observed rows, {large:#?} over \
             {large_rows}, {plain:#?} over {small_rows} plain rows"
        );
    }
    assert_eq!(
        plain_cost.heap(),
        HeapCounts::default(),
        "premise: a steady spinner frame over plain rows allocates nothing"
    );
    assert_eq!(
        (small_cost.heap(), large_cost.heap()),
        (HeapCounts::default(), HeapCounts::default()),
        "a steady spinner frame over observed rows allocates nothing either"
    );
}

/// A spinner that is one of the rows: its transform and the leaders of a hundred, or of three
/// hundred, observed rows are effects of one boundary. A tick replaces one of them, and the
/// frame costs the same whatever stands beside it.
#[test]
fn perf_scaling_a_spinner_among_observed_rows_costs_the_one_effect_it_turns() {
    let [small_rows, large_rows] = OBSERVED_ROWS;
    let [small, large] = [small_rows, large_rows]
        .map(|rows| spinner_cost(rows, RowHolds::Observer(std::rc::Rc::default()), true));
    let _baseline = baseline::baselines().hold_scaling(
        ("spinner_among_100_observed_rows", &[], &small.1),
        ("spinner_among_300_observed_rows", &[], &large.1),
    );

    let frames = SPINNER_FRAMES as u64;
    for (report, cost) in [&small, &large] {
        assert_eq!(
            (
                counter(report, "scene_ops"),
                counter(report, "damage_rects")
            ),
            (frames, frames),
            "each frame patched the spinner's transform and nothing else: {report:#?}"
        );
        assert_eq!(report.probes.leaders_read, 0, "no leader turns with it");
        assert_eq!(
            cost.heap(),
            HeapCounts::default(),
            "a steady frame allocates nothing"
        );
    }
}

/// A spinner turns over a hundred, or three hundred, rows with a mark that stands by a word of
/// each. No word moves, so a frame places no mark, for the picture or for a pointer, and costs the
/// same over either.
#[test]
fn perf_scaling_a_spinner_over_marked_rows_places_no_mark() {
    let [small_rows, large_rows] = OBSERVED_ROWS;
    let [small, large] =
        [small_rows, large_rows].map(|rows| spinner_cost(rows, RowHolds::Follower, false));
    let (among, _) = spinner_cost(small_rows, RowHolds::Follower, true);
    assert_eq!(
        among.probes.followers_read, 0,
        "nor with one among the rows"
    );
    let _baseline = baseline::baselines().hold_scaling(
        ("spinner_over_100_marked_rows", &[], &small.1),
        ("spinner_over_300_marked_rows", &[], &large.1),
    );

    let frames = SPINNER_FRAMES as u64;
    for (report, cost) in [&small, &large] {
        assert_eq!(
            (
                counter(report, "scene_ops"),
                counter(report, "damage_rects")
            ),
            (frames, frames),
            "each frame patched the transform of the spinner and nothing else: {report:#?}"
        );
        assert_eq!(report.probes.followers_read, 0, "no mark moves with it");
        assert_eq!(
            cost.heap(),
            HeapCounts::default(),
            "a steady frame allocates nothing"
        );
    }
}

/// Scroll steps each window of [`scroll_cost`] measures.
const LISTENED_STEPS: u32 = 30;

/// Mounts a scroll view of ten screens of content, under a [`ScrollListener`] when
/// `listened`, and returns what [`LISTENED_STEPS`] steps cost: a jump and the frame that
/// shows it, then a wheel notch and the frames its scroll runs for. With them, how many
/// notifications the listener heard inside the window.
fn scroll_cost(listened: bool) -> (u32, Cost) {
    let scroll = ScrollController::new();
    let heard = std::rc::Rc::new(std::cell::Cell::new(0_u32));
    let list = SingleChildScrollView::new()
        .controller(scroll.clone())
        .child(SizedBox::new(WIDTH, HEIGHT * 10.0));
    let view = if listened {
        let heard = std::rc::Rc::clone(&heard);
        ScrollListener::new(list)
            .on_scroll(move |_ctx, _notification| heard.set(heard.get() + 1))
            .boxed()
    } else {
        list.boxed()
    };
    let mut t = Tester::mount_unobserved(view, TestWindow::default());
    // Built once, outside the measured window: the window holds what a scroll step asks of the
    // heap, not what the test's own builder does.
    let one_line = Gesture::new()
        .wheel(Wheel::at(LogicalPoint::new(WIDTH / 2.0, HEIGHT / 2.0)).lines(0.0, 1.0))
        .build();
    let notch = |t: &mut Tester<Headless<Unobserved>>| {
        t.perform(&one_line);
        t.pump_for(Duration::from_millis(300));
    };
    // Warm: the first steps size what the later ones reuse.
    for step in 1..=3 {
        scroll
            .jump_to(f64::from(step))
            .expect("no build is running");
        t.pump();
        notch(&mut t);
    }
    let before = heard.get();
    let measured = t.measure(|t| {
        for step in 1..=LISTENED_STEPS {
            scroll
                .jump_to(f64::from(step) * 7.0)
                .expect("no build is running");
            t.pump();
            notch(t);
        }
    });
    let during = heard.get() - before;
    t.finish();
    (during, measured.cost())
}

/// A scroll step with a listener attached asks the heap for what the same step asks without
/// one: delivering a notification allocates nothing. Flutter 3.50.1 allocates a notification
/// object for each start, update and end and walks the notification tree with it
/// (`flutter/flutter@3.50.1` `packages/flutter/lib/src/widgets/scroll_activity.dart:99-132`,
/// `framework.dart:3512-3517`).
#[test]
fn a_scroll_listener_adds_nothing_to_what_a_scroll_asks_of_the_heap() {
    let (unheard, bare) = scroll_cost(false);
    let (heard, listened) = scroll_cost(true);
    assert_eq!(unheard, 0);
    // Each step is a jump's move and a notch's start, moves and end.
    assert!(
        heard >= LISTENED_STEPS * 4,
        "the listener heard every step: {heard} notifications over {LISTENED_STEPS} steps"
    );
    assert_eq!(
        listened.heap(),
        bare.heap(),
        "{heard} notifications cost the heap nothing"
    );
    // What the listened steps ask of the heap is held in the scenario's file, with the
    // notifications they deliver: the equality above says the listener adds nothing, the file
    // says what a step costs.
    let heap = listened.heap();
    let _baseline = baseline::baselines().hold(
        "scroll_steps_heard_by_a_listener",
        &[
            ("allocated_bytes", heap.allocated_bytes),
            ("allocations", heap.allocations),
            ("notifications", heard as u64),
            ("reallocations", heap.reallocations),
        ],
    );
}

/// Answers of 40 and 60 px in turn, which ignore the dimensions, counting each answer into
/// `calls`; `replacing` says the delegate replaces its predecessor's answers.
#[derive(Debug)]
struct CountedExtents {
    calls: std::rc::Rc<std::cell::Cell<u64>>,
    replacing: bool,
}

impl flui_widgets::ItemExtentDelegate for CountedExtents {
    fn extent(&self, index: usize, _dimensions: &flui_widgets::ItemExtentDimensions) -> f64 {
        self.calls.set(self.calls.get() + 1);
        if index.is_multiple_of(2) { 40.0 } else { 60.0 }
    }

    fn depends_on_dimensions(&self) -> bool {
        false
    }

    fn should_relayout(&self, _old: &dyn flui_widgets::ItemExtentDelegate) -> bool {
        self.replacing
    }
}

/// What a layout of a varied-extent list at the eager limit asks of its delegate after an
/// invalidation, the budget `EAGER_EXTENT_LIMIT` exists to bound: one frame asks every answer
/// once and builds only the rows of its window. The delegate calls and the rows built are held
/// in the scenario's file.
#[test]
fn perf_a_varied_extent_list_asks_every_extent_in_one_layout() {
    use flui_widgets::{EAGER_EXTENT_LIMIT, ListView};

    let calls = std::rc::Rc::new(std::cell::Cell::new(0_u64));
    let built = std::rc::Rc::new(std::cell::Cell::new(0_u64));
    let view = |replacing: bool| {
        let built = std::rc::Rc::clone(&built);
        ListView::varied_extent(
            EAGER_EXTENT_LIMIT,
            CountedExtents {
                calls: std::rc::Rc::clone(&calls),
                replacing,
            },
            move |_index| {
                built.set(built.get() + 1);
                Some(ColoredBox::new(Color::rgb(30, 60, 90)).boxed())
            },
        )
    };
    let mut t = Tester::mount_unobserved(view(false), TestWindow::default());
    t.pump();
    let limit = u64::try_from(EAGER_EXTENT_LIMIT).expect("BUG: the limit fits u64");
    assert_eq!(
        calls.get(),
        limit,
        "precondition: the mount asked every answer"
    );
    calls.set(0);
    built.set(0);
    let _cost = t.measure(|t| t.replace_root(view(true)));
    let (asked, rows_built) = (calls.get(), built.get());
    t.finish();
    let _baseline = baseline::baselines().hold(
        "varied_extent_list_eager_layout",
        &[("delegate_calls", asked), ("rows_built", rows_built)],
    );
    assert_eq!(asked, limit, "the invalidation asks every answer once");
    let window_rows = (HEIGHT / 40.0) as u64 * 2;
    assert!(
        rows_built <= window_rows,
        "the frame builds only its window: {rows_built} rows"
    );
}

/// Rows in a column over a background, with no repaint boundary below the
/// window's root: one row's shade follows a signal, as a hover shades a row.
#[derive(Clone, StatelessView)]
struct UnboundedRows {
    shaded: SharedSignal<bool>,
}

/// The row of [`UnboundedRows`] whose shade follows the signal.
#[derive(Clone, StatefulView)]
struct ShadedRow {
    shaded: SharedSignal<bool>,
}

struct ShadedRowState {
    shaded: Signal<bool>,
}

impl StatefulView for ShadedRow {
    type State = ShadedRowState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ShadedRowState {
            shaded: self.shaded.bind(ctx),
        }
    }
}

impl ViewState<ShadedRow> for ShadedRowState {
    fn build(&self, _view: &ShadedRow, ctx: &dyn BuildContext) -> impl IntoView {
        let shade = if self.shaded.get(ctx) {
            HOVERED
        } else {
            RESTING
        };
        SizedBox::new(WIDTH, ROW_HEIGHT).child(ColoredBox::new(shade))
    }
}

/// Rows of [`UnboundedRows`].
const UNBOUNDED_ROWS: usize = 20;

impl StatelessView for UnboundedRows {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let rows: Vec<BoxedView> = (0..UNBOUNDED_ROWS)
            .map(|row| {
                if row == UNBOUNDED_ROWS / 2 {
                    ShadedRow {
                        shaded: self.shaded.clone(),
                    }
                    .boxed()
                } else {
                    SizedBox::new(WIDTH, ROW_HEIGHT)
                        .child(ColoredBox::new(RESTING))
                        .boxed()
                }
            })
            .collect();
        ColoredBox::new(Color::rgb(250, 250, 250)).child(Column::new(rows))
    }
}

/// A change of one row in a window with no repaint boundary below its root
/// records that row again and keeps every other chunk, the background its
/// mark walked through included, so the frame damages the row and not the
/// window (ADR-0304 §2).
#[test]
fn perf_a_change_in_a_window_without_boundaries_damages_only_its_row() {
    let shaded = SharedSignal::new(false);
    let mut t = Tester::mount_unobserved(
        UnboundedRows {
            shaded: shaded.clone(),
        },
        TestWindow::default(),
    );
    t.pump();
    shaded.set(true);
    t.pump();
    let report = t.frame().report().clone();
    t.finish();
    assert_eq!(counter(&report, "frames_produced"), 1, "{report:#?}");
    assert_eq!(
        counter(&report, "layers_produced"),
        1,
        "only the shaded row records again: {report:#?}"
    );
    assert!(
        counter(&report, "layers_reused") >= UNBOUNDED_ROWS as u64,
        "every other row and the background keep their chunks: {report:#?}"
    );
    assert_eq!(counter(&report, "damage_full"), 0, "{report:#?}");
    assert_eq!(counter(&report, "damage_rects"), 1, "{report:#?}");
}

#[test]
fn overlay_rebuild_avoids_cloning_covered_offstage_entries() {
    use flui_testing::heap::HeapCounts;
    use flui_widgets::__test_access::OverlayEntryProbe;
    use flui_widgets::{InsertPosition, Overlay, OverlayEntry, OverlayHandle};

    let measure_overlay_rebuild = |covered_count: usize| -> HeapCounts {
        let handle = OverlayHandle::new();
        for _ in 0..covered_count {
            let entry = OverlayEntry::new(|_ctx| SizedBox::new(10.0, 10.0).boxed());
            handle.insert(&entry, &InsertPosition::Top);
        }
        let top = OverlayEntry::new(|_ctx| SizedBox::new(20.0, 20.0).boxed()).with_opaque(true);
        handle.insert(&top, &InsertPosition::Top);

        let mut t = Tester::mount_unobserved(Overlay::new(handle.clone()), TestWindow::default());
        for _ in 0..2 {
            let extra = OverlayEntry::new(|_ctx| SizedBox::new(8.0, 8.0).boxed());
            handle.insert(&extra, &InsertPosition::Top);
            t.pump();
            extra.remove();
            t.pump();
        }
        let extra = OverlayEntry::new(|_ctx| SizedBox::new(8.0, 8.0).boxed());
        let (counts, ()) = HeapCounts::during(|| {
            handle.insert(&extra, &InsertPosition::Top);
            t.pump();
        });
        t.finish();
        counts
    };

    let one_covered = measure_overlay_rebuild(1);
    let many_covered = measure_overlay_rebuild(64);
    assert_eq!(
        many_covered.allocated_bytes, one_covered.allocated_bytes,
        "OverlayState::build must not clone 64 covered non-maintained OverlayEntry handles on rebuild: many={many_covered:?} vs one={one_covered:?}"
    );
}

/// A states controller and the list of its first listener are one allocation;
/// every interactive control makes one and listens to it.
///
/// Red-check: keep the listeners in a `ChangeNotifier` beside the states, and
/// the first `listen` allocates again.
/// ```diff
/// src/widget_state.rs
/// -        self.shared.listen(listener)
/// +        self.shared.listen(std::rc::Rc::new(move || listener()))
/// ```
#[test]
fn a_listened_states_controller_is_one_allocation() {
    let heard = Rc::new(Cell::new(0));
    let listener: flui_foundation::ListenerCallback = {
        let heard = Rc::clone(&heard);
        Rc::new(move || heard.set(heard.get() + 1))
    };
    let (counts, (states, _listening)) = HeapCounts::during(|| {
        let states = WidgetStatesController::new(WidgetStates::NONE);
        let listening = states.listen(listener);
        (states, listening)
    });
    assert_eq!(counts.allocations, 1, "{counts:?}");
    states.update(WidgetState::Hovered, true);
    assert_eq!(heard.get(), 1);
}
