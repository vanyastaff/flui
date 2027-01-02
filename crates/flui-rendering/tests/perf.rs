//! Perf scenarios of the render pipeline: what a frame of a bare
//! [`PipelineOwner`] costs, counted rather than timed (ADR-0396 §5).
//!
//! The tree is the pipeline's own shape with nothing of a catalog in it: a
//! root that stacks rows in tight strips, each row a repaint and semantics
//! boundary over one leaf bar. A frame here is [`PipelineOwner::run_frame`]
//! applied to a [`SceneHost`], which is what a UI runtime does with a
//! presentation's frame, without views, text or a window.
//!
//! Each `perf_scaling_` scenario changes one bar, frame after frame, on a
//! tree of 500 rows and on one of 5 000, and holds both windows with
//! `Baselines::hold_scaling`: every pipeline counter equal on both trees and
//! held in both files, equal heap counts, and instructions within 5% when
//! `perf.yml`'s `perf-gates` job counts them (ADR-0396 §3). A phase whose cost grows
//! with rows it does not touch fails there, though the counters of its work
//! stay put. The first-frame scenario holds the cost of inserting, laying out,
//! painting and composing a tree of 1 000 rows.
//!
//! The counts are held to one file per scenario in
//! `crates/flui-rendering/perf/baseline/` as `FLUI_PERF_BASELINE` says; the
//! header of `flui-widgets`' `perf` target says how CI checks and blesses
//! them.
//!
//! A target of its own, not a module of `tests/main.rs`: it installs the
//! kit's counting global allocator and reads the environment.

// A scenario's `perf::BaselineHold` writes a bless when it drops; `let _ =` would
// drop it before the scenario's assertions run.
#![deny(let_underscore_drop)]

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::{Leaf, RenderId, Single, Variable};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::{PipelineCounters, PipelineOwner, TextContextHandle};
use flui_rendering::testing::SceneHost;
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderResult, RenderUpdateImpact};
use flui_semantics::SemanticsConfiguration;
use flui_testing::heap::CountingAllocator;
use flui_testing::perf::{BaselineHold, Baselines, Cost, measure};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Every scenario that may hold a file, kept sorted.
const SCENARIOS: &[&str] = &[
    "first_frame_1000_rows",
    "layout_change_large",
    "layout_change_small",
    "paint_change_large",
    "paint_change_small",
    "semantics_change_large",
    "semantics_change_small",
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
const SCALING_FRAMES: usize = 8;

/// The changed frames a `perf_scaling_` window runs before it holds any: an
/// even count, so the window's first frame changes what the last warm one
/// set. A repainted row records its new chunk into the buffer of one the
/// scene owner reclaimed from a version it released (`SceneOwner::restock`),
/// and the first such buffer comes back on the third frame: the two before it
/// grow an empty one, so two warm frames leave one 288-byte allocation in
/// each window.
const WARM_FRAMES: usize = 4;

/// The height of one row's strip, in logical pixels.
const ROW_HEIGHT: f64 = 20.0;

/// The two widths, colors and labels a changed bar alternates between.
const WIDTHS: [f64; 2] = [100.0, 200.0];
const COLORS: [Color; 2] = [Color::RED, Color::BLUE];
const LABELS: [&str; 2] = ["first", "second"];

/// Stacks its children top to bottom, each in a strip as wide as itself and
/// [`ROW_HEIGHT`] tall: tight constraints, so each child is a relayout
/// boundary.
#[derive(Debug)]
struct Strips;

impl flui_foundation::inspect::Inspect for Strips {
    fn kind(&self) -> &'static str {
        "Strips"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Strips {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        let strip = BoxConstraints::tight(Size::new(ctx.constraints().max_width, ROW_HEIGHT));
        let mut top = 0.0;
        for index in 0..ctx.child_count() {
            ctx.layout_child(index, strip)?;
            ctx.position_child(index, Offset::new(0.0, top));
            top += ROW_HEIGHT;
        }
        Ok(ctx.constraints().biggest())
    }
}

/// A row: a repaint and semantics boundary that fills its strip and lays its
/// bar out loosely. Its strip is tight, so the row is the relayout boundary a
/// bar's change stops at, and its boundaries keep it from the other rows.
#[derive(Debug)]
struct Row;

impl flui_foundation::inspect::Inspect for Row {
    fn kind(&self) -> &'static str {
        "Row"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Row {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        let constraints = *ctx.constraints();
        ctx.layout_child(0, constraints.loosen())?;
        Ok(constraints.biggest())
    }

    fn is_repaint_boundary(&self) -> bool {
        true
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
    }
}

/// A leaf bar: a filled rectangle of its width, labeled for semantics.
#[derive(Debug)]
struct Bar {
    width: f64,
    color: Color,
    label: &'static str,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            width: WIDTHS[0],
            color: COLORS[0],
            label: LABELS[0],
        }
    }
}

impl flui_foundation::inspect::Inspect for Bar {
    fn kind(&self) -> &'static str {
        "Bar"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Bar {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx
            .constraints()
            .constrain(Size::new(self.width, ROW_HEIGHT)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let bounds = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(bounds, &Paint::fill(self.color));
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_label(self.label);
    }
}

/// A pipeline over a root of rows and the scene its frames apply to.
struct Rows {
    owner: PipelineOwner,
    scene: SceneHost,
    root: RenderId,
    /// The bar of the middle row, the one a scenario changes; `None` until
    /// [`Self::insert`] adds rows.
    changed: Option<RenderId>,
}

impl Rows {
    /// A pipeline whose 800×600 root holds no rows yet, and an empty scene:
    /// what a first-frame window starts from, built outside it, since the
    /// owner's text context registers the bundled fonts.
    fn empty() -> Self {
        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(Strips));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(800.0, 600.0))));
        Self {
            owner,
            scene: SceneHost::new(),
            root,
            changed: None,
        }
    }

    /// Inserts `rows` rows under the root, each a row over a bar, and runs no
    /// frame.
    fn insert(&mut self, rows: usize) {
        for index in 0..rows {
            let row = self
                .owner
                .insert_child_render_object(self.root, Box::new(Row))
                .expect("BUG: the root is live");
            let bar = self
                .owner
                .insert_child_render_object(row, Box::new(Bar::default()))
                .expect("BUG: the row was just inserted");
            if index == rows / 2 {
                self.changed = Some(bar);
            }
        }
    }

    /// A root of `rows` rows after its first frame, with semantics on when
    /// `semantics` says.
    fn settled(rows: usize, semantics: bool) -> Self {
        let mut tree = Self::empty();
        tree.owner.set_semantics_enabled(semantics);
        // The scenario counts the pass, not the whole walk the testing build compares it with.
        tree.owner.set_semantics_full_walk_check(false);
        tree.insert(rows);
        tree.frame();
        tree
    }

    /// One frame, applied to the scene and shown, as a window presents it.
    fn frame(&mut self) {
        let (result, _) = self.scene.apply(&mut self.owner, PipelineOwner::run_frame);
        result.expect("BUG: the rows lay out and paint without error");
        self.scene.shown();
    }

    /// Sets the changed bar's width, color or label, as `change` says, to the
    /// first of its two values on an even `frame` and the second on an odd
    /// one, then runs a frame.
    fn change(&mut self, change: Change, frame: usize) {
        let pick = frame % 2;
        let changed = self
            .changed
            .expect("BUG: a scenario changes a tree with rows");
        let applied = self
            .owner
            .update_render_object::<Bar>(changed, |bar| match change {
                Change::Layout => {
                    bar.width = WIDTHS[pick];
                    RenderUpdateImpact::LAYOUT
                }
                Change::Paint => {
                    bar.color = COLORS[pick];
                    RenderUpdateImpact::PAINT
                }
                Change::Semantics => {
                    bar.label = LABELS[pick];
                    RenderUpdateImpact::SEMANTICS
                }
            });
        assert!(applied.is_some(), "BUG: the changed bar is live");
        self.frame();
    }
}

/// What a scaling scenario changes on its bar each frame.
#[derive(Debug, Clone, Copy)]
enum Change {
    Layout,
    Paint,
    Semantics,
}

/// Every pipeline counter, by its baseline name, which a scenario holds as
/// its work. `frames_produced` counts the frames that committed a layer tree.
fn work(counters: PipelineCounters) -> [(&'static str, u64); 13] {
    [
        ("layout_passes", counters.layout_passes),
        ("layout_roots", counters.layout_roots),
        ("layout_mark_steps", counters.layout_mark_steps),
        ("nodes_laid_out", counters.nodes_laid_out),
        ("nodes_acquired", counters.nodes_acquired),
        ("nodes_painted", counters.nodes_painted),
        ("nodes_measured", counters.nodes_measured),
        ("canvases_measured", counters.canvases_measured),
        ("layers_produced", counters.layers_produced),
        ("layers_reused", counters.layers_reused),
        ("scene_ops", counters.scene_ops),
        ("semantics_nodes_updated", counters.semantics_nodes_updated),
        ("frames_produced", counters.frames_produced),
    ]
}

/// What [`SCALING_FRAMES`] frames of `change` cost on a settled tree of
/// `rows` rows, after [`WARM_FRAMES`], and the pipeline's work across them.
fn change_cost(rows: usize, change: Change) -> (PipelineCounters, Cost) {
    let mut tree = Rows::settled(rows, matches!(change, Change::Semantics));
    for frame in 0..WARM_FRAMES {
        tree.change(change, frame);
    }
    let before = tree.owner.counters();
    let ((), cost) = measure(|| {
        for frame in 0..SCALING_FRAMES {
            tree.change(change, frame);
        }
    });
    (tree.owner.counters().since(before), cost)
}

/// Runs `change` on the small and the large tree, holds both windows, and
/// asserts that the pipeline did the same work on both: through the hold for
/// the counters its files keep, and on the whole counters beside it.
fn hold_on_both_sizes(
    change: Change,
    small_name: &str,
    large_name: &str,
) -> ([BaselineHold; 2], PipelineCounters) {
    let [small_rows, large_rows] = SCALING_ROWS;
    let (small_work, small) = change_cost(small_rows, change);
    let (large_work, large) = change_cost(large_rows, change);
    let baseline_holds = baselines().hold_scaling(
        (small_name, &work(small_work), &small),
        (large_name, &work(large_work), &large),
    );
    // `PipelineCounters` is non-exhaustive, so a field `work` does not list
    // yet is compared here.
    assert_eq!(
        small_work, large_work,
        "a change of one bar does the same work over {small_rows} rows as over {large_rows}"
    );
    (baseline_holds, small_work)
}

/// A bar's width changes: its row, a relayout boundary, lays it out again
/// and repaints its own layer; the root and the other rows stay laid out and
/// painted. The same over 500 rows as over 5 000.
#[test]
fn perf_scaling_a_relayout_inside_a_boundary_costs_the_same_on_any_tree_size() {
    let (_held, work) =
        hold_on_both_sizes(Change::Layout, "layout_change_small", "layout_change_large");
    let frames = SCALING_FRAMES as u64;
    assert_eq!(work.frames_produced, frames);
    assert_eq!(
        work.layout_roots, frames,
        "one relayout root, the row, per frame"
    );
    assert_eq!(
        work.nodes_laid_out,
        2 * frames,
        "the row and its bar, per frame"
    );
    assert_eq!(
        work.nodes_painted,
        2 * frames,
        "the row and its bar, per frame"
    );
    assert_eq!(
        work.layers_produced, frames,
        "the row's layer alone, per frame"
    );
}

/// A bar's color changes: its row's layer is painted again, nothing is laid
/// out. The same over 500 rows as over 5 000.
#[test]
fn perf_scaling_a_repaint_inside_a_boundary_costs_the_same_on_any_tree_size() {
    let (_held, work) =
        hold_on_both_sizes(Change::Paint, "paint_change_small", "paint_change_large");
    let frames = SCALING_FRAMES as u64;
    assert_eq!(work.frames_produced, frames);
    assert_eq!(work.nodes_laid_out, 0, "a paint change lays nothing out");
    assert_eq!(work.layout_roots, 0, "a paint change schedules no layout");
    assert_eq!(
        work.nodes_painted,
        2 * frames,
        "the row and its bar, per frame"
    );
    assert_eq!(
        work.layers_produced, frames,
        "the row's layer alone, per frame"
    );
}

/// A bar's label changes: semantics assembles its row's boundary again and
/// updates the bar's node, nothing is laid out or painted. The same over 500
/// rows as over 5 000 (the question of the `semantics_assembly` bench's
/// `one_mark`).
#[test]
fn perf_scaling_a_semantics_change_inside_a_boundary_costs_the_same_on_any_tree_size() {
    let (_held, work) = hold_on_both_sizes(
        Change::Semantics,
        "semantics_change_small",
        "semantics_change_large",
    );
    let frames = SCALING_FRAMES as u64;
    assert_eq!(work.nodes_laid_out, 0, "a label change lays nothing out");
    assert_eq!(work.nodes_painted, 0, "a label change paints nothing");
    assert!(
        work.semantics_nodes_updated >= frames,
        "each frame updates the changed bar's node: {work:?}"
    );
}

/// A tree of 1 000 rows inserted and taken through its first frame: what a
/// node costs the pipeline the first time.
#[test]
fn perf_the_first_frame_of_1000_rows() {
    const ROWS: usize = 1_000;
    let mut tree = Rows::empty();
    let ((), cost) = measure(|| {
        tree.insert(ROWS);
        tree.frame();
    });
    let counters = tree.owner.counters();
    let _held = baselines().hold_measured("first_frame_1000_rows", &work(counters), &cost);
    let nodes = 2 * ROWS as u64 + 1;
    assert_eq!(counters.frames_produced, 1);
    assert_eq!(
        counters.nodes_laid_out, nodes,
        "every node is laid out once"
    );
    assert_eq!(counters.nodes_painted, nodes, "every node is painted once");
    assert_eq!(
        counters.layers_produced,
        ROWS as u64 + 1,
        "a layer for each row and one for the root"
    );
}
