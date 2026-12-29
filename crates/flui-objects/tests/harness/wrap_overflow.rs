//! Rows of `RenderWrap` with a maximum number of runs and an overflow indicator
//! (`crates/flui-objects/src/layout/wrap.rs`): the runs past the maximum are hidden, the last
//! run gives up the children the indicator needs room for by the rule of
//! `RenderToolbarItems`' collapsed row, and the indicator is placed at its end; with nothing
//! left over the indicator is hidden. The room held for the indicator is kept under its key, so
//! a relabelled indicator settles; the split a measured layout decides reaches the wrap's
//! `WrapSplit` and its wake. A hidden child is neither painted, hit nor published, and the dry
//! layout and the dry baseline make the layout's choice.
//!
//! Each child is a [`Chip`] inside a semantics container that publishes its label, the
//! indicator's [`INDICATOR`], so one child is seen by paint, hits and semantics. The hosts put
//! the wrap at the root's origin, so the wrap's coordinates are the root's.

use std::cell::{Cell, RefCell};
use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Offset, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, TextDirection};
use flui_objects::{
    RenderAlign, RenderConstrainedBox, RenderSemanticsAnnotations, RenderSliverToBoxAdapter,
    RenderViewport, RenderWrap, WrapAlignment, WrapSplit,
};
use flui_painting::Alignment;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
    PaintContext,
};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{
    BoxQueryRun, FrameRun, Probe, RenderTester, TreeNode, box_node, sliver_node,
    update_render_object,
};
use flui_rendering::traits::{RenderBox, TextBaseline};
use flui_rendering::{RenderError, RenderResult};

use super::{annotated, announced_labels, labelled};

/// The size of every chip unless a row says otherwise.
const CHIP: Size = Size::new(30.0, 20.0);
/// The labels of the chips, in child order.
const LABELS: [&str; 12] = [
    "c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "c10", "c11",
];
/// The labels of the chips' leaves, in child order.
const LEAVES: [&str; 12] = [
    "c0 leaf", "c1 leaf", "c2 leaf", "c3 leaf", "c4 leaf", "c5 leaf", "c6 leaf", "c7 leaf",
    "c8 leaf", "c9 leaf", "c10 leaf", "c11 leaf",
];
/// The label of the indicator, the wrap's last child.
const INDICATOR: &str = "more";
/// The label of the indicator's leaf.
const INDICATOR_LEAF: &str = "more leaf";

// ============================================================================
// The chip
// ============================================================================

/// How an armed [`Chip`] fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    /// Its layout returns an error its parent hands up.
    Refuses,
    /// Its own layout panics: the walk contains the panic, poisons the chip and hands the wrap
    /// a stand-in size, so the wrap's layout returns from a degraded pass.
    Panics,
}

/// A leaf of a size the row can change, which paints its color over its whole size, reports a
/// baseline 4 px above its bottom and predicts its layout. A panic disarms it first, so the row
/// can tell that the failing call ran.
#[derive(Debug)]
struct Chip {
    size: Rc<Cell<Size>>,
    armed: Rc<Cell<Option<Failure>>>,
    color: [f32; 4],
}

impl Inspect for Chip {
    fn kind(&self) -> &'static str {
        "Chip"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for Chip {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        match self.armed.get() {
            Some(Failure::Refuses) => return Err(RenderError::TextContextBusy),
            Some(Failure::Panics) => {
                self.armed.set(None);
                panic!("deliberate test failure in a chip's layout");
            }
            None => {}
        }
        Ok(ctx.constraints().constrain(self.size.get()))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(constraints.constrain(self.size.get()))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        Ok(Some(self.size.get().height - 4.0))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        _baseline: TextBaseline,
        _ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        Ok(Some(constraints.constrain(self.size.get()).height - 4.0))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.size.get().width)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.size.get().width)
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.size.get().height)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.size.get().height)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let rect = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas()
            .draw_rect(rect, &Paint::fill(Color::from_rgba_f32_array(self.color)));
    }
}

/// The color chip `index` paints: its red channel is `index + 1`.
fn chip_color(index: usize) -> [f32; 4] {
    [(index + 1) as f32 / 255.0, 0.0, 0.0, 1.0]
}

/// The color the indicator paints.
const INDICATOR_COLOR: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

// ============================================================================
// The wrap and its hosts
// ============================================================================

/// The chips of a wrap, with the size cell and the failure switch of each, and the indicator's
/// size cell when the wrap has one.
struct Chips {
    sizes: Vec<Rc<Cell<Size>>>,
    armed: Vec<Rc<Cell<Option<Failure>>>>,
    indicator: Option<Rc<Cell<Size>>>,
    indicator_armed: Rc<Cell<Option<Failure>>>,
}

impl Chips {
    /// Chips of `sizes`, in child order, and an indicator of `indicator`'s size.
    fn new(sizes: &[Size], indicator: Option<Size>) -> Self {
        Self {
            sizes: sizes.iter().map(|&size| Rc::new(Cell::new(size))).collect(),
            armed: sizes.iter().map(|_| Rc::new(Cell::new(None))).collect(),
            indicator: indicator.map(|size| Rc::new(Cell::new(size))),
            indicator_armed: Rc::new(Cell::new(None)),
        }
    }

    /// `count` chips of [`CHIP`]'s size and an indicator of `indicator`'s size.
    fn uniform(count: usize, indicator: Option<Size>) -> Self {
        Self::new(&vec![CHIP; count], indicator)
    }

    /// `wrap`, labelled `wrap`, over the chips and the indicator last, told whether it has one.
    fn tree(&self, wrap: RenderWrap) -> TreeNode {
        let mut node = box_node(wrap.with_indicator(self.indicator.is_some())).label("wrap");
        for (index, size) in self.sizes.iter().enumerate() {
            node = node.child(seen(
                LABELS[index],
                box_node(Chip {
                    size: Rc::clone(size),
                    armed: Rc::clone(&self.armed[index]),
                    color: chip_color(index),
                })
                .label(LEAVES[index]),
            ));
        }
        if let Some(size) = &self.indicator {
            node = node.child(seen(
                INDICATOR,
                box_node(Chip {
                    size: Rc::clone(size),
                    armed: Rc::clone(&self.indicator_armed),
                    color: INDICATOR_COLOR,
                })
                .label(INDICATOR_LEAF),
            ));
        }
        node
    }

    /// Gives chip `index` `size` and marks it for layout.
    fn resize(&self, run: &mut FrameRun, index: usize, size: Size) {
        self.sizes[index].set(size);
        let leaf = run.id(LEAVES[index]);
        run.owner_mut().mark_needs_layout(leaf);
    }

    /// Gives the indicator `size` and marks it for layout.
    fn resize_indicator(&self, run: &mut FrameRun, size: Size) {
        self.indicator
            .as_ref()
            .expect("the wrap has an indicator")
            .set(size);
        let indicator = run.id(INDICATOR_LEAF);
        run.owner_mut().mark_needs_layout(indicator);
    }
}

/// `leaf` inside a semantics container that publishes `label`, the node labelled `label`.
fn seen(label: &'static str, leaf: TreeNode) -> TreeNode {
    annotated(RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true))
        .label(label)
        .child(leaf)
}

/// Where a wrap is mounted: alone, or under a scrollable.
#[derive(Clone, Copy, Debug)]
enum Host {
    Alone,
    Scrollable,
}

/// Mounts `wrap` at the root's origin in a 300×300 window, under the constraints `limit`
/// enforces (the node labelled `limit`), and runs a frame with semantics on.
fn mount_in(host: Host, limit: BoxConstraints, wrap: TreeNode) -> FrameRun {
    let aligned = box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(
        box_node(Mounted::new(RenderConstrainedBox::new(limit)))
            .label("limit")
            .child(wrap),
    );
    let root = match host {
        Host::Alone => aligned,
        Host::Scrollable => box_node(RenderViewport::new(AxisDirection::TopToBottom))
            .child(sliver_node(RenderSliverToBoxAdapter::new()).child(aligned)),
    };
    RenderTester::mount(root)
        .with_size(Size::new(300.0, 300.0))
        .with_semantics_enabled()
        .run_frame()
}

fn mount(limit: BoxConstraints, wrap: TreeNode) -> FrameRun {
    mount_in(Host::Alone, limit, wrap)
}

/// At most `width` wide and 200 tall.
fn up_to(width: f64) -> BoxConstraints {
    BoxConstraints::new(0.0, width, 0.0, 200.0)
}

/// Sets the constraints the node labelled `limit` enforces.
fn limit_to(run: &mut FrameRun, limit: BoxConstraints) {
    let id = run.id("limit");
    update_render_object::<Mounted<RenderConstrainedBox>>(run.owner_mut(), id, |object| {
        object.update(&mut RenderConstrainedBox::new(limit))
    });
}

/// Changes the wrap through `edit`, applying the impact it reports, and runs a frame.
fn edit_wrap(
    run: &mut FrameRun,
    edit: impl FnOnce(&mut RenderWrap) -> flui_rendering::RenderUpdateImpact,
) {
    let id = run.id("wrap");
    update_render_object::<RenderWrap>(run.owner_mut(), id, edit);
    run.pump();
}

/// Lays the wrap out again with nothing changed.
fn relayout(run: &mut FrameRun) {
    let id = run.id("wrap");
    run.owner_mut().mark_needs_layout(id);
    run.pump();
}

fn max_runs(runs: usize) -> Option<NonZeroUsize> {
    NonZeroUsize::new(runs)
}

// ============================================================================
// Readers
// ============================================================================

/// What the wrap's layout reports: the children it shows before the indicator, whether it
/// shows the indicator (`None` for a wrap without one) and the room it holds for it.
#[derive(Debug, PartialEq)]
struct Facts {
    shown: u64,
    indicator_shown: Option<bool>,
    reserve: Option<f64>,
}

fn facts(run: &FrameRun) -> Facts {
    let snapshot = run.render_snapshot();
    let wrap = snapshot
        .find_by_kind("RenderWrap")
        .unique()
        .expect("one wrap");
    Facts {
        shown: wrap
            .fact_as::<u64>("shown")
            .expect("the wrap reports what it shows"),
        indicator_shown: wrap.fact_as::<bool>("indicator_shown").ok(),
        reserve: wrap.fact_as::<f64>("reserve").ok(),
    }
}

/// Whether the wrap's last committed layout left it clipping to its size.
fn clips(run: &FrameRun) -> bool {
    let snapshot = run.render_snapshot();
    let wrap = snapshot
        .find_by_kind("RenderWrap")
        .unique()
        .expect("one wrap");
    wrap.fact_as::<bool>("has_visual_overflow")
        .expect("the wrap reports whether it clips")
}

/// The labels of the children whose color the frame paints, in child order, the indicator
/// last.
fn painted(run: &FrameRun, chips: &Chips) -> Vec<&'static str> {
    let drawn = run.draw_list().colors();
    let paints = |color: [f32; 4]| drawn.contains(&Color::from_rgba_f32_array(color));
    let mut labels = (0..chips.sizes.len())
        .filter(|&index| paints(chip_color(index)))
        .map(|index| LABELS[index])
        .collect::<Vec<&'static str>>();
    if chips.indicator.is_some() && paints(INDICATOR_COLOR) {
        labels.push(INDICATOR);
    }
    labels
}

/// The labels the semantics tree publishes of the chips, in child order, and of the indicator,
/// last.
fn published(run: &FrameRun) -> Vec<String> {
    let announced = announced_labels(run);
    LABELS
        .iter()
        .chain(std::iter::once(&INDICATOR))
        .filter(|label| announced.iter().any(|each| each == *label))
        .map(|label| (*label).to_owned())
        .collect()
}

/// The slots among the wrap's first `slots` children that it visits for semantics.
fn visited_for_semantics(run: &FrameRun, slots: usize) -> Vec<usize> {
    let id = run.id("wrap");
    let size = run.box_geometry(id);
    let wrap = run
        .owner()
        .render_object::<RenderWrap>(id)
        .expect("the wrap is a RenderWrap");
    (0..slots)
        .filter(|&slot| RenderBox::visits_child_for_semantics(wrap, slot, size))
        .collect()
}

/// Whether a hit at the centre of where the node labelled `label` lies reaches it.
fn hit_at_its_centre(run: &FrameRun, label: &str) -> bool {
    let id = run.id(label);
    let at = run.offset(id);
    let size = run.box_geometry(id);
    run.hit(at.dx + size.width / 2.0, at.dy + size.height / 2.0)
        .contains(&id)
}

/// The offsets of the first `count` chips.
fn offsets(run: &FrameRun, count: usize) -> Vec<Offset> {
    LABELS[..count]
        .iter()
        .map(|label| run.offset(run.id(label)))
        .collect()
}

/// The offsets of `count` chips of [`CHIP`]'s size in runs of three from the top left.
fn grid(count: usize) -> Vec<Offset> {
    (0..count)
        .map(|index| Offset::new((index % 3) as f64 * 30.0, (index / 3) as f64 * 20.0))
        .collect()
}

/// Holds every box's predictions to the layout it committed: the dry layout at its size, the
/// dry baseline at its baseline, and intrinsics that are finite with each minimum at most its
/// maximum.
fn assert_predicts(run: &mut FrameRun, case: &str) {
    if let Err(mispredictions) = run.check_predictions() {
        panic!("{case}: {mispredictions}");
    }
}

/// Asserts what the wrap shows: `shown` is the labels painted, published and hit in child
/// order, the indicator last when it is shown, and no other child is painted, published or hit.
fn assert_shows(run: &FrameRun, chips: &Chips, shown: &[&str], case: &str) {
    assert_eq!(painted(run, chips), shown, "{case}: painted");
    assert_eq!(published(run), shown, "{case}: published");
    for label in &LABELS[..chips.sizes.len()] {
        assert_eq!(
            hit_at_its_centre(run, label),
            shown.contains(label),
            "{case}: `{label}` is hit only when it is shown"
        );
    }
    if chips.indicator.is_some() {
        assert_eq!(
            hit_at_its_centre(run, INDICATOR),
            shown.contains(&INDICATOR),
            "{case}: the indicator is hit only when it is shown"
        );
    }
}

// ============================================================================
// Rows
// ============================================================================

/// A wrap lays out at most `max_runs` runs and hides the children after the last: the runs it
/// keeps are where a wrap without a maximum puts them, and its size holds them alone. A
/// maximum the children do not reach hides nothing. A negative or non-finite spacing or run
/// spacing lays out as 0.
pub(super) fn harness_wrap_stops_after_its_maximum_runs() {
    let chips = Chips::uniform(8, None);
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_run_spacing(4.0)
                .with_max_runs(max_runs(2)),
        ),
    );
    let wrap = run.id("wrap");
    assert_eq!(run.box_geometry(wrap), Size::new(90.0, 44.0));
    let expected = grid(6)
        .into_iter()
        .map(|at| Offset::new(at.dx, at.dy * 24.0 / 20.0))
        .collect::<Vec<Offset>>();
    assert_eq!(offsets(&run, 6), expected);
    assert_eq!(
        facts(&run),
        Facts {
            shown: 6,
            indicator_shown: None,
            reserve: None
        }
    );
    assert_shows(&run, &chips, &LABELS[..6], "two runs");
    assert_predicts(&mut run, "two runs");
    let snapshot = run.render_snapshot();
    let node = snapshot
        .find_by_kind("RenderWrap")
        .unique()
        .expect("one wrap");
    assert_eq!(
        node.get::<u64>("max_runs"),
        Ok(2),
        "the wrap describes its maximum"
    );

    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(1)));
    assert_eq!(run.box_geometry(wrap), Size::new(90.0, 20.0));
    assert_eq!(facts(&run).shown, 3);
    assert_shows(&run, &chips, &LABELS[..3], "one run");
    assert_predicts(&mut run, "one run");

    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(3)));
    assert_eq!(run.box_geometry(wrap), Size::new(90.0, 68.0));
    assert_eq!(facts(&run).shown, 8);
    assert_shows(
        &run,
        &chips,
        &LABELS[..8],
        "a maximum the children reach exactly",
    );
    assert_predicts(&mut run, "three runs");

    // A vertical wrap counts its runs across.
    let chips = Chips::uniform(8, None);
    let mut run = mount(
        BoxConstraints::new(0.0, 200.0, 0.0, 60.0),
        chips.tree(
            RenderWrap::new()
                .with_direction(Axis::Vertical)
                .with_max_runs(max_runs(2)),
        ),
    );
    assert_eq!(run.box_geometry(run.id("wrap")), Size::new(60.0, 60.0));
    assert_eq!(run.offset(run.id("c5")), Offset::new(30.0, 40.0));
    assert_shows(&run, &chips, &LABELS[..6], "vertical");
    assert_predicts(&mut run, "vertical");

    // A negative or non-finite spacing or run spacing lays out as 0, set by the builders or by
    // `update_configuration` over a wrap built with 5: three chips of 40 under 100, in two runs
    // without a maximum and in one run, beside an indicator 10 wide, with one.
    for maximum in [None, max_runs(1)] {
        let layout_of = |wrap: RenderWrap, update: Option<f64>| {
            let chips = Chips::new(&[Size::new(40.0, 20.0); 3], Some(Size::new(10.0, 20.0)));
            let mut run = mount(up_to(100.0), chips.tree(wrap.with_max_runs(maximum)));
            if let Some(spacing) = update {
                edit_wrap(&mut run, |wrap| {
                    wrap.update_configuration(
                        Axis::Horizontal,
                        WrapAlignment::Start,
                        spacing,
                        WrapAlignment::Start,
                        spacing,
                        flui_objects::WrapCrossAlignment::Start,
                    )
                });
            }
            (
                offsets(&run, 3),
                run.offset(run.id(INDICATOR)),
                run.box_geometry(run.id("wrap")),
                facts(&run),
                clips(&run),
            )
        };
        let zero = layout_of(RenderWrap::new(), None);
        for spacing in [-10.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let built = RenderWrap::new()
                .with_spacing(spacing)
                .with_run_spacing(spacing);
            assert_eq!(layout_of(built, None), zero, "{spacing} built, {maximum:?}");
            let five = RenderWrap::new().with_spacing(5.0).with_run_spacing(5.0);
            assert_eq!(
                layout_of(five, Some(spacing)),
                zero,
                "{spacing} updated, {maximum:?}"
            );
        }
    }
}

/// With children left over the indicator ends the last run kept, which gives up the children
/// it has no room for beside the indicator, by the leading-run rule: the spacing counts before
/// the indicator, a right-to-left run starts it at the left, an alignment places it as one
/// more child of the run, its cross extent counts in its run, a run with no room for any
/// child holds the indicator alone, and the run's own children compete for its room.
pub(super) fn harness_wrap_places_its_indicator_at_the_end_of_the_last_run() {
    let indicator = Size::new(20.0, 20.0);

    let chips = Chips::uniform(8, Some(indicator));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(2))),
    );
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::new(60.0, 20.0));
    assert_eq!(offsets(&run, 5), grid(5));
    assert_eq!(run.box_geometry(run.id("wrap")), Size::new(90.0, 40.0));
    assert_eq!(
        facts(&run),
        Facts {
            shown: 5,
            indicator_shown: Some(true),
            reserve: Some(20.0)
        }
    );
    assert_shows(
        &run,
        &chips,
        &["c0", "c1", "c2", "c3", "c4", INDICATOR],
        "left to right",
    );
    assert_predicts(&mut run, "left to right");

    // The spacing between the chips and before the indicator is held with its room: three
    // chips and two gaps fill a run, so the third chip and the narrow indicator, which would
    // fit beside two chips without their gaps, give way to two chips, two gaps and the
    // indicator.
    let chips = Chips::uniform(8, Some(Size::new(10.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_spacing(5.0)
                .with_max_runs(max_runs(2)),
        ),
    );
    assert_eq!(run.offset(run.id("c2")), Offset::new(70.0, 0.0));
    assert_eq!(run.offset(run.id("c4")), Offset::new(35.0, 20.0));
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::new(70.0, 20.0));
    assert_eq!(facts(&run).shown, 5);
    assert_predicts(&mut run, "spacing");

    // Right to left: the run starts at the right, so the indicator, its last child, is at the
    // left of the run.
    let chips = Chips::uniform(8, Some(indicator));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_spacing(5.0)
                .with_text_direction(TextDirection::Rtl)
                .with_max_runs(max_runs(2)),
        ),
    );
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::new(10.0, 20.0));
    assert_eq!(run.offset(run.id("c3")), Offset::new(70.0, 20.0));
    assert_predicts(&mut run, "right to left");

    // Centred: the indicator is one of the run's children, so the run of two chips and the
    // indicator is centred as a whole on the wrap's width.
    let chips = Chips::uniform(8, Some(indicator));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_alignment(WrapAlignment::Center)
                .with_max_runs(max_runs(2)),
        ),
    );
    assert_eq!(run.offset(run.id("c3")), Offset::new(5.0, 20.0));
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::new(65.0, 20.0));
    assert_predicts(&mut run, "centred");

    // A taller indicator makes its run taller.
    let chips = Chips::uniform(8, Some(Size::new(20.0, 30.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(2))),
    );
    assert_eq!(run.box_geometry(run.id("wrap")), Size::new(90.0, 50.0));
    assert_predicts(&mut run, "a taller indicator");

    // Vertical: the room is held along the height.
    let chips = Chips::uniform(8, Some(Size::new(30.0, 10.0)));
    let mut run = mount(
        BoxConstraints::new(0.0, 200.0, 0.0, 100.0),
        chips.tree(
            RenderWrap::new()
                .with_direction(Axis::Vertical)
                .with_max_runs(max_runs(1)),
        ),
    );
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::new(0.0, 80.0));
    assert_eq!(facts(&run).shown, 4);
    assert_eq!(run.box_geometry(run.id("wrap")), Size::new(30.0, 90.0));
    assert_predicts(&mut run, "vertical");

    // No room for a chip beside the indicator: the run holds the indicator alone.
    let chips = Chips::new(&[Size::new(90.0, 20.0); 3], Some(indicator));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(1))),
    );
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::ZERO);
    assert_eq!(run.box_geometry(run.id("wrap")), Size::new(20.0, 20.0));
    assert_shows(&run, &chips, &[INDICATOR], "the indicator alone");
    assert_predicts(&mut run, "the indicator alone");

    // The last run kept competes from its own first child: a wide chip alone in the first run
    // takes no room from the second.
    let mut sizes = vec![Size::new(30.0, 20.0); 6];
    sizes[0] = Size::new(90.0, 20.0);
    let chips = Chips::new(&sizes, Some(indicator));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(2))),
    );
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::new(60.0, 20.0));
    assert_eq!(run.box_geometry(run.id("wrap")), Size::new(90.0, 40.0));
    assert_shows(
        &run,
        &chips,
        &["c0", "c1", "c2", INDICATOR],
        "a wide first run",
    );
    assert_predicts(&mut run, "a wide first run");

    // The intrinsic height splits the last run as the layout does: the tall third chip gives
    // way to the indicator, so the run is as tall as the first two.
    let mut sizes = vec![Size::new(30.0, 20.0); 4];
    sizes[2] = Size::new(30.0, 40.0);
    let chips = Chips::new(&sizes, Some(indicator));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(1))),
    );
    let id = run.id("wrap");
    assert_eq!(run.box_geometry(id), Size::new(80.0, 20.0));
    assert_eq!(
        (
            run.min_intrinsic_height(id, 100.0),
            run.max_intrinsic_height(id, 100.0)
        ),
        (20.0, 20.0),
        "the intrinsic height holds the room for the indicator"
    );
    assert_predicts(&mut run, "a tall chip hidden");
}

/// With nothing left over the indicator is hidden and takes no part in the runs: six chips
/// fill two runs exactly though the indicator would not fit after them, a wrap without a
/// maximum never shows it, and a wrap whose only child is the indicator shows nothing. The
/// wrap holds no room for it.
pub(super) fn harness_wrap_hides_its_indicator_when_everything_fits() {
    let indicator = Size::new(20.0, 20.0);
    for (count, maximum, case) in [
        (5, max_runs(2), "room to spare"),
        (6, max_runs(2), "two runs filled exactly"),
        (12, None, "no maximum"),
    ] {
        let chips = Chips::uniform(count, Some(indicator));
        let mut run = mount(
            up_to(100.0),
            chips.tree(RenderWrap::new().with_max_runs(maximum)),
        );
        assert_eq!(
            facts(&run),
            Facts {
                shown: count as u64,
                indicator_shown: Some(false),
                reserve: None,
            },
            "{case}"
        );
        assert_eq!(
            run.box_geometry(run.id("wrap")),
            Size::new(90.0, (count.div_ceil(3) * 20) as f64),
            "{case}: the size holds the chips alone"
        );
        assert_shows(&run, &chips, &LABELS[..count], case);
        assert_predicts(&mut run, case);
    }

    let chips = Chips::uniform(0, Some(indicator));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(1))),
    );
    assert_eq!(run.box_geometry(run.id("wrap")), Size::ZERO);
    assert_eq!(facts(&run).indicator_shown, Some(false));
    assert_shows(&run, &chips, &[], "the indicator alone");
    assert_predicts(&mut run, "the indicator alone");
}

/// A measured layout writes how many children it shows and hides to the wrap's split, the
/// indicator in neither count, and runs the split's wake when either count changed, with the
/// split already written and no borrow of it held. A layout that changes neither runs nothing.
/// A change written while no wake is installed, or whose wake panicked, is delivered by the
/// next layout; a removed wake is not run.
pub(super) fn harness_wrap_reports_the_number_of_hidden_children() {
    let split = WrapSplit::new();
    assert_eq!((split.shown(), split.hidden()), (None, None));
    let chips = Chips::uniform(8, Some(Size::new(20.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_max_runs(max_runs(2))
                .with_split(split.clone()),
        ),
    );
    assert_eq!((split.shown(), split.hidden()), (Some(5), Some(3)));

    let seen = Rc::new(RefCell::new(Vec::<(Option<usize>, Option<usize>)>::new()));
    let panics = Rc::new(Cell::new(0_u32));
    split.set_wake(Some(Rc::new({
        let split = split.clone();
        let seen = Rc::clone(&seen);
        let panics = Rc::clone(&panics);
        move || {
            seen.borrow_mut().push((split.shown(), split.hidden()));
            if panics.get() > 0 {
                panics.set(panics.get() - 1);
                panic!("deliberate test failure of a wrap's wake");
            }
        }
    })));
    let wakes = || seen.borrow().clone();

    // The first layout's change was written with no wake: the next layout delivers it.
    relayout(&mut run);
    assert_eq!(wakes(), [(Some(5), Some(3))], "the change owed");
    relayout(&mut run);
    assert_eq!(wakes().len(), 1, "a layout that changes nothing");

    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(1)));
    assert_eq!(
        wakes()[1..],
        [(Some(2), Some(6))],
        "the wake reads the new split"
    );

    // Only the shown count changes: a chip that fitted goes.
    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(4)));
    assert_eq!(wakes()[2..], [(Some(8), Some(0))]);
    let last = run.id(LABELS[7]);
    assert!(run.owner_mut().remove_render_object(last) > 0);
    run.pump();
    assert_eq!(
        wakes()[3..],
        [(Some(7), Some(0))],
        "a change of the shown count alone"
    );

    // A wake that panics poisons the wrap's layout and leaves the change owed.
    panics.set(1);
    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(1)));
    assert_eq!(wakes().len(), 5, "the panicking wake ran");
    assert!(
        run.owner().is_layout_poisoned(run.id("wrap")),
        "premise: the wake's panic failed the layout"
    );
    relayout(&mut run);
    assert_eq!(
        wakes()[5..],
        [(Some(2), Some(5))],
        "the panicked delivery is owed"
    );
    relayout(&mut run);
    assert_eq!(wakes().len(), 6, "and delivered once");

    // A wake that replaces itself runs with no borrow of the split held.
    let later = Rc::new(Cell::new(0_u32));
    split.set_wake(Some(Rc::new({
        let split = split.clone();
        let later = Rc::clone(&later);
        move || {
            let later = Rc::clone(&later);
            split.set_wake(Some(Rc::new(move || later.set(later.get() + 1))));
            let _read = format!("{split:?}");
        }
    })));
    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(2)));
    assert!(
        !run.owner().is_layout_poisoned(run.id("wrap")),
        "a wake that replaces itself is not refused"
    );
    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(1)));
    assert_eq!(later.get(), 1, "the wake it installed runs next");

    split.set_wake(None);
    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(2)));
    assert_eq!(later.get(), 1, "a removed wake is not run");
    assert_eq!((split.shown(), split.hidden()), (Some(5), Some(2)));

    // Without a maximum nothing is hidden.
    edit_wrap(&mut run, |wrap| wrap.set_max_runs(None));
    assert_eq!((split.shown(), split.hidden()), (Some(7), Some(0)));
}

/// The room held for the indicator only widens while its key holds, so an indicator relabelled
/// with the hidden count settles though its width alternates with the count's parity: without
/// the room kept, the split would swing between 3 and 6 hidden for ever. The wrap keeps the
/// room for the widest label and places the narrower one in it. An indicator told its count that
/// resizes at one count settles too.
pub(super) fn harness_wrap_split_is_stable_when_the_indicator_changes_width() {
    /// The width of a label for `hidden` children: wide for an odd count.
    fn label_width(hidden: usize) -> f64 {
        if hidden % 2 == 1 { 40.0 } else { 10.0 }
    }
    let split = WrapSplit::new();
    let chips = Chips::new(&[Size::new(10.0, 20.0); 12], Some(Size::new(10.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_max_runs(max_runs(1))
                .with_split(split.clone()),
        ),
    );
    let mut counts = vec![split.hidden().expect("a measured layout")];
    for _ in 0..12 {
        let hidden = *counts.last().expect("a count");
        chips.resize_indicator(&mut run, Size::new(label_width(hidden), 20.0));
        run.pump();
        let now = split.hidden().expect("a measured layout");
        if now == hidden {
            break;
        }
        counts.push(now);
    }
    assert_eq!(counts, [3, 6], "the count grows once and settles");
    assert_eq!(
        facts(&run),
        Facts {
            shown: 6,
            indicator_shown: Some(true),
            reserve: Some(40.0)
        }
    );
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::new(60.0, 0.0));
    assert_eq!(run.box_geometry(run.id(INDICATOR)).width, 10.0);
    assert_predicts(&mut run, "settled");

    // An indicator told its count that resizes at one count, as an animated label does: two
    // pixels a frame toward 38 wide for five hidden and 26 for six, the count told after each
    // frame whose split changed, as the widget's rebuild tells it. Seven chips fit beside 30 and
    // six beside more. The width five held when the split moved past it keeps the split at six
    // while the label shrinks back below 30.
    let split = WrapSplit::new();
    let chips = Chips::new(&[Size::new(10.0, 20.0); 12], Some(Size::new(26.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_max_runs(max_runs(1))
                .with_indicator_count(5)
                .with_split(split.clone()),
        ),
    );
    let target = |hidden: usize| if hidden == 5 { 38.0 } else { 26.0 };
    let mut width = 26.0_f64;
    let mut counts = vec![split.hidden().expect("a measured layout")];
    for _ in 0..24 {
        let hidden = split.hidden().expect("a measured layout");
        let id = run.id("wrap");
        update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| {
            wrap.set_indicator_count(hidden)
        });
        width += (target(hidden) - width).clamp(-2.0, 2.0);
        chips.resize_indicator(&mut run, Size::new(width, 20.0));
        run.pump();
        let now = split.hidden().expect("a measured layout");
        if counts.last() != Some(&now) {
            counts.push(now);
        }
    }
    assert_eq!(counts, [5, 6], "the split moves once and settles");
    assert_eq!(width, 26.0, "premise: the label settled");
    assert_eq!(
        facts(&run),
        Facts {
            shown: 6,
            indicator_shown: Some(true),
            reserve: Some(32.0)
        },
        "an animated label"
    );

    // Built with zero, the count before the first layout, the indicator keeps no width for it:
    // four chips of 40 under 100 leave one beside an indicator 50 wide, and told the three it
    // hides and measured 10 wide, it holds its own width, so two fit, and the layout after it
    // and a dry layout hold the same room.
    let chips = Chips::new(&[Size::new(40.0, 20.0); 4], Some(Size::new(50.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_max_runs(max_runs(1))
                .with_indicator_count(0),
        ),
    );
    assert_eq!(facts(&run).shown, 1, "premise: one chip beside 50");
    let id = run.id("wrap");
    update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| wrap.set_indicator_count(3));
    chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
    run.pump();
    let first = Facts {
        shown: 2,
        indicator_shown: Some(true),
        reserve: Some(10.0),
    };
    assert_eq!(facts(&run), first, "the first count after zero");
    assert_predicts(&mut run, "the first count after zero");
    relayout(&mut run);
    assert_eq!(facts(&run), first, "the layout after it");
}

/// A hidden child keeps the offset it had and stays mounted, and is neither painted, hit nor
/// published, though it lies inside the wrap; shown again, it is all three.
pub(super) fn harness_wrap_hidden_children_are_not_hit_or_published() {
    let chips = Chips::uniform(8, Some(Size::new(20.0, 20.0)));
    let mut run = mount(
        BoxConstraints::tight(Size::new(100.0, 100.0)),
        chips.tree(RenderWrap::new()),
    );
    assert_shows(&run, &chips, &LABELS[..8], "no maximum");
    assert_eq!(run.offset(run.id("c6")), Offset::new(0.0, 40.0));

    edit_wrap(&mut run, |wrap| wrap.set_max_runs(max_runs(2)));
    assert_eq!(
        run.offset(run.id("c6")),
        Offset::new(0.0, 40.0),
        "premise: a hidden child keeps its offset, inside the wrap"
    );
    assert_eq!(
        run.box_geometry(run.id("wrap")),
        Size::new(100.0, 100.0),
        "premise: the wrap covers where the hidden child lies"
    );
    assert_shows(
        &run,
        &chips,
        &["c0", "c1", "c2", "c3", "c4", INDICATOR],
        "two runs",
    );
    assert_predicts(&mut run, "two runs");

    edit_wrap(&mut run, |wrap| wrap.set_max_runs(None));
    assert_shows(&run, &chips, &LABELS[..8], "shown again");
}

/// A wrap without a maximum lays out as one with a maximum its children do not reach and as
/// one built without the setting: the same offsets, size, baseline, dry layout and intrinsic
/// sizes. An indicator takes no part in the intrinsic sizes along the main axis, so the
/// minimum is never above the maximum however wide the indicator is.
pub(super) fn harness_wrap_without_a_maximum_lays_out_as_before() {
    let sizes = [
        Size::new(30.0, 20.0),
        Size::new(50.0, 10.0),
        Size::new(20.0, 30.0),
        Size::new(40.0, 20.0),
        Size::new(60.0, 25.0),
    ];
    let layout_of = |wrap: RenderWrap| {
        let chips = Chips::new(&sizes, None);
        let mut run = mount(up_to(100.0), chips.tree(wrap.with_spacing(5.0)));
        let id = run.id("wrap");
        assert_predicts(&mut run, "a wrap that hides nothing");
        (
            offsets(&run, sizes.len()),
            run.box_geometry(id),
            run.dry_baseline(id, up_to(100.0), TextBaseline::Alphabetic),
            run.max_intrinsic_width(id, f64::INFINITY),
            run.min_intrinsic_height(id, 100.0),
        )
    };
    let before = layout_of(RenderWrap::new());
    assert_eq!(before.1, Size::new(85.0, 75.0), "premise: three runs");
    assert_eq!(layout_of(RenderWrap::new().with_max_runs(None)), before);
    assert_eq!(
        layout_of(RenderWrap::new().with_max_runs(max_runs(3))),
        before
    );

    for (sizes, indicator, min, max) in [
        (&[Size::new(30.0, 20.0); 3][..], 50.0, 30.0, 100.0),
        (&[Size::new(10.0, 20.0)][..], 50.0, 10.0, 10.0),
        (&[][..], 50.0, 0.0, 0.0),
    ] {
        let chips = Chips::new(sizes, Some(Size::new(indicator, 20.0)));
        let mut run = mount(
            up_to(100.0),
            chips.tree(
                RenderWrap::new()
                    .with_spacing(5.0)
                    .with_max_runs(max_runs(1)),
            ),
        );
        let id = run.id("wrap");
        assert_eq!(
            (
                run.min_intrinsic_width(id, f64::INFINITY),
                run.max_intrinsic_width(id, f64::INFINITY)
            ),
            (min, max),
            "{} chips: the indicator is not in the intrinsic widths",
            sizes.len()
        );
        assert_predicts(&mut run, "intrinsic widths");
    }
    let chips = Chips::new(&[Size::new(20.0, 30.0); 3], Some(Size::new(20.0, 50.0)));
    let mut run = mount(
        BoxConstraints::new(0.0, 200.0, 0.0, 100.0),
        chips.tree(
            RenderWrap::new()
                .with_direction(Axis::Vertical)
                .with_max_runs(max_runs(1)),
        ),
    );
    let id = run.id("wrap");
    assert_eq!(
        (
            run.min_intrinsic_height(id, f64::INFINITY),
            run.max_intrinsic_height(id, f64::INFINITY)
        ),
        (30.0, 90.0),
        "vertical: the indicator is not in the intrinsic heights"
    );
}

/// The room held for an indicator that grew is kept when it shrinks again, so the split stays,
/// and the narrower indicator sits in the room. A dry layout takes the room kept, so it
/// predicts the size and baseline of a run that holds one chip where the indicator's own width
/// would leave room for three.
pub(super) fn harness_wrap_keeps_its_reserve_when_the_indicator_shrinks() {
    let chips = Chips::uniform(8, Some(Size::new(20.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(2))),
    );
    assert_eq!(facts(&run).shown, 5);

    chips.resize_indicator(&mut run, Size::new(50.0, 20.0));
    run.pump();
    assert_eq!(
        facts(&run).shown,
        4,
        "the wider indicator takes a chip's room"
    );
    chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
    run.pump();
    assert_eq!(
        facts(&run),
        Facts {
            shown: 4,
            indicator_shown: Some(true),
            reserve: Some(50.0)
        },
        "the room is kept"
    );
    assert_eq!(run.offset(run.id(INDICATOR)), Offset::new(30.0, 20.0));
    assert_predicts(&mut run, "kept");
    relayout(&mut run);
    assert_eq!(facts(&run).reserve, Some(50.0), "and kept again");

    // One run: the dry layout takes the room kept, not the indicator's width. The second chip
    // is short, so the baseline tells which chips the run holds.
    let mut sizes = [CHIP; 8];
    sizes[1] = Size::new(30.0, 10.0);
    let chips = Chips::new(&sizes, Some(Size::new(50.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(1))),
    );
    chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
    run.pump();
    let id = run.id("wrap");
    assert_eq!(run.box_geometry(id), Size::new(40.0, 20.0));
    assert_eq!(run.dry_layout(id, up_to(100.0)), Size::new(40.0, 20.0));
    assert_eq!(
        run.dry_baseline(id, up_to(100.0), TextBaseline::Alphabetic),
        Some(16.0),
        "the dry baseline reads the chip and the indicator the layout keeps"
    );
    assert_predicts(&mut run, "one run");
}

/// The room kept is dropped when a part of its key changes: a child the runs read changes its
/// main-axis size (the hidden one past the runs too, though not one after it), or the
/// constraints, the spacing, the direction or the maximum change. The room starts again from
/// the indicator's width. A change of a child's cross-axis size keeps it. An indicator told the
/// count it was built with holds the widest width it last measured for each count.
pub(super) fn harness_wrap_drops_its_reserve_when_a_child_changes_size() {
    /// A wrap whose room of 50 is kept for an indicator of 10.
    fn kept(wrap: RenderWrap) -> (Chips, FrameRun) {
        let chips = Chips::uniform(8, Some(Size::new(50.0, 20.0)));
        let mut run = mount(up_to(100.0), chips.tree(wrap.with_max_runs(max_runs(2))));
        chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
        run.pump();
        assert_eq!(facts(&run).reserve, Some(50.0), "premise: the room is kept");
        assert_eq!(facts(&run).shown, 4, "premise");
        (chips, run)
    }

    /// Turns the wrap's runs into columns, its other configuration as built.
    fn vertical(run: &mut FrameRun) {
        let id = run.id("wrap");
        update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| {
            wrap.update_configuration(
                Axis::Vertical,
                WrapAlignment::Start,
                0.0,
                WrapAlignment::Start,
                0.0,
                flui_objects::WrapCrossAlignment::Start,
            )
        });
    }

    let (chips, mut run) = kept(RenderWrap::new());
    chips.resize(&mut run, 0, Size::new(20.0, 20.0));
    run.pump();
    assert_eq!(
        facts(&run),
        Facts {
            shown: 6,
            indicator_shown: Some(true),
            reserve: Some(10.0)
        },
        "a shown child changes width"
    );
    assert_predicts(&mut run, "a shown child changes width");

    // The seventh chip is the first the runs leave out, which they read; the eighth they do not.
    for (case, index, room) in [
        ("the hidden child the runs read changes width", 6, 10.0),
        ("a hidden child after it changes width", 7, 50.0),
    ] {
        let (chips, mut run) = kept(RenderWrap::new());
        chips.resize(&mut run, index, Size::new(20.0, 20.0));
        run.pump();
        assert_eq!(facts(&run).reserve, Some(room), "{case}");
    }

    let (chips, mut run) = kept(RenderWrap::new());
    chips.resize(&mut run, 0, Size::new(30.0, 25.0));
    run.pump();
    assert_eq!(facts(&run).reserve, Some(50.0), "a child changes height");

    // Each change, and the room it starts from: the indicator's extent along the main axis,
    // 10 wide and 20 tall.
    type Change = fn(&mut FrameRun);
    let changes: [(&str, Change, f64); 5] = [
        ("the constraints", |run| limit_to(run, up_to(110.0)), 10.0),
        (
            "the constraints' other axis",
            |run| limit_to(run, BoxConstraints::new(0.0, 100.0, 0.0, 190.0)),
            10.0,
        ),
        (
            "the spacing",
            |run| {
                let id = run.id("wrap");
                update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| {
                    wrap.update_configuration(
                        Axis::Horizontal,
                        WrapAlignment::Start,
                        1.0,
                        WrapAlignment::Start,
                        0.0,
                        flui_objects::WrapCrossAlignment::Start,
                    )
                });
            },
            10.0,
        ),
        (
            "the direction, in a box short enough to leave chips out",
            |run| {
                vertical(run);
                limit_to(run, BoxConstraints::new(0.0, 100.0, 0.0, 60.0));
            },
            20.0,
        ),
        (
            "the maximum",
            |run| {
                let id = run.id("wrap");
                update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| {
                    wrap.set_max_runs(max_runs(1))
                });
            },
            10.0,
        ),
    ];
    for (case, change, room) in changes {
        let (_chips, mut run) = kept(RenderWrap::new());
        change(&mut run);
        run.pump();
        assert_eq!(facts(&run).reserve, Some(room), "{case}");
        assert_predicts(&mut run, case);
    }

    // Square chips have the same extents along either axis, so the direction alone tells the
    // room kept for a row from the room a column starts with.
    let chips = Chips::new(&[Size::new(20.0, 20.0); 12], Some(Size::new(50.0, 50.0)));
    let mut run = mount(
        BoxConstraints::new(0.0, 100.0, 0.0, 100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(2))),
    );
    chips.resize_indicator(&mut run, Size::new(10.0, 10.0));
    run.pump();
    let row = facts(&run);
    assert_eq!(
        (row.shown, row.reserve),
        (7, Some(50.0)),
        "premise: the room is kept"
    );
    vertical(&mut run);
    run.pump();
    let column = facts(&run);
    assert_eq!(
        (column.shown, column.reserve),
        (9, Some(10.0)),
        "square chips turned into columns"
    );
    assert_predicts(&mut run, "square chips turned into columns");

    // Back under the first constraints the room is not found again.
    let (_chips, mut run) = kept(RenderWrap::new());
    limit_to(&mut run, up_to(110.0));
    run.pump();
    limit_to(&mut run, up_to(100.0));
    run.pump();
    assert_eq!(facts(&run).shown, 6, "the indicator's own width");

    // An indicator told the count it was built with: one relabelled with a new count keeps the
    // room, and one measured at another width for the count it was measured with before, as a
    // replaced indicator is, gives up the width that count held.
    for (case, count, room) in [("a new count", 5, 50.0), ("the same count", 4, 10.0)] {
        let chips = Chips::uniform(8, Some(Size::new(50.0, 20.0)));
        let mut run = mount(
            up_to(100.0),
            chips.tree(
                RenderWrap::new()
                    .with_max_runs(max_runs(2))
                    .with_indicator_count(4),
            ),
        );
        assert_eq!(facts(&run).reserve, Some(50.0), "{case}: premise");
        let id = run.id("wrap");
        update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| {
            wrap.set_indicator_count(count)
        });
        chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
        run.pump();
        assert_eq!(facts(&run).reserve, Some(room), "{case}");
        assert_predicts(&mut run, case);
    }

    // The width last measured for each count is kept, not only the last count's, and the room is
    // the widest of them: relabelled to 5 at the same width and built for 4 again at another
    // width, the indicator keeps the room 5 held until 5 measures the new width too. Zero, the
    // count an indicator is built with before the first layout, and a count above the number of
    // children keep no width.
    let chips = Chips::uniform(8, Some(Size::new(50.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_max_runs(max_runs(2))
                .with_indicator_count(4),
        ),
    );
    edit_wrap(&mut run, |wrap| wrap.set_indicator_count(5));
    assert_eq!(facts(&run).reserve, Some(50.0), "premise: a new count");
    let id = run.id("wrap");
    update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| wrap.set_indicator_count(4));
    chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
    run.pump();
    assert_eq!(
        facts(&run).reserve,
        Some(50.0),
        "the width a count measured before the last"
    );
    edit_wrap(&mut run, |wrap| wrap.set_indicator_count(5));
    assert_eq!(
        facts(&run).reserve,
        Some(10.0),
        "every count measured again"
    );
    for (case, count) in [("zero", 0), ("a count above the children", 9)] {
        update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| {
            wrap.set_indicator_count(count)
        });
        chips.resize_indicator(&mut run, Size::new(60.0, 20.0));
        run.pump();
        assert_eq!(facts(&run).reserve, Some(60.0), "{case}: premise");
        update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| wrap.set_indicator_count(4));
        chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
        run.pump();
        assert_eq!(facts(&run).reserve, Some(10.0), "{case} keeps no width");
    }
}

/// A layout in which a child the runs read reads a stand-in for its size keeps the last measured
/// split and room and runs no wake, though it writes what it shows; the measured layout after it
/// writes again, and wakes only for a change. A stand-in among the hidden children the runs do
/// not read holds nothing back, and so does an indicator hidden because
/// everything fits.
pub(super) fn harness_wrap_keeps_its_split_over_a_stand_in() {
    let split = WrapSplit::new();
    let chips = Chips::uniform(8, Some(Size::new(50.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_max_runs(max_runs(2))
                .with_split(split.clone()),
        ),
    );
    chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
    run.pump();
    assert_eq!((split.shown(), split.hidden()), (Some(4), Some(4)));
    let wakes = Rc::new(Cell::new(0_u32));
    split.set_wake(Some(Rc::new({
        let wakes = Rc::clone(&wakes);
        move || wakes.set(wakes.get() + 1)
    })));
    relayout(&mut run);
    assert_eq!(wakes.get(), 1, "premise: the first change is delivered");

    // The first chip panics: the walk serves its stand-in in this pass and the next.
    chips.armed[0].set(Some(Failure::Panics));
    chips.resize(&mut run, 0, CHIP);
    run.pump();
    assert_eq!(chips.armed[0].get(), None, "premise: the chip's layout ran");
    let leaf = run.id(LEAVES[0]);
    assert!(run.owner().is_layout_poisoned(leaf), "premise: poisoned");
    for case in ["the failing pass", "the poisoned pass"] {
        assert_eq!(
            (split.shown(), split.hidden()),
            (Some(4), Some(4)),
            "{case}: the split is kept"
        );
        assert_eq!(facts(&run).reserve, Some(50.0), "{case}: the room is kept");
        assert!(clips(&run), "{case}: the clip is as the layout began it");
        assert_eq!(wakes.get(), 1, "{case}: no wake");
        relayout(&mut run);
    }

    // Measured again: nothing changed, so nothing wakes.
    chips.resize(&mut run, 0, CHIP);
    run.pump();
    assert!(!run.owner().is_layout_poisoned(leaf), "premise: measured");
    assert_eq!((split.shown(), split.hidden()), (Some(4), Some(4)));
    assert_eq!(facts(&run).reserve, Some(50.0));
    assert_eq!(wakes.get(), 1);
    assert_predicts(&mut run, "measured again");

    // Ten chips in one run with an indicator 20 wide: three chips fill the run and two fit
    // beside the indicator. One child is poisoned, and then the first chip narrows to 10, so
    // that four chips fill the run, three fit beside the indicator and the fifth chip is the
    // first the runs leave out. The runs read the chips up to that one and the indicator; a
    // stand-in among them keeps the split, and one among the hidden chips after them does not.
    // Without an indicator the run keeps all four.
    #[derive(Clone, Copy, Debug)]
    enum Poisoned {
        Chip(usize),
        Indicator,
    }
    let cases = [
        (
            "the chip after the first left out",
            true,
            Poisoned::Chip(5),
            (3, 7),
        ),
        ("the last chip", true, Poisoned::Chip(9), (3, 7)),
        ("a chip the runs read", true, Poisoned::Chip(3), (2, 8)),
        ("the indicator", true, Poisoned::Indicator, (2, 8)),
        (
            "the first chip left out, no indicator",
            false,
            Poisoned::Chip(4),
            (3, 7),
        ),
        (
            "the chip after it, no indicator",
            false,
            Poisoned::Chip(5),
            (4, 6),
        ),
    ];
    for (case, with_indicator, poisoned, (shown, hidden)) in cases {
        let split = WrapSplit::new();
        let chips = Chips::uniform(10, with_indicator.then_some(Size::new(20.0, 20.0)));
        let mut run = mount(
            up_to(100.0),
            chips.tree(
                RenderWrap::new()
                    .with_max_runs(max_runs(1))
                    .with_split(split.clone()),
            ),
        );
        let before = if with_indicator { (2, 8) } else { (3, 7) };
        assert_eq!(
            (split.shown(), split.hidden()),
            (Some(before.0), Some(before.1)),
            "{case}: premise"
        );
        let (armed, leaf) = match poisoned {
            Poisoned::Chip(index) => (&chips.armed[index], LEAVES[index]),
            Poisoned::Indicator => (&chips.indicator_armed, INDICATOR_LEAF),
        };
        armed.set(Some(Failure::Panics));
        let id = run.id(leaf);
        run.owner_mut().mark_needs_layout(id);
        run.pump();
        assert_eq!(armed.get(), None, "{case}: premise: the layout ran");
        chips.resize(&mut run, 0, Size::new(10.0, 20.0));
        run.pump();
        assert!(
            run.owner().is_layout_poisoned(id),
            "{case}: premise: served its stand-in"
        );
        assert_eq!(
            (split.shown(), split.hidden()),
            (Some(shown), Some(hidden)),
            "{case}"
        );
        assert_eq!(
            !clips(&run),
            (shown, hidden) != before,
            "{case}: the overflow answer is written with the split"
        );
    }

    // A room of 50 kept for an indicator now 10 wide leaves one chip of ten beside it. The runs
    // read the chips up to the fourth and the indicator, so a stand-in for the sixth, hidden,
    // holds back nothing: the failing pass keeps the room and the split and writes its overflow
    // answer, and the poisoned pass after it writes the room and the split the first chip's
    // narrowing to 10 makes, from the indicator's width since the key changed.
    let split = WrapSplit::new();
    let chips = Chips::uniform(10, Some(Size::new(50.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_max_runs(max_runs(1))
                .with_split(split.clone()),
        ),
    );
    chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
    run.pump();
    assert_eq!(
        (split.shown(), split.hidden(), facts(&run).reserve),
        (Some(1), Some(9), Some(50.0)),
        "premise: the room is kept"
    );
    chips.armed[5].set(Some(Failure::Panics));
    let leaf = run.id(LEAVES[5]);
    run.owner_mut().mark_needs_layout(leaf);
    run.pump();
    assert!(run.owner().is_layout_poisoned(leaf), "premise: poisoned");
    assert_eq!(
        (split.shown(), split.hidden(), facts(&run).reserve),
        (Some(1), Some(9), Some(50.0)),
        "a hidden chip's stand-in, the failing pass"
    );
    assert!(!clips(&run), "the failing pass writes its overflow answer");
    chips.resize(&mut run, 0, Size::new(10.0, 20.0));
    run.pump();
    assert!(
        run.owner().is_layout_poisoned(leaf),
        "premise: still poisoned"
    );
    assert_eq!(
        (split.shown(), split.hidden(), facts(&run).reserve),
        (Some(3), Some(7), Some(10.0)),
        "a hidden chip's stand-in, the poisoned pass"
    );
    assert!(!clips(&run), "the poisoned pass writes its overflow answer");

    // When everything fits the runs read no indicator and the layout keeps no room, so an
    // indicator that reads a stand-in writes none and holds back no answer.
    let chips = Chips::uniform(3, Some(Size::new(50.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(1))),
    );
    let fits = Facts {
        shown: 3,
        indicator_shown: Some(false),
        reserve: None,
    };
    assert_eq!(facts(&run), fits, "everything fits");
    chips.indicator_armed.set(Some(Failure::Panics));
    let leaf = run.id(INDICATOR_LEAF);
    run.owner_mut().mark_needs_layout(leaf);
    run.pump();
    assert!(run.owner().is_layout_poisoned(leaf), "premise: poisoned");
    assert_eq!(facts(&run), fits, "a hidden indicator's stand-in");
    assert!(!clips(&run), "a hidden indicator's stand-in");
}

/// A layout that fails, by an error, by a size the walk refuses or by a wake that panics, shows
/// nothing and keeps the room and the wake as the last measured layout left them; the next good
/// layout shows again. The walk refuses the infinite height an expanding parent in a scrollable
/// hands the wrap.
pub(super) fn harness_wrap_shows_nothing_after_a_layout_that_fails() {
    let shown = ["c0", "c1", "c2", "c3", INDICATOR];
    for refused in [false, true] {
        let case = if refused {
            "a refused size"
        } else {
            "an error"
        };
        let split = WrapSplit::new();
        let chips = Chips::uniform(8, Some(Size::new(50.0, 20.0)));
        let mut run = mount_in(
            Host::Scrollable,
            up_to(100.0),
            chips.tree(
                RenderWrap::new()
                    .with_max_runs(max_runs(2))
                    .with_split(split.clone()),
            ),
        );
        chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
        run.pump();
        assert_shows(&run, &chips, &shown, case);
        let wakes = Rc::new(Cell::new(0_u32));
        split.set_wake(Some(Rc::new({
            let wakes = Rc::clone(&wakes);
            move || wakes.set(wakes.get() + 1)
        })));
        relayout(&mut run);
        assert_eq!(
            wakes.get(),
            1,
            "{case}: premise: the first change is delivered"
        );

        if refused {
            limit_to(&mut run, BoxConstraints::expand());
        } else {
            chips.armed[0].set(Some(Failure::Refuses));
            chips.resize(&mut run, 0, CHIP);
        }
        let _contained = run.try_pump();
        assert_eq!(
            facts(&run),
            Facts {
                shown: 0,
                indicator_shown: Some(false),
                reserve: Some(50.0)
            },
            "{case}: nothing is shown and the room is kept"
        );
        assert_eq!(painted(&run, &chips), Vec::<&str>::new(), "{case}");
        // A frame whose layout failed publishes no semantics, so the wrap's own answer is read.
        assert_eq!(
            visited_for_semantics(&run, 9),
            Vec::<usize>::new(),
            "{case}"
        );
        assert!(!hit_at_its_centre(&run, "c0"), "{case}");
        assert_eq!(
            (split.shown(), split.hidden()),
            (Some(4), Some(4)),
            "{case}"
        );
        assert_eq!(wakes.get(), 1, "{case}: no wake");

        if refused {
            limit_to(&mut run, up_to(100.0));
            // The refusal poisoned the wrap, which lays out again once marked.
            let wrap = run.id("wrap");
            run.owner_mut().mark_needs_layout(wrap);
        } else {
            chips.armed[0].set(None);
            chips.resize(&mut run, 0, CHIP);
        }
        run.pump();
        assert_shows(&run, &chips, &shown, case);
        assert_eq!(wakes.get(), 1, "{case}: the same split wakes nobody");
    }

    // A wake that panics fails its layout before the layout writes what it shows, the overflow
    // answer or the room: the wrap shows nothing and clips, the split holds the counts the wake
    // was handed, and the change stays owed to the next measured layout, which the wrap, poisoned
    // by the panic, gets once it is marked. The room of 50 is kept for an indicator now 10 wide,
    // so a room the failed layout wrote would be 10.
    let split = WrapSplit::new();
    let chips = Chips::uniform(8, Some(Size::new(50.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(
            RenderWrap::new()
                .with_max_runs(max_runs(2))
                .with_split(split.clone()),
        ),
    );
    chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
    run.pump();
    assert_eq!(facts(&run).reserve, Some(50.0), "premise: the room is kept");
    let armed = Rc::new(Cell::new(true));
    let wakes = Rc::new(Cell::new(0_u32));
    split.set_wake(Some(Rc::new({
        let armed = Rc::clone(&armed);
        let wakes = Rc::clone(&wakes);
        move || {
            assert!(
                !armed.replace(false),
                "deliberate test failure in a split's wake"
            );
            wakes.set(wakes.get() + 1);
        }
    })));
    let id = run.id("wrap");
    update_render_object::<RenderWrap>(run.owner_mut(), id, |wrap| wrap.set_max_runs(max_runs(1)));
    let _contained = run.try_pump();
    assert!(!armed.get(), "premise: the wake ran");
    assert_eq!((split.shown(), split.hidden()), (Some(3), Some(5)));
    assert_eq!(
        facts(&run),
        Facts {
            shown: 0,
            indicator_shown: Some(false),
            reserve: Some(50.0)
        },
        "a wake that panics: nothing is shown and the room is kept"
    );
    assert!(clips(&run), "a wake that panics: the wrap clips");
    assert_eq!(
        visited_for_semantics(&run, 9),
        Vec::<usize>::new(),
        "a wake that panics"
    );
    assert_eq!(wakes.get(), 0);

    relayout(&mut run);
    assert_eq!(wakes.get(), 1, "the owed change is delivered");
    assert_eq!(facts(&run).reserve, Some(10.0), "the room is written");
    assert_shows(
        &run,
        &chips,
        &["c0", "c1", "c2", INDICATOR],
        "after the panicking wake",
    );
}

/// Asking a wrap's dry layout or dry baseline before its layout replaces the
/// kept indicator reserve must not serve the stale cached answer after layout.
#[test]
fn wrap_dry_queries_drop_stale_reserve_after_layout() {
    let mut sizes = [CHIP; 8];
    sizes[1] = Size::new(30.0, 10.0);
    let chips = Chips::new(&sizes, Some(Size::new(50.0, 20.0)));
    let mut run = mount(
        up_to(100.0),
        chips.tree(RenderWrap::new().with_max_runs(max_runs(1))),
    );
    let wrap_id = run.id("wrap");
    let limit_id = run.id("limit");

    // Shrink the indicator to 10: layout keeps the 50 reserve under up_to(100.0),
    // so only 1 chip (30) + indicator (10) = 40x20 fits, with alphabetic baseline 16.0.
    chips.resize_indicator(&mut run, Size::new(10.0, 20.0));
    run.pump();
    assert_eq!(run.box_geometry(wrap_id), Size::new(40.0, 20.0));

    // Change the parent's constraints to up_to(110.0), then query dry_layout and
    // dry_baseline under up_to(100.0) BEFORE pumping: both the wrap and its
    // parent cache the 40x20 / 16.0 answer computed from the old 50 reserve.
    limit_to(&mut run, up_to(110.0));
    assert_eq!(
        run.dry_layout(wrap_id, up_to(100.0)),
        Size::new(40.0, 20.0),
        "premise: dry layout before layout reads the kept 50 reserve"
    );
    assert_eq!(
        run.dry_baseline(wrap_id, up_to(100.0), TextBaseline::Alphabetic),
        Some(16.0),
        "premise: dry baseline before layout reads the kept 50 reserve"
    );
    assert_eq!(
        run.dry_layout(limit_id, up_to(100.0)),
        Size::new(40.0, 20.0),
        "premise: ancestor dry layout caches the wrap's pre-layout answer"
    );

    // Pump layout under up_to(110.0): this replaces the wrap's kept reserve
    // with one keyed to up_to(110.0) (extent 10.0) and must invalidate cached
    // dry answers on the wrap and its ancestors.
    run.pump();
    assert_eq!(facts(&run).reserve, Some(10.0), "premise: reserve replaced");

    // Under up_to(100.0), the old 50 reserve is gone, so 3 chips (90) +
    // indicator (10) = 100x20 fit, and the short second chip sets baseline 6.0.
    assert_eq!(
        run.dry_layout(wrap_id, up_to(100.0)),
        Size::new(100.0, 20.0),
        "dry layout after layout must not serve the stale cached 50-reserve answer"
    );
    assert_eq!(
        run.dry_baseline(wrap_id, up_to(100.0), TextBaseline::Alphabetic),
        Some(6.0),
        "dry baseline after layout must not serve the stale cached 50-reserve answer"
    );
    assert_eq!(
        run.dry_layout(limit_id, up_to(100.0)),
        Size::new(100.0, 20.0),
        "ancestor dry layout after layout must not serve the stale cached answer"
    );
}
