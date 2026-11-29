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
//! CI's `perf-gates` job runs the target again in release with
//! `FLUI_PERF_INSTRUCTIONS=callgrind`, and each window's instructions are held
//! to the `instructions` line of its file (ADR-0396 §3). A `perf_scaling_`
//! scenario runs the same change on a small and a large tree and holds both
//! with `Baselines::hold_scaling`, which asserts that the two cost the same:
//! equal allocations, and instructions within a tolerance when they are
//! counted. A frame whose cost grows with nodes it does not touch fails there,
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

use std::time::Duration;

use flui_layer::TextureRegistration;
use flui_painting::paint::{Image as PixelImage, TextureId};
use flui_painting::styling::Color;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::view::{OffsetWriteCause, ScrollOffsetWriter, ScrollPosition};
use flui_testing::FrameReport;
use flui_testing::control_cost::control_over_text;
use flui_testing::heap::{CountingAllocator, HeapCounts, assert_rounds_plateau};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::perf::{Cost, Held, measure};
use flui_testing::widgets::SharedSignal;
use flui_testing::widgets::{LaidOut, lay_out, tight};
use flui_widgets::prelude::*;
use flui_widgets::{
    ColoredBox, Column, Expanded, RawButton, RepaintBoundary, SingleChildScrollView, SizedBox,
    SliverList, Text, Texture, Viewport,
};

#[path = "perf/baseline.rs"]
mod baseline;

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
    text: SharedSignal<String>,
}

impl StatefulView for Label {
    type State = LabelState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LabelState {
            text: self.text.clone(),
        }
    }
}

impl ViewState<Label> for LabelState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.text.bind(ctx);
    }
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

/// A full reassemble — every element rebuilt and every render object
/// re-laid-out and repainted, with semantics on — touches every phase, so
/// every counter moves but three: the retained-layer one, the full-damage
/// one, which only a frame with no base on screen moves, and the depth one,
/// which only a reparented boundary moves. Removing any other increment
/// site fails here.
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
            "layers_reused" | "damage_full" | "scene_depth_updates"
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

/// One-screen scrolls a scenario pumps before it measures a steady one. A
/// margin, not a measured threshold: the scenario asserts that the two scrolls
/// after it cost the same within [`STEADY_SLACK`], so a warm-up that runs past
/// it fails there.
const WARM_SCROLLS: u32 = 8;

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
    // The scenario counts the tick itself, not the debug check that measures
    // a re-placement against a rebuild.
    laid.pipeline_owner()
        .with_mut(|owner| owner.set_semantics_placement_check(false));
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

/// Mounts [`ButtonColumn`] on a headless host, settles it, and returns the
/// cost of [`SCALING_FRAMES`] label changes, each to one of two strings in
/// turn. With `warm`, the label first toggles between them for as many
/// frames, so the text context has kept both laid out and the measured
/// changes share those layouts; without, the measured changes include each
/// string's first and second layout.
fn label_change_cost(buttons: usize, warm: bool) -> Cost {
    let label = SharedSignal::new(String::from("label 0"));
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    host.attach(&ButtonColumn {
        label: label.clone(),
        buttons,
    })
    .expect("a fresh host takes a root");
    for _ in 0..3 {
        let _ = host.pump(FRAME);
    }
    let texts: Vec<String> = (0..SCALING_FRAMES)
        .map(|frame| format!("label {}", frame % 2 + 1))
        .collect();
    if warm {
        for text in &texts {
            label.set(text.clone());
            let _ = host.pump(FRAME);
        }
    }
    let ((), cost) = measure(|| {
        for text in texts {
            label.set(text);
            let _ = host.pump(FRAME);
        }
    });
    cost
}

/// A label change costs the same over 500 rows as over 5 000: equal heap
/// counts, and equal instructions within a tolerance when `perf-gates`
/// counts them (`Baselines::hold_scaling`). A frame that clears a table the
/// mount grew, or walks the tree to collect something only a few nodes
/// report, fails the second while every counter of its work stays put.
#[test]
fn perf_scaling_a_label_change_costs_the_same_on_any_tree_size() {
    let [small_rows, large_rows] = SCALING_ROWS;
    let small = label_change_cost(small_rows, false);
    let large = label_change_cost(large_rows, false);
    let _baseline = baseline::baselines().hold_scaling(
        ("label_change_small", &small),
        ("label_change_large", &large),
    );
}

/// A label toggling between two strings the text context has kept: each
/// change shares a kept layout instead of shaping (flui-painting's shape
/// cache). Held to its own file, so a change that stops the label's layouts
/// from being shared raises its counts even where the first window above,
/// which pays for keeping them, stays put.
#[test]
fn perf_a_label_toggling_between_kept_strings_shares_their_layouts() {
    let [buttons, _] = SCALING_ROWS;
    let cost = label_change_cost(buttons, true);
    let _baseline = baseline::baselines().hold_measured("label_change_kept", &[], &cost);
}

/// The rows a filter scenario mounts, all eager, so every one is an element,
/// a render object and a paragraph before the filter runs.
const FILTER_ROWS: u32 = 3_000;

/// A row keyed by its id: a parent that drops the rows around it keeps its
/// element, its render object and its paragraph. Its fields are all data, so
/// it may sit in a [`Memo`].
#[derive(Clone, PartialEq, StatelessView)]
struct FilterRow {
    #[view(key)]
    key: flui_foundation::ValueKey<u32>,
}

impl StatelessView for FilterRow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(WIDTH, ROW_HEIGHT).child(Text::new(format!("Row {}", self.key.value())))
    }
}

/// [`FILTER_ROWS`] keyed rows in a scrolled column, each in a [`Memo`] when
/// `memo` is set; with the filter on, only the even ones.
#[derive(Clone, StatefulView)]
struct FilteredRows {
    even_only: SharedSignal<bool>,
    memo: bool,
}

struct FilteredRowsState {
    even_only: SharedSignal<bool>,
}

impl StatefulView for FilteredRows {
    type State = FilteredRowsState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        FilteredRowsState {
            even_only: self.even_only.clone(),
        }
    }
}

impl ViewState<FilteredRows> for FilteredRowsState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.even_only.bind(ctx);
    }
    fn build(&self, view: &FilteredRows, ctx: &dyn BuildContext) -> impl IntoView {
        let even_only = self.even_only.get(ctx);
        let rows: Vec<_> = (0..FILTER_ROWS)
            .filter(|id| !even_only || id % 2 == 0)
            .map(|id| {
                let row = FilterRow {
                    key: flui_foundation::ValueKey::new(id),
                };
                if view.memo {
                    Memo::new(row).boxed()
                } else {
                    row.boxed()
                }
            })
            .collect();
        SingleChildScrollView::new().child(Column::new(rows))
    }
}
/// Mounts [`FilteredRows`], settles it, and returns the report and the cost
/// of the one frame that turns the filter on.
/// counts of the one frame that turns the filter on.
fn filter_frame(memo: bool) -> (FrameReport, Cost) {
    let even_only = SharedSignal::new(false);
    let mut laid = lay_out(
        FilteredRows {
            even_only: even_only.clone(),
            memo,
        },
        tight(WIDTH, HEIGHT),
    );
    laid.pump_for(FRAME);
    measure(|| {
        even_only.set(true);
        laid.pump_report(FRAME)
    })
}

/// Filtering 3 000 keyed rows down to their even half, the kind of edit a
/// search field makes. The column drops the odd rows and keeps the even ones
/// by key, and a kept row's size does not change, so layout stops at the
/// column. Each kept row is still handed a new view by the rebuilt parent and
/// rebuilds with everything below it, as a Flutter widget that is not `const`
/// does; the file holds that work.
#[test]
fn perf_filtering_3000_keyed_rows_keeps_the_rows_that_stay() {
    let (report, cost) = filter_frame(false);
    let _baseline = hold_report("filter_3000_keyed_rows", &report, &cost);

    let kept = u64::from(FILTER_ROWS / 2);
    assert_eq!(report.pipeline.frames_produced, 1, "{report:#?}");
    assert!(
        report.pipeline.nodes_laid_out < kept,
        "a kept row keeps its size, so its layout is not redone: {report:#?}"
    );
    assert_eq!(
        report.build.builds_run, report.build.elements_built,
        "no element builds twice in one frame: {report:#?}"
    );
}

/// The same filter over rows in a [`Memo`]: a kept row compares equal to the
/// view it was built from and skips its rebuild, so the frame builds the
/// filter's own element and nothing per row. The memo carries its row's key,
/// so the column still matches each kept row by key and not by position.
#[test]
fn perf_filtering_3000_memo_rows_rebuilds_none_of_the_rows_that_stay() {
    let (report, cost) = filter_frame(true);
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
    shown: SharedSignal<bool>,
}

impl StatefulView for Caret {
    type State = CaretState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        CaretState {
            shown: self.shown.clone(),
        }
    }
}

impl ViewState<Caret> for CaretState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.shown.bind(ctx);
    }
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
            (index, image.data()[0])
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
#[expect(deprecated, reason = "ADR-0400: this case moves to `scenario::Tester`")]
fn round_of_presses() {
    use flui_testing::find;
    use flui_testing::tester::Tester;

    let mut tester = Tester::mount(PressCounter);
    for presses in 1..=3 {
        tester.tap(&find::button("Press"));
        tester
            .expect(find::text(format!("{presses} presses")))
            .to_exist();
    }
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

/// A panel that fades out when `shown` turns false. `AnimatedOpacity` owns an implicit motion
/// bound to the presentation's vsync, so the host's frames run the fade.
#[derive(Clone, StatefulView)]
struct Fade {
    shown: SharedSignal<bool>,
}

struct FadeState {
    shown: SharedSignal<bool>,
}

impl StatefulView for Fade {
    type State = FadeState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        FadeState {
            shown: self.shown.clone(),
        }
    }
}

impl ViewState<Fade> for FadeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.shown.bind(ctx);
    }
    fn build(&self, _view: &Fade, ctx: &dyn BuildContext) -> impl IntoView {
        let opacity = if self.shown.get(ctx) { 1.0 } else { 0.0 };
        flui_widgets::AnimatedOpacity::new(opacity).child(
            SizedBox::new(WIDTH / 2.0, ROW_HEIGHT).child(ColoredBox::new(Color::rgb(40, 80, 120))),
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

// E2/E3 THROWAWAY: the perf scenarios measured again on `scenario::Tester`, deleted before the
// final commit.
#[allow(
    clippy::all,
    clippy::pedantic,
    missing_docs,
    reason = "throwaway measurement"
)]
mod e2_probe {
    use super::*;
    use flui_testing::scenario::{Headless, Observed, TestWindow, Tester, Unobserved};

    type Keys = Vec<(&'static str, u64)>;

    fn keys(report: Option<&FrameReport>, cost: &Cost) -> Keys {
        let mut keys: Keys = report.map(|r| r.counters().to_vec()).unwrap_or_default();
        let heap = cost.heap();
        keys.push(("allocations", heap.allocations));
        keys.push(("reallocations", heap.reallocations));
        keys.push(("allocated_bytes", heap.allocated_bytes));
        keys
    }

    fn table(scenario: &str, columns: &[(&str, Keys)]) {
        let mut out = format!("E2TABLE {scenario}\n  {:<24}", "key");
        for (name, _) in columns {
            out += &format!(" {name:>12}");
        }
        out += "\n";
        for (index, (key, _)) in columns[0].1.iter().enumerate() {
            out += &format!("  {key:<24}");
            let first = columns[0].1[index].1;
            let mut differs = false;
            for (_, column) in columns {
                let value = column.get(index).map(|(_, v)| *v).unwrap_or(u64::MAX);
                differs |= value != first;
                out += &format!(" {value:>12}");
            }
            if differs {
                out += "   <-- differs";
            }
            out += "\n";
        }
        println!("{out}");
    }

    fn window() -> TestWindow {
        TestWindow::default()
    }

    fn perf_app() -> (PerfApp, ScrollOffsetWriter) {
        let label = SharedSignal::new(String::from("label"));
        let (position, writer) = ScrollPosition::with_writer(0.0);
        (PerfApp { label, position }, writer)
    }

    // ---- list_10k_scroll_one_screen ----
    fn scroll_a() -> Keys {
        let mut app = mount();
        app.laid.pump_for(FRAME);
        app.writer
            .set_pixels(HEIGHT, OffsetWriteCause::Programmatic);
        let (report, cost) = measure(|| app.pump_many(2));
        keys(Some(&report), &cost)
    }
    fn scroll_t<S>(mut t: Tester<Headless<S>>, writer: ScrollOffsetWriter, semantics: bool) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        if semantics {
            t.e2_host().enable_semantics();
        }
        t.pump();
        writer.set_pixels(HEIGHT, OffsetWriteCause::Programmatic);
        let cost = t.measure(|t| t.pump_for(FRAME * 2));
        let report = t.frame().report().clone();
        let k = keys(Some(&report), &cost);
        t.finish_unchecked("probe");
        k
    }
    #[test]
    fn e2_list_10k_scroll_one_screen() {
        let a = scroll_a();
        let (app, w) = perf_app();
        let u_sem = scroll_t(Tester::mount_unobserved(app, window()), w, true);
        let (app, w) = perf_app();
        let u = scroll_t(Tester::mount_unobserved(app, window()), w, false);
        let (app, w) = perf_app();
        let o = scroll_t(Tester::mount_in(app, window()), w, false);
        let a2 = scroll_a();
        table(
            "list_10k_scroll_one_screen",
            &[
                ("pump_report", a),
                ("U+sem(host)", u_sem),
                ("U(public)", u),
                ("Observed", o),
                ("pump_report2", a2),
            ],
        );
    }

    // ---- list_10k_scroll_warm (heap only) ----
    fn warm_host() -> Keys {
        let (app, writer) = perf_app();
        let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
        host.attach(&app).expect("a fresh host takes a root");
        host.enable_semantics();
        let mut scroll_to = |screen: u32| {
            writer.set_pixels(HEIGHT * f64::from(screen), OffsetWriteCause::Programmatic);
            let ((), cost) = measure(|| {
                let _ = host.pump(FRAME);
            });
            let _ = host.pump(FRAME);
            let _ = host.pump(FRAME);
            cost
        };
        for screen in 0..=WARM_SCROLLS {
            scroll_to(screen);
        }
        let first = scroll_to(WARM_SCROLLS + 1);
        keys(None, &first)
    }
    fn warm_t<S>(mut t: Tester<Headless<S>>, writer: ScrollOffsetWriter, semantics: bool) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        if semantics {
            t.e2_host().enable_semantics();
        }
        let mut scroll_to = |t: &mut Tester<Headless<S>>, screen: u32| {
            writer.set_pixels(HEIGHT * f64::from(screen), OffsetWriteCause::Programmatic);
            let cost = t.measure(|t| t.pump());
            t.pump();
            t.pump();
            cost
        };
        for screen in 0..=WARM_SCROLLS {
            scroll_to(&mut t, screen);
        }
        let first = scroll_to(&mut t, WARM_SCROLLS + 1);
        t.finish_unchecked("probe");
        keys(None, &first)
    }
    #[test]
    fn e2_list_10k_scroll_warm() {
        let a = warm_host();
        let (app, w) = perf_app();
        let u_sem = warm_t(Tester::mount_unobserved(app, window()), w, true);
        let (app, w) = perf_app();
        let u = warm_t(Tester::mount_unobserved(app, window()), w, false);
        let (app, w) = perf_app();
        let o = warm_t(Tester::mount_in(app, window()), w, false);
        let a2 = warm_host();
        table(
            "list_10k_scroll_warm",
            &[
                ("host.pump", a),
                ("U+sem(host)", u_sem),
                ("U(public)", u),
                ("Observed", o),
                ("host.pump2", a2),
            ],
        );
    }

    // ---- label_change_small / large / kept (heap only) ----
    fn label_t<S>(mut t: Tester<Headless<S>>, label: SharedSignal<String>, warm: bool) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        for _ in 0..3 {
            t.pump();
        }
        let texts: Vec<String> = (0..SCALING_FRAMES)
            .map(|frame| format!("label {}", frame % 2 + 1))
            .collect();
        if warm {
            for text in &texts {
                label.set(text.clone());
                t.pump();
            }
        }
        let cost = t.measure(|t| {
            for text in texts {
                label.set(text);
                t.pump();
            }
        });
        t.finish_unchecked("probe");
        keys(None, &cost)
    }
    fn label_case(scenario: &str, buttons: usize, warm: bool) {
        let a = keys(None, &label_change_cost(buttons, warm));
        let column = |label: &SharedSignal<String>| ButtonColumn {
            label: label.clone(),
            buttons,
        };
        let label = SharedSignal::new(String::from("label 0"));
        let u = label_t(
            Tester::mount_unobserved(column(&label), window()),
            label,
            warm,
        );
        let label = SharedSignal::new(String::from("label 0"));
        let o = label_t(Tester::mount_in(column(&label), window()), label, warm);
        let a2 = keys(None, &label_change_cost(buttons, warm));
        table(
            scenario,
            &[
                ("host.pump", a),
                ("U(public)", u),
                ("Observed", o),
                ("host.pump2", a2),
            ],
        );
    }
    #[test]
    fn e2_label_change_small() {
        label_case("label_change_small", SCALING_ROWS[0], false);
    }
    #[test]
    fn e2_label_change_large() {
        label_case("label_change_large", SCALING_ROWS[1], false);
    }
    #[test]
    fn e2_label_change_kept() {
        label_case("label_change_kept", SCALING_ROWS[0], true);
    }

    // ---- filter_3000_keyed_rows / memo ----
    fn filter_t<S>(mut t: Tester<Headless<S>>, even_only: SharedSignal<bool>) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        t.pump();
        let cost = t.measure(|t| {
            even_only.set(true);
            t.pump();
        });
        let report = t.frame().report().clone();
        t.finish_unchecked("probe");
        keys(Some(&report), &cost)
    }
    fn filter_case(scenario: &str, memo: bool) {
        let (r, c) = filter_frame(memo);
        let a = keys(Some(&r), &c);
        let even = SharedSignal::new(false);
        let u = filter_t(
            Tester::mount_unobserved(
                FilteredRows {
                    even_only: even.clone(),
                    memo,
                },
                window(),
            ),
            even,
        );
        let even = SharedSignal::new(false);
        let o = filter_t(
            Tester::mount_in(
                FilteredRows {
                    even_only: even.clone(),
                    memo,
                },
                window(),
            ),
            even,
        );
        let (r, c) = filter_frame(memo);
        let a2 = keys(Some(&r), &c);
        table(
            scenario,
            &[
                ("pump_report", a),
                ("U(public)", u),
                ("Observed", o),
                ("pump_report2", a2),
            ],
        );
    }
    #[test]
    fn e2_filter_3000_keyed_rows() {
        filter_case("filter_3000_keyed_rows", false);
    }
    #[test]
    fn e2_filter_3000_memo_rows() {
        filter_case("filter_3000_memo_rows", true);
    }

    // ---- caret_blink_in_10k_list ----
    /// Heap from a window of pumps alone; counters summed from a second, identical run that
    /// reads the report after each pump.
    fn caret_t<S>(mount: impl Fn(CaretOverRows) -> Tester<Headless<S>>) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        let run = |read: bool| {
            let shown = SharedSignal::new(true);
            let mut t = mount(CaretOverRows {
                shown: shown.clone(),
                rows: 10_000,
            });
            t.pump();
            let mut total = FrameReport::default();
            let cost = t.measure(|t| {
                for blink in 0..SCALING_FRAMES {
                    shown.set(blink % 2 == 1);
                    t.pump();
                    if read {
                        total += t.frame().report();
                    }
                }
            });
            t.finish_unchecked("probe");
            (total, cost)
        };
        let (_, cost) = run(false);
        let (total, _) = run(true);
        keys(Some(&total), &cost)
    }
    #[test]
    fn e2_caret_blink_in_10k_list() {
        let (r, c) = caret_blinks(10_000);
        let a = keys(Some(&r), &c);
        let u = caret_t(|view| Tester::mount_unobserved(view, window()));
        let o = caret_t(|view| Tester::mount_in(view, window()));
        let (r, c) = caret_blinks(10_000);
        let a2 = keys(Some(&r), &c);
        table(
            "caret_blink_in_10k_list",
            &[
                ("pump_report", a),
                ("U(public)", u),
                ("Observed", o),
                ("pump_report2", a2),
            ],
        );
    }

    // ---- idle_frame_retained_scene (heap only) ----
    const IDLE_FRAMES: usize = 100;
    fn idle_host() -> Keys {
        let (app, _writer) = perf_app();
        let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
        host.attach(&app).expect("a fresh host takes a root");
        host.enable_semantics();
        for _ in 0..3 {
            let _ = host.pump(FRAME);
        }
        let ((), cost) = measure(|| {
            for _ in 0..IDLE_FRAMES {
                host.request_frame();
                let _ = host.pump(FRAME);
            }
        });
        keys(None, &cost)
    }
    fn idle_t<S>(mut t: Tester<Headless<S>>, semantics: bool, request: bool) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        if semantics {
            t.e2_host().enable_semantics();
        }
        for _ in 0..3 {
            t.pump();
        }
        let cost = t.measure(|t| {
            for _ in 0..IDLE_FRAMES {
                if request {
                    t.e2_host().request_frame();
                }
                t.pump();
            }
        });
        t.finish_unchecked("probe");
        keys(None, &cost)
    }
    #[test]
    fn e2_idle_frame_retained_scene() {
        let a = idle_host();
        let u_sem = idle_t(Tester::mount_unobserved(perf_app().0, window()), true, true);
        let u = idle_t(
            Tester::mount_unobserved(perf_app().0, window()),
            false,
            false,
        );
        let o_req = idle_t(Tester::mount_in(perf_app().0, window()), false, true);
        let o = idle_t(Tester::mount_in(perf_app().0, window()), false, false);
        let a2 = idle_host();
        table(
            "idle_frame_retained_scene",
            &[
                ("host.pump", a),
                ("U+sem+req", u_sem),
                ("U(no req)", u),
                ("O+req", o_req),
                ("O(no req)", o),
                ("host.pump2", a2),
            ],
        );
    }

    // ---- not_shown_retry ----
    fn retry_a() -> Keys {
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
        for _ in 0..3 {
            laid.pump_for(FRAME);
        }
        label.set(String::from("withheld"));
        laid.leave_unshown(1, flui_testing::host::UnshownFrame::Withdrawn);
        let _withheld = laid.pump_report(FRAME);
        let (retry, cost) = measure(|| laid.pump_report(FRAME));
        keys(Some(&retry), &cost)
    }
    fn retry_t<S>(mount: impl Fn(PerfApp) -> Tester<Headless<S>>, semantics: bool) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        let label = SharedSignal::new(String::from("label"));
        let (position, _writer) = ScrollPosition::with_writer(0.0);
        let mut t = mount(PerfApp {
            label: label.clone(),
            position,
        });
        if semantics {
            t.e2_host().enable_semantics();
        }
        for _ in 0..2 {
            t.pump();
        }
        label.set(String::from("withheld"));
        t.e2_host()
            .leave_unshown(1, flui_testing::host::UnshownFrame::Withdrawn);
        t.pump();
        let cost = t.measure(|t| t.pump());
        let report = t.frame().report().clone();
        t.finish_unchecked("probe");
        keys(Some(&report), &cost)
    }
    #[test]
    fn e2_not_shown_retry() {
        let a = retry_a();
        let u_sem = retry_t(|v| Tester::mount_unobserved(v, window()), true);
        let o = retry_t(|v| Tester::mount_in(v, window()), false);
        let a2 = retry_a();
        table(
            "not_shown_retry",
            &[
                ("pump_report", a),
                ("U+sem(host)", u_sem),
                ("Observed", o),
                ("pump_report2", a2),
            ],
        );
    }

    // ---- texture_frame ----
    fn texture_a() -> Keys {
        let (mut laid, _label, feeds) = mount_videos();
        feed(&feeds, 0, 8);
        laid.pump_for(FRAME);
        feed(&feeds, 0, 9);
        let (report, cost) = measure(|| laid.pump_report(FRAME));
        keys(Some(&report), &cost)
    }
    fn texture_t<S>(mount: impl Fn(VideoApp) -> Tester<Headless<S>>) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        let feeds = Feeds::default();
        let mut t = mount(VideoApp {
            label: SharedSignal::new(String::from("label")),
            feeds: feeds.clone(),
        });
        for _ in 0..2 {
            t.pump();
        }
        assert_eq!(feeds.borrow().len(), 2);
        feed(&feeds, 0, 8);
        t.pump();
        feed(&feeds, 0, 9);
        let cost = t.measure(|t| t.pump());
        let report = t.frame().report().clone();
        t.finish_unchecked("probe");
        keys(Some(&report), &cost)
    }
    #[test]
    fn e2_texture_frame() {
        let a = texture_a();
        let u = texture_t(|v| Tester::mount_unobserved(v, window()));
        let o = texture_t(|v| Tester::mount_in(v, window()));
        let a2 = texture_a();
        table(
            "texture_frame",
            &[
                ("pump_report", a),
                ("U(public)", u),
                ("Observed", o),
                ("pump_report2", a2),
            ],
        );
    }

    // ---- full_reassemble ----
    fn reassemble_a() -> Keys {
        let mut app = mount();
        app.laid.perform_reassemble();
        app.laid.reassemble_render_tree();
        let (report, cost) = measure(|| app.laid.pump_report(FRAME));
        keys(Some(&report), &cost)
    }
    fn reassemble_t<S>(mut t: Tester<Headless<S>>, semantics: bool) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        if semantics {
            t.e2_host().enable_semantics();
        }
        t.e2_reassemble();
        let cost = t.measure(|t| t.pump());
        let report = t.frame().report().clone();
        t.finish_unchecked("probe");
        keys(Some(&report), &cost)
    }
    #[test]
    fn e2_full_reassemble() {
        let a = reassemble_a();
        let u_sem = reassemble_t(Tester::mount_unobserved(perf_app().0, window()), true);
        let o = reassemble_t(Tester::mount_in(perf_app().0, window()), false);
        let a2 = reassemble_a();
        table(
            "full_reassemble",
            &[
                ("pump_report", a),
                ("U+sem(host)", u_sem),
                ("Observed", o),
                ("pump_report2", a2),
            ],
        );
    }

    // ---- slide_transition_tick ----
    fn slide_app() -> (BoxedView, flui_animation::AnimationController) {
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
        (app.boxed(), controller)
    }
    fn slide_a() -> Keys {
        let (app, controller) = slide_app();
        let mut laid = lay_out(app, tight(WIDTH, HEIGHT));
        laid.enable_semantics();
        laid.pipeline_owner()
            .with_mut(|owner| owner.set_semantics_placement_check(false));
        for value in [0.25, 0.375] {
            controller.set_value(value).expect("no build is running");
            laid.pump_for(FRAME);
        }
        let (report, cost) = measure(|| {
            controller.set_value(0.5).expect("no build is running");
            laid.pump_report(FRAME)
        });
        keys(Some(&report), &cost)
    }
    fn slide_t<S>(
        mount: impl Fn(Box<dyn FnOnce() -> BoxedView>) -> Tester<Headless<S>>,
        semantics: bool,
    ) -> Keys
    where
        Headless<S>: flui_testing::scenario::Target,
    {
        let (app, controller) = slide_app();
        let mut t = mount(Box::new(move || app));
        if semantics {
            t.e2_host().enable_semantics();
        }
        t.e2_pipeline()
            .with_mut(|owner| owner.set_semantics_placement_check(false));
        for value in [0.25, 0.375] {
            controller.set_value(value).expect("no build is running");
            t.pump();
        }
        let cost = t.measure(|t| {
            controller.set_value(0.5).expect("no build is running");
            t.pump();
        });
        let report = t.frame().report().clone();
        t.finish_unchecked("probe");
        keys(Some(&report), &cost)
    }
    #[test]
    fn e2_slide_transition_tick() {
        let a = slide_a();
        let u_sem = slide_t(|f| Tester::mount_unobserved(f(), window()), true);
        let o = slide_t(|f| Tester::mount_in(f(), window()), false);
        let a2 = slide_a();
        table(
            "slide_transition_tick",
            &[
                ("pump_report", a),
                ("U+sem(host)", u_sem),
                ("Observed", o),
                ("pump_report2", a2),
            ],
        );
    }
}

// E3 THROWAWAY: an attached agent against none, deleted before the final commit.
#[allow(
    clippy::all,
    clippy::pedantic,
    missing_docs,
    reason = "throwaway measurement"
)]
mod e3_probe {
    use super::*;
    use flui_testing::scenario::gesture::{Gesture, Pointer};
    use flui_testing::scenario::{Headless, TestWindow, Tester};
    use flui_testing::tester::LogicalPoint;

    type Keys = Vec<(&'static str, u64)>;

    fn keys(report: &FrameReport, cost: &Cost) -> Keys {
        let mut keys: Keys = report.counters().to_vec();
        let heap = cost.heap();
        keys.push(("allocations", heap.allocations));
        keys.push(("reallocations", heap.reallocations));
        keys.push(("allocated_bytes", heap.allocated_bytes));
        keys
    }

    fn table(scenario: &str, columns: &[(&str, Keys)]) {
        let mut out = format!("E3TABLE {scenario}\n  {:<24}", "key");
        for (name, _) in columns {
            out += &format!(" {name:>12}");
        }
        out += "\n";
        for (index, (key, _)) in columns[0].1.iter().enumerate() {
            out += &format!("  {key:<24}");
            let first = columns[0].1[index].1;
            let mut differs = false;
            for (_, column) in columns {
                let value = column[index].1;
                differs |= value != first;
                out += &format!(" {value:>12}");
            }
            if differs {
                out += "   <-- differs";
            }
            out += "\n";
        }
        println!("{out}");
    }

    #[derive(Clone, Copy)]
    enum Depth {
        Unobserved,
        UnobservedWithSemantics,
        Observed,
    }

    const DEPTHS: [(&str, Depth); 3] = [
        ("Unobserved", Depth::Unobserved),
        ("U+semantics", Depth::UnobservedWithSemantics),
        ("Observed", Depth::Observed),
    ];

    macro_rules! at_depth {
        ($depth:expr, $view:expr, |$t:ident| $body:block) => {{
            match $depth {
                Depth::Unobserved => {
                    let mut $t = Tester::mount_unobserved($view, TestWindow::default());
                    $t.pump();
                    let r = $body;
                    $t.finish_unchecked("probe");
                    r
                }
                Depth::UnobservedWithSemantics => {
                    let mut $t = Tester::mount_unobserved($view, TestWindow::default());
                    $t.e2_host().enable_semantics();
                    $t.pump();
                    let r = $body;
                    $t.finish_unchecked("probe");
                    r
                }
                Depth::Observed => {
                    let mut $t = Tester::mount_in($view, TestWindow::default());
                    $t.pump();
                    let r = $body;
                    $t.finish_unchecked("probe");
                    r
                }
            }
        }};
    }

    fn sum_pumps<S>(
        t: &mut Tester<Headless<S>>,
        frames: usize,
        request: bool,
        read: bool,
        total: &mut FrameReport,
    ) where
        Headless<S>: flui_testing::scenario::Target,
    {
        for _ in 0..frames {
            if request {
                t.e2_host().request_frame();
            }
            t.pump();
            if read {
                *total += t.frame().report();
            }
        }
    }

    fn idle_case(request: bool) -> Vec<(&'static str, Keys)> {
        DEPTHS
            .iter()
            .map(|&(name, depth)| {
                let heap = at_depth!(depth, perf_app(), |t| {
                    t.pump();
                    t.pump();
                    t.measure(|t| sum_pumps(t, 100, request, false, &mut FrameReport::default()))
                });
                let total = at_depth!(depth, perf_app(), |t| {
                    t.pump();
                    t.pump();
                    let mut total = FrameReport::default();
                    sum_pumps(&mut t, 100, request, true, &mut total);
                    total
                });
                (name, keys(&total, &heap))
            })
            .collect()
    }

    fn perf_app() -> PerfApp {
        let (position, _writer) = ScrollPosition::with_writer(0.0);
        PerfApp {
            label: SharedSignal::new(String::from("label")),
            position,
        }
    }

    #[test]
    fn e3_idle_100_frames_requested() {
        table(
            "idle: 100 frames, each requested (PerfApp)",
            &idle_case(true),
        );
    }

    #[test]
    fn e3_idle_100_pumps_nothing_due() {
        table("idle: 100 pumps, nothing due (PerfApp)", &idle_case(false));
    }

    /// The press counter with its presses counted outside the tree, so the probe sees the taps
    /// landed at every depth.
    #[derive(Clone, StatelessView)]
    struct Counted {
        hits: std::rc::Rc<std::cell::Cell<u32>>,
    }

    impl StatelessView for Counted {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            let hits = self.hits.clone();
            Column::new(vec![
                Text::new("presses").boxed(),
                RawButton::new(Text::new("Press"))
                    .on_pressed(move |_ctx| hits.set(hits.get() + 1))
                    .boxed(),
            ])
        }
    }
    /// Three taps on the press counter's button, each a touch down and up at its centre played
    /// through `perform`, then one pump; the counters are the pumps'.
    #[test]
    fn e3_tap() {
        let columns: Vec<(&'static str, Keys)> = DEPTHS
            .iter()
            .map(|&(name, depth)| {
                let tap = |t_center: LogicalPoint| {
                    Gesture::new()
                        .pointer(Pointer::touch(t_center).down().up())
                        .build()
                };
                let measure_taps = |read: bool| {
                    let hits = std::rc::Rc::new(std::cell::Cell::new(0));
                    at_depth!(depth, Counted { hits: hits.clone() }, |t| {
                        let rects: Vec<_> = t
                            .frame()
                            .render_all::<flui_objects::RenderParagraph>()
                            .iter()
                            .filter_map(|g| g.rect())
                            .collect();
                        let button = rects[1];
                        let center = LogicalPoint::new(
                            (button.left() + button.right()) / 2.0,
                            (button.top() + button.bottom()) / 2.0,
                        );
                        let gesture = tap(center);
                        let mut total = FrameReport::default();
                        let cost = t.measure(|t| {
                            for _ in 0..3 {
                                t.perform(&gesture);
                                t.pump();
                                if read {
                                    total += t.frame().report();
                                }
                            }
                        });
                        assert_eq!(hits.get(), 3, "{name}: every tap lands");
                        (total, cost)
                    })
                };
                let (_, cost) = measure_taps(false);
                let (total, _) = measure_taps(true);
                (name, keys(&total, &cost))
            })
            .collect();
        table("tap x3 then pump (Counted)", &columns);
    }

    /// A 300 ms implicit fade on the presentation's vsync, run as one `pump_for`.
    #[test]
    fn e3_animation() {
        let columns: Vec<(&'static str, Keys)> = DEPTHS
            .iter()
            .map(|&(name, depth)| {
                let shown = SharedSignal::new(true);
                let (report, cost) = at_depth!(
                    depth,
                    Fade {
                        shown: shown.clone()
                    },
                    |t| {
                        shown.set(false);
                        let cost = t.measure(|t| t.pump_for(Duration::from_millis(300)));
                        (t.frame().report().clone(), cost)
                    }
                );
                (name, keys(&report, &cost))
            })
            .collect();
        table("implicit fade, 300 ms pump_for (Fade)", &columns);
    }

    /// One label change over 500 pressable rows.
    #[test]
    fn e3_label_change() {
        let columns: Vec<(&'static str, Keys)> = DEPTHS
            .iter()
            .map(|&(name, depth)| {
                let label = SharedSignal::new(String::from("label 0"));
                let view = ButtonColumn {
                    label: label.clone(),
                    buttons: 500,
                };
                let (report, cost) = at_depth!(depth, view, |t| {
                    t.pump();
                    let cost = t.measure(|t| {
                        label.set(String::from("label 1"));
                        t.pump();
                    });
                    (t.frame().report().clone(), cost)
                });
                (name, keys(&report, &cost))
            })
            .collect();
        table("label change over 500 rows (ButtonColumn)", &columns);
    }

    /// The filter of 3 000 keyed rows.
    #[test]
    fn e3_filter() {
        let columns: Vec<(&'static str, Keys)> = DEPTHS
            .iter()
            .map(|&(name, depth)| {
                let even = SharedSignal::new(false);
                let view = FilteredRows {
                    even_only: even.clone(),
                    memo: false,
                };
                let (report, cost) = at_depth!(depth, view, |t| {
                    t.pump();
                    let cost = t.measure(|t| {
                        even.set(true);
                        t.pump();
                    });
                    (t.frame().report().clone(), cost)
                });
                (name, keys(&report, &cost))
            })
            .collect();
        table("filter 3000 keyed rows (FilteredRows)", &columns);
    }
}
