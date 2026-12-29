//! Rows of `RenderFirstThatFits` (`crates/flui-objects/src/layout/first_that_fits.rs`): it shows
//! the first alternative whose size, laid out with the maximum lifted on its axes, is within the
//! maximum it is given, at the size that probe gave it; it lays each alternative out at most once
//! per pass, never probes the last and does not lay out the alternatives after its choice; the
//! others are neither painted, hit nor published; and its dry layout makes the same choice.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::{annotated, announced_labels, labelled};
use flui_foundation::Leaf;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{
    FitAxes, OverflowBoxFit, RenderConstrainedOverflowBox, RenderFirstThatFits,
    RenderSemanticsAnnotations,
};
use flui_painting::{Alignment, paint::Paint, styling::Color};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    RenderError, RenderResult, RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
        PaintContext,
    },
    parent_data::BoxParentData,
    testing::{
        BoxQueryRun, DrawList, FrameRun, Probe, RenderTester, TreeNode, box_node,
        edit_render_object, update_render_object,
    },
    traits::{RenderBox, TextBaseline},
};

/// The constraints of each layout an [`Alternative`] ran, in order.
type Layouts = Rc<RefCell<Vec<BoxConstraints>>>;

/// A leaf that takes `wants` constrained by what it is given, or the largest size it is given
/// when it `fills`, or half a bounded maximum width when it `halves`, or `wants` whatever it is
/// given when it `overflows` (a size the walk refuses), paints a rectangle of its size and
/// records the constraints of each layout.
/// Its intrinsic widths and heights are half of `wants` (minimum) and `wants` (maximum), and its
/// alphabetic baseline lies `baseline_above_bottom` above its bottom edge. While `refuses` is
/// set its layout returns an error the walk passes on to the parent.
#[derive(Debug)]
struct Alternative {
    wants: Size,
    fills: bool,
    halves: bool,
    overflows: bool,
    baseline_above_bottom: Option<f64>,
    refuses: Rc<Cell<bool>>,
    layouts: Layouts,
}

impl Alternative {
    fn size_under(&self, constraints: BoxConstraints) -> Size {
        if self.overflows {
            self.wants
        } else if self.fills {
            constraints.biggest()
        } else if self.halves && constraints.max_width.is_finite() {
            constraints.constrain(Size::new(constraints.max_width / 2.0, self.wants.height))
        } else {
            constraints.constrain(self.wants)
        }
    }

    fn baseline_at(&self, height: f64) -> Option<f64> {
        self.baseline_above_bottom.map(|above| height - above)
    }
}

impl Inspect for Alternative {
    fn kind(&self) -> &'static str {
        "Alternative"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for Alternative {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        let constraints = *ctx.constraints();
        self.layouts.borrow_mut().push(constraints);
        if self.refuses.get() {
            return Err(RenderError::TextContextBusy);
        }
        Ok(self.size_under(constraints))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(self.size_under(constraints))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        _ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        Ok(match baseline {
            TextBaseline::Alphabetic => self.baseline_at(self.size_under(constraints).height),
            TextBaseline::Ideographic => None,
        })
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        let height = self
            .layouts
            .borrow()
            .last()
            .map_or(0.0, |constraints| self.size_under(*constraints).height);
        Ok(match baseline {
            TextBaseline::Alphabetic => self.baseline_at(height),
            TextBaseline::Ideographic => None,
        })
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.wants.width / 2.0)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.wants.width)
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.wants.height / 2.0)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.wants.height)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let rect = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(rect, &Paint::fill(Color::RED));
    }
}

/// An alternative under construction: its size and what it records.
struct Spec {
    label: &'static str,
    alternative: Alternative,
}

impl Spec {
    fn new(label: &'static str, width: f64, height: f64) -> Self {
        Self {
            label,
            alternative: Alternative {
                wants: Size::new(width, height),
                fills: false,
                halves: false,
                overflows: false,
                baseline_above_bottom: None,
                refuses: Rc::new(Cell::new(false)),
                layouts: Rc::new(RefCell::new(Vec::new())),
            },
        }
    }

    /// An alternative that takes the largest size it is given, `width` × `height` in its
    /// intrinsics.
    fn filling(label: &'static str, width: f64, height: f64) -> Self {
        let mut spec = Self::new(label, width, height);
        spec.alternative.fills = true;
        spec
    }

    /// An alternative that takes half of a bounded maximum width, and `width` when the maximum
    /// width is unbounded.
    fn halving(label: &'static str, width: f64, height: f64) -> Self {
        let mut spec = Self::new(label, width, height);
        spec.alternative.halves = true;
        spec
    }

    /// An alternative that takes `width` × `height` whatever it is given, a size the walk
    /// refuses outside those bounds.
    fn overflowing(label: &'static str, width: f64, height: f64) -> Self {
        let mut spec = Self::new(label, width, height);
        spec.alternative.overflows = true;
        spec
    }

    fn baseline_above_bottom(mut self, above: f64) -> Self {
        self.alternative.baseline_above_bottom = Some(above);
        self
    }

    fn layouts(&self) -> Layouts {
        Rc::clone(&self.alternative.layouts)
    }

    fn refuses(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.alternative.refuses)
    }

    /// The leaf alone, labelled.
    fn node(self) -> TreeNode {
        box_node(self.alternative).label(self.label)
    }

    /// The leaf under a semantics container labelled as the leaf is.
    fn announced(self) -> TreeNode {
        let label = self.label;
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true),
        )
        .child(self.node())
    }
}

/// A first-that-fits layout probing on `axes` over `alternatives`.
fn first_that_fits(axes: FitAxes, alternatives: impl IntoIterator<Item = TreeNode>) -> TreeNode {
    alternatives.into_iter().fold(
        box_node(RenderFirstThatFits::new().with_axes(axes)).label("fits"),
        TreeNode::child,
    )
}

/// At most `width` × `height`.
fn up_to(width: f64, height: f64) -> BoxConstraints {
    BoxConstraints::new(0.0, width, 0.0, height)
}

/// The probe constraints of `incoming` on `axes`: loosened, the maximum lifted on `axes`.
fn probe(axes: FitAxes, incoming: BoxConstraints) -> BoxConstraints {
    let (width, height) = match axes {
        FitAxes::Horizontal => (f64::INFINITY, incoming.max_height),
        FitAxes::Vertical => (incoming.max_width, f64::INFINITY),
        FitAxes::Both => (f64::INFINITY, f64::INFINITY),
    };
    up_to(width, height)
}

fn lay_out(tree: TreeNode, constraints: BoxConstraints) -> FrameRun {
    RenderTester::mount(tree)
        .with_constraints(constraints)
        .run_frame()
}

/// The layout's actual baseline of `kind`.
fn actual_baseline(run: &mut FrameRun, kind: TextBaseline) -> Option<f64> {
    let id = run.id("fits");
    edit_render_object::<RenderFirstThatFits, _>(run.owner_mut(), id, |fits| {
        fits.compute_distance_to_actual_baseline(kind)
            .expect("BUG: a laid-out layout answers its baseline")
    })
}

/// Every draw command of the last frame, in paint order.
fn painted(run: &FrameRun) -> DrawList {
    run.draw_list()
}

/// Lays `tree` out again under `constraints`.
fn relay_out(run: &mut FrameRun, constraints: BoxConstraints) {
    run.owner_mut().set_root_constraints(Some(constraints));
    run.pump();
}

pub(super) fn harness_first_that_fits_shows_the_first_alternative_that_fits() {
    // `wide` does not fit 100, `fits` does, `after` is never reached.
    let wide = Spec::new("wide", 150.0, 40.0);
    let shown = Spec::new("shown", 80.0, 30.0).baseline_above_bottom(10.0);
    let after = Spec::new("after", 50.0, 20.0).baseline_above_bottom(5.0);
    let (wide_layouts, shown_layouts, after_layouts) =
        (wide.layouts(), shown.layouts(), after.layouts());
    let incoming = up_to(100.0, 100.0);
    let mut run = lay_out(
        first_that_fits(FitAxes::Both, [wide.node(), shown.node(), after.node()]),
        incoming,
    );
    let probed = probe(FitAxes::Both, incoming);
    assert_eq!(*wide_layouts.borrow(), [probed], "the first is probed");
    assert_eq!(
        *shown_layouts.borrow(),
        [probed],
        "the second is probed and shown at that size, not laid out again"
    );
    assert!(
        after_layouts.borrow().is_empty(),
        "the third is not laid out"
    );
    assert_eq!(run.box_geometry(run.id("fits")), Size::new(80.0, 30.0));
    assert_eq!(run.box_geometry(run.id("shown")), Size::new(80.0, 30.0));
    let painted_once = painted(&run);
    assert_eq!(
        painted_once.len(),
        1,
        "only the choice paints: {painted_once:?}"
    );
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("shown")));
    assert_eq!(
        actual_baseline(&mut run, TextBaseline::Alphabetic),
        Some(20.0),
        "the choice's baseline, where it lies"
    );
    assert_eq!(actual_baseline(&mut run, TextBaseline::Ideographic), None);

    // A size exactly the maximum fits; a hair less room does not.
    for (max_width, expected) in [(80.0, "shown"), (79.5, "after")] {
        let wide = Spec::new("wide", 150.0, 40.0);
        let shown = Spec::new("shown", 80.0, 30.0);
        let after = Spec::new("after", 50.0, 20.0);
        let run = lay_out(
            first_that_fits(FitAxes::Both, [wide.node(), shown.node(), after.node()]),
            up_to(max_width, 100.0),
        );
        assert_eq!(
            run.hit_first(10.0, 10.0),
            Some(run.id(expected)),
            "a maximum width of {max_width}"
        );
    }

    // Minimum constraints: the probe is loosened, so the choice keeps its own size at the top
    // left and the layout grows to the minimum around it.
    let shown = Spec::new("shown", 80.0, 30.0);
    let after = Spec::new("after", 50.0, 20.0);
    let run = lay_out(
        first_that_fits(FitAxes::Both, [shown.node(), after.node()]),
        BoxConstraints::new(90.0, 100.0, 40.0, 100.0),
    );
    assert_eq!(run.box_geometry(run.id("fits")), Size::new(90.0, 40.0));
    assert_eq!(run.box_geometry(run.id("shown")), Size::new(80.0, 30.0));
    assert_eq!(
        run.offset(run.id("shown")),
        flui_foundation::geometry::Offset::ZERO
    );
    assert!(
        !run.hit(85.0, 35.0).contains(&run.id("shown")),
        "the child is hit only where it lies"
    );

    // A non-finite baseline of the choice is left out.
    let shown = Spec::new("shown", 80.0, 30.0).baseline_above_bottom(f64::NEG_INFINITY);
    let mut run = lay_out(first_that_fits(FitAxes::Both, [shown.node()]), incoming);
    assert_eq!(actual_baseline(&mut run, TextBaseline::Alphabetic), None);

    // No alternative: the smallest size, nothing painted, no baseline.
    let mut run = lay_out(
        first_that_fits(FitAxes::Both, []),
        BoxConstraints::new(10.0, 100.0, 20.0, 100.0),
    );
    assert_eq!(run.box_geometry(run.id("fits")), Size::new(10.0, 20.0));
    assert!(painted(&run).is_empty(), "{:?}", painted(&run));
    assert_eq!(actual_baseline(&mut run, TextBaseline::Alphabetic), None);
}

pub(super) fn harness_first_that_fits_lays_each_alternative_out_once_per_pass() {
    // On one axis, so that the probe constraints follow the incoming height and each pass lays
    // out afresh.
    let axes = FitAxes::Horizontal;
    let wide = Spec::new("wide", 150.0, 40.0);
    let middle = Spec::new("middle", 80.0, 30.0);
    let last = Spec::new("last", 50.0, 20.0);
    let layouts = [wide.layouts(), middle.layouts(), last.layouts()];
    let counts = || layouts.each_ref().map(|layouts| layouts.borrow().len());
    let last_of = |slot: usize| *layouts[slot].borrow().last().expect("laid out");

    let first = up_to(100.0, 100.0);
    let mut run = lay_out(
        first_that_fits(axes, [wide.node(), middle.node(), last.node()]),
        first,
    );
    assert_eq!(
        counts(),
        [1, 1, 0],
        "the second fits after the first is probed"
    );
    assert_eq!(
        (last_of(0), last_of(1)),
        (probe(axes, first), probe(axes, first))
    );
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("middle")));

    // Room for the first: it alone is laid out.
    let second = up_to(200.0, 120.0);
    relay_out(&mut run, second);
    assert_eq!(
        counts(),
        [2, 1, 0],
        "the alternatives after the choice are not laid out"
    );
    assert_eq!(last_of(0), probe(axes, second));
    assert_eq!(run.box_geometry(run.id("fits")), Size::new(150.0, 40.0));

    // Room for neither: the last is laid out once, under the incoming constraints, which are
    // tight, so that it becomes a relayout boundary.
    let third = BoxConstraints::tight(Size::new(60.0, 20.0));
    relay_out(&mut run, third);
    assert_eq!(counts(), [3, 2, 1], "each probe once, the last once");
    assert_eq!(last_of(1), probe(axes, third));
    assert_eq!(last_of(2), third, "the last is never probed");
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("last")));

    // The first again; the other two are skipped from now on.
    let fourth = up_to(200.0, 80.0);
    relay_out(&mut run, fourth);
    assert_eq!(counts(), [4, 2, 1]);

    // A skipped alternative that is a relayout boundary and needs layout is laid out on its
    // own, under the constraints it last had, and stays hidden: the layout is not run again.
    let last_id = run.id("last");
    run.owner_mut().mark_needs_layout(last_id);
    run.pump();
    assert_eq!(counts(), [4, 2, 2], "the boundary alone was laid out");
    assert_eq!(last_of(2), third);
    assert_eq!(painted(&run).len(), 1, "the boundary paints nothing");
    assert!(run.is_clean());

    // A skipped alternative that is not a boundary reaches the layout, which lays out the
    // choice from its cache and skips it again: it keeps needing layout, and the frame settles.
    let middle_id = run.id("middle");
    run.owner_mut().mark_needs_layout(middle_id);
    run.pump();
    assert_eq!(counts(), [4, 2, 2], "nothing is laid out again");
    assert!(
        run.owner()
            .render_tree()
            .get(middle_id)
            .expect("mounted")
            .needs_layout(),
        "the skipped alternative keeps its flag"
    );
    assert!(run.is_clean(), "and leaves no work queued");
    run.pump_idle_frames(2);
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("wide")));
}

pub(super) fn harness_first_that_fits_falls_back_to_its_last_alternative() {
    // Nothing fits: the last is laid out under the incoming constraints, wider than it may be
    // or not.
    let wide = Spec::new("wide", 150.0, 40.0);
    let wider = Spec::new("wider", 120.0, 30.0);
    let last = Spec::new("last", 300.0, 20.0);
    let last_layouts = last.layouts();
    let incoming = up_to(100.0, 100.0);
    let run = lay_out(
        first_that_fits(FitAxes::Both, [wide.node(), wider.node(), last.node()]),
        incoming,
    );
    assert_eq!(*last_layouts.borrow(), [incoming]);
    assert_eq!(run.box_geometry(run.id("fits")), Size::new(100.0, 20.0));
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("last")));

    // One alternative is the last: never probed.
    let only = Spec::new("only", 300.0, 20.0);
    let only_layouts = only.layouts();
    let run = lay_out(first_that_fits(FitAxes::Both, [only.node()]), incoming);
    assert_eq!(*only_layouts.borrow(), [incoming]);
    assert_eq!(run.box_geometry(run.id("fits")), Size::new(100.0, 20.0));

    // An alternative that fills what it is given has no finite size under a lifted maximum: the
    // walk refuses it and serves a stand-in, which ends the probing. The last is shown, not the
    // alternative after the filling one, though it would fit. The parent keeps needing layout
    // until the filling alternative is poisoned, and then settles on the last.
    let filling = Spec::filling("filling", 10.0, 10.0);
    let fitting = Spec::new("fitting", 80.0, 30.0);
    let last = Spec::new("last", 50.0, 20.0);
    let fitting_layouts = fitting.layouts();
    let mut run = RenderTester::mount(first_that_fits(
        FitAxes::Both,
        [filling.node(), fitting.node(), last.node()],
    ))
    .with_constraints(incoming)
    .run_frame();
    // The filling alternative is refused until it is poisoned; eight frames are past that.
    run.pump_frames(8);
    assert!(
        run.is_clean(),
        "the layout settles once the filling one is poisoned"
    );
    assert!(
        fitting_layouts.borrow().is_empty(),
        "no alternative after a refused probe is probed"
    );
    assert_eq!(run.box_geometry(run.id("fits")), Size::new(50.0, 20.0));
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("last")));
}

pub(super) fn harness_first_that_fits_hides_the_others_from_hits_and_semantics() {
    let wide = Spec::new("wide", 150.0, 40.0);
    let shown = Spec::new("shown", 80.0, 30.0);
    let after = Spec::new("after", 50.0, 20.0);
    let refuses = wide.refuses();
    let mut run = RenderTester::mount(first_that_fits(
        FitAxes::Both,
        [wide.announced(), shown.announced(), after.announced()],
    ))
    .with_constraints(up_to(100.0, 100.0))
    .with_semantics_enabled()
    .run_frame();
    let ids = ["wide", "shown", "after"].map(|label| run.id(label));
    let hit_at = |run: &FrameRun, x: f64, y: f64| {
        ids.iter()
            .zip(["wide", "shown", "after"])
            .filter(|(id, _)| run.hit(x, y).contains(id))
            .map(|(_, label)| label)
            .collect::<Vec<&str>>()
    };
    assert_eq!(
        announced_labels(&run),
        ["shown"],
        "only the choice is published"
    );
    for (x, y, expected) in [
        (10.0, 10.0, vec!["shown"]),
        (45.0, 15.0, vec!["shown"]),
        (79.0, 29.0, vec!["shown"]),
        (85.0, 10.0, vec![]),
        (10.0, 35.0, vec![]),
    ] {
        assert_eq!(hit_at(&run, x, y), expected, "at ({x}, {y})");
    }

    // Room for the first: it is shown in place of the second, which keeps its node.
    relay_out(&mut run, up_to(200.0, 100.0));
    assert_eq!(announced_labels(&run), ["wide"]);
    assert_eq!(hit_at(&run, 10.0, 10.0), ["wide"]);
    let tree = run.owner().render_tree();
    assert_eq!(
        tree.parent(ids[1])
            .and_then(|container| tree.parent(container)),
        Some(run.id("fits")),
        "the hidden alternative stays mounted under the layout"
    );

    // A layout that fails shows nothing until one succeeds: the first's probe returns an error.
    refuses.set(true);
    let wide_id = ids[0];
    run.owner_mut().mark_needs_layout(wide_id);
    assert!(run.try_pump().is_err(), "precondition: the layout failed");
    assert_eq!(hit_at(&run, 10.0, 10.0), Vec::<&str>::new());
    refuses.set(false);
    run.owner_mut().mark_needs_layout(wide_id);
    run.pump();
    assert_eq!(hit_at(&run, 10.0, 10.0), ["wide"]);

    // A size the walk refuses shows nothing either. An overflow box that keeps its own size
    // hands the layout an infinite minimum height: the walk refuses the size, serves the box a
    // stand-in and keeps the layout's old geometry, and the box still hits its child.
    let shown = Spec::new("shown", 80.0, 30.0);
    let mut run = lay_out(
        box_node(Mounted::new(RenderConstrainedOverflowBox::new(
            Alignment::TOP_LEFT,
            None,
            None,
            None,
            None,
            OverflowBoxFit::Max,
        )))
        .label("overflow")
        .child(first_that_fits(FitAxes::Both, [shown.node()])),
        up_to(300.0, 300.0),
    );
    assert!(run.hit(10.0, 10.0).contains(&run.id("shown")));
    let overflow = run.id("overflow");
    update_render_object::<Mounted<RenderConstrainedOverflowBox>>(
        run.owner_mut(),
        overflow,
        |overflow| {
            overflow.update(&mut RenderConstrainedOverflowBox::new(
                Alignment::TOP_LEFT,
                None,
                None,
                Some(f64::INFINITY),
                Some(f64::INFINITY),
                OverflowBoxFit::Max,
            ))
        },
    );
    let _frame = run.try_pump();
    assert_eq!(
        run.box_geometry(run.id("fits")),
        Size::new(80.0, 30.0),
        "precondition: the walk refused the new size and kept the old one"
    );
    assert!(
        !run.hit(10.0, 10.0).contains(&run.id("shown")),
        "a refused size shows nothing"
    );
}

pub(super) fn harness_first_that_fits_on_one_axis_ignores_the_other() {
    let incoming = up_to(100.0, 200.0);
    for (axes, expected, size) in [
        // Too tall and too wide: the last.
        (FitAxes::Both, "last", Size::new(50.0, 20.0)),
        // The tall one is held to the incoming height, so on the width alone it fits.
        (FitAxes::Horizontal, "tall", Size::new(80.0, 200.0)),
        // On the height alone the tall one does not fit; the wide one is held to the width.
        (FitAxes::Vertical, "wide", Size::new(100.0, 40.0)),
    ] {
        let tall = Spec::new("tall", 80.0, 500.0);
        let wide = Spec::new("wide", 150.0, 40.0);
        let last = Spec::new("last", 50.0, 20.0);
        let probes = [tall.layouts(), wide.layouts()];
        let run = lay_out(
            first_that_fits(axes, [tall.node(), wide.node(), last.node()]),
            incoming,
        );
        assert_eq!(
            run.hit_first(10.0, 10.0),
            Some(run.id(expected)),
            "{axes:?}"
        );
        assert_eq!(run.box_geometry(run.id("fits")), size, "{axes:?}");
        for layouts in probes {
            assert!(
                layouts
                    .borrow()
                    .iter()
                    .all(|constraints| *constraints == probe(axes, incoming)),
                "{axes:?}: each probe keeps the incoming maximum on the other axis: {:?}",
                layouts.borrow()
            );
        }
    }

    // The axes change in place: the same axes again change nothing, others lay it out again.
    let mut run = lay_out(
        first_that_fits(
            FitAxes::Both,
            [
                Spec::new("tall", 80.0, 500.0).node(),
                Spec::new("last", 50.0, 20.0).node(),
            ],
        ),
        incoming,
    );
    let fits = run.id("fits");
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("last")));
    let mut detached = RenderFirstThatFits::new();
    assert_eq!(detached.set_axes(FitAxes::Both), RenderUpdateImpact::NONE);
    assert_eq!(
        detached.set_axes(FitAxes::Horizontal),
        RenderUpdateImpact::LAYOUT
    );
    assert_eq!(
        detached.set_axes(FitAxes::Horizontal),
        RenderUpdateImpact::NONE
    );
    update_render_object::<RenderFirstThatFits>(run.owner_mut(), fits, |fits| {
        fits.set_axes(FitAxes::Horizontal)
    });
    run.pump();
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("tall")));
}

pub(super) fn harness_first_that_fits_dry_layout_makes_the_same_choice() {
    // Each case: the axes, the alternatives and the constraints. The dry layout and the dry
    // baseline are asked before the layout runs, and agree with what it commits.
    type Alternatives = fn() -> Vec<Spec>;
    let three: Alternatives = || {
        vec![
            Spec::new("wide", 150.0, 40.0).baseline_above_bottom(4.0),
            Spec::new("shown", 80.0, 30.0).baseline_above_bottom(10.0),
            Spec::new("last", 50.0, 20.0).baseline_above_bottom(5.0),
        ]
    };
    let filling_first: Alternatives = || {
        vec![
            Spec::filling("filling", 10.0, 10.0),
            Spec::new("shown", 80.0, 30.0).baseline_above_bottom(10.0),
            Spec::new("last", 50.0, 20.0).baseline_above_bottom(5.0),
        ]
    };
    let halving_first: Alternatives = || {
        vec![
            Spec::halving("shown", 80.0, 30.0).baseline_above_bottom(10.0),
            Spec::new("last", 20.0, 20.0),
        ]
    };
    let halving_last: Alternatives = || {
        vec![
            Spec::new("wide", 150.0, 40.0),
            Spec::halving("last", 80.0, 30.0).baseline_above_bottom(5.0),
        ]
    };
    let unbounded_baseline: Alternatives =
        || vec![Spec::new("shown", 80.0, 30.0).baseline_above_bottom(f64::NEG_INFINITY)];
    let overflowing_first: Alternatives = || {
        vec![
            Spec::overflowing("tall", 80.0, 500.0),
            Spec::new("shown", 80.0, 30.0),
            Spec::new("last", 50.0, 20.0),
        ]
    };
    let none: Alternatives = Vec::new;
    for (case, axes, alternatives, constraints, laid_out) in [
        (
            "a probe fits",
            FitAxes::Both,
            three,
            up_to(100.0, 100.0),
            Size::new(80.0, 30.0),
        ),
        (
            // The minimum height is not the probe's: the choice keeps its own height, and its
            // baseline lies where that height puts it.
            "a probe fits under a minimum",
            FitAxes::Both,
            three,
            BoxConstraints::new(0.0, 100.0, 50.0, 100.0),
            Size::new(80.0, 50.0),
        ),
        (
            "none fits",
            FitAxes::Both,
            three,
            up_to(60.0, 100.0),
            Size::new(50.0, 20.0),
        ),
        (
            "the last under a minimum",
            FitAxes::Both,
            three,
            BoxConstraints::new(0.0, 60.0, 50.0, 100.0),
            Size::new(50.0, 50.0),
        ),
        (
            // Unbounded on the probed axis: the filling alternative's dry height is not finite,
            // which ends the probing as the layout's refused size does.
            "a filling probe under an unbounded height",
            FitAxes::Vertical,
            filling_first,
            up_to(100.0, f64::INFINITY),
            Size::new(50.0, 20.0),
        ),
        (
            // The probe's size is the size shown, also where the alternative would take
            // another size under the incoming constraints.
            "a probe whose size follows its maximum",
            FitAxes::Both,
            halving_first,
            up_to(100.0, 100.0),
            Size::new(80.0, 30.0),
        ),
        (
            "the last whose size follows its maximum",
            FitAxes::Both,
            halving_last,
            up_to(100.0, 100.0),
            Size::new(50.0, 30.0),
        ),
        (
            // The walk leaves out an actual baseline that is not finite; the dry one is
            // left out to agree.
            "a baseline that is not finite",
            FitAxes::Both,
            unbounded_baseline,
            up_to(100.0, 100.0),
            Size::new(80.0, 30.0),
        ),
        (
            // Taller than the height the probe keeps: the walk refuses the size, so the layout
            // and the dry layout both end the probing on the last.
            "a probe outside the probe constraints",
            FitAxes::Horizontal,
            overflowing_first,
            up_to(100.0, 100.0),
            Size::new(50.0, 20.0),
        ),
        (
            "no alternative",
            FitAxes::Both,
            none,
            up_to(100.0, 100.0),
            Size::ZERO,
        ),
    ] {
        let tree = first_that_fits(axes, alternatives().into_iter().map(Spec::node));
        let mut mounted = RenderTester::mount(tree)
            .with_constraints(constraints)
            .run_mount();
        let id = mounted.root();
        let dry = mounted.dry_layout(id, constraints);
        let dry_baseline = mounted.dry_baseline(id, constraints, TextBaseline::Alphabetic);
        let dry_ideographic = mounted.dry_baseline(id, constraints, TextBaseline::Ideographic);
        assert_eq!(dry, laid_out, "{case}: dry layout");

        let tree = first_that_fits(axes, alternatives().into_iter().map(Spec::node));
        let mut run = RenderTester::mount(tree)
            .with_constraints(constraints)
            .run_frame();
        // A refused probe is retried until it is poisoned; eight frames are past that.
        run.pump_frames(8);
        assert!(run.is_clean(), "{case}: the layout settles");
        assert_eq!(run.box_geometry(run.id("fits")), laid_out, "{case}: layout");
        assert_eq!(
            dry_baseline,
            actual_baseline(&mut run, TextBaseline::Alphabetic),
            "{case}: dry baseline"
        );
        assert_eq!(
            dry_ideographic,
            actual_baseline(&mut run, TextBaseline::Ideographic),
            "{case}: dry ideographic baseline"
        );
    }

    // The intrinsic sizes are the first alternative's, and zero with none.
    let tree = first_that_fits(FitAxes::Both, three().into_iter().map(Spec::node));
    let mut run = lay_out(tree, up_to(100.0, 100.0));
    let id = run.id("fits");
    assert_eq!(
        [
            run.min_intrinsic_width(id, 100.0),
            run.max_intrinsic_width(id, 100.0),
            run.min_intrinsic_height(id, 100.0),
            run.max_intrinsic_height(id, 100.0),
        ],
        [75.0, 150.0, 20.0, 40.0]
    );
    let mut run = lay_out(first_that_fits(FitAxes::Both, []), up_to(100.0, 100.0));
    let id = run.id("fits");
    assert_eq!(
        [
            run.min_intrinsic_width(id, 100.0),
            run.max_intrinsic_width(id, 100.0),
            run.min_intrinsic_height(id, 100.0),
            run.max_intrinsic_height(id, 100.0),
        ],
        [0.0; 4]
    );
}
