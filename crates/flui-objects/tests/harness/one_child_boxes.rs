//! The boxes that give their one child another room, line or matrix (ADR-0521): what a change of
//! their configuration marks, whose line they answer, and what a box that overflows does with a
//! child that decides nothing of its size.

use std::rc::Rc;

use super::{annotated, announced_labels, labelled};
use flui_animation::ConstantAnimation;
use flui_foundation::Leaf;
use flui_foundation::geometry::{Axis, Matrix4, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{
    BackFace, OverflowBoxFit, Placement3d, RenderAnimatedAlign, RenderAnimatedSizeFactor,
    RenderBaseline, RenderColoredBox, RenderConstrainedOverflowBox, RenderFittedBox,
    RenderRotatedBox, RenderSemanticsAnnotations, RenderSpace3d,
};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, BoxFit};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::BoxQueryRun;
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, TreeNode, box_node, update_render_object,
};
use flui_rendering::traits::{RenderBox, TextBaseline};
use flui_rendering::{RenderError, RenderResult, RenderUpdateImpact};

const NONE: RenderUpdateImpact = RenderUpdateImpact::NONE;
const LAYOUT: RenderUpdateImpact = RenderUpdateImpact::LAYOUT;
const PAINT: RenderUpdateImpact = RenderUpdateImpact::PAINT;
const LAYER: RenderUpdateImpact = RenderUpdateImpact::COMPOSITED_LAYER_UPDATE;
const SEMANTICS: RenderUpdateImpact = RenderUpdateImpact::SEMANTICS;

/// A change of the turn marks a layout where the axes are exchanged, the layer between two turns
/// that both have one, and a paint where one of the two has none.
#[test]
fn a_turn_marks_what_it_moves() {
    for (from, to, expected) in [
        (1, 1, NONE),
        (1, 5, NONE),
        (-2, 2, NONE),
        (0, 1, LAYOUT),
        (3, 4, LAYOUT),
        (-1, 0, LAYOUT),
        (1, 3, LAYER | SEMANTICS),
        (1, -1, LAYER | SEMANTICS),
        (0, 2, PAINT | SEMANTICS),
        (2, 4, PAINT | SEMANTICS),
    ] {
        let mut node = Mounted::new(RenderRotatedBox::new(from));
        let marked = node.update(&mut RenderRotatedBox::new(to));
        assert_eq!(marked, expected, "{from} to {to}");
        assert_eq!(node.configuration().quarter_turns(), to);
    }
}

/// The fit decides the size of the box; the alignment moves the child in it, and the clip cuts it.
#[test]
fn a_fitted_box_marks_what_changes() {
    let shown = RenderFittedBox::default();
    for (name, mut next, expected) in [
        ("nothing", shown.clone(), NONE),
        ("the fit", shown.clone().with_fit(BoxFit::Cover), LAYOUT),
        (
            "the alignment",
            shown.clone().with_alignment(Alignment::TOP_LEFT),
            PAINT | SEMANTICS,
        ),
        (
            "the clip",
            shown.clone().with_clip_behavior(Clip::HardEdge),
            LAYER | SEMANTICS,
        ),
    ] {
        let marked = Mounted::new(shown.clone()).update(&mut next);
        assert_eq!(marked, expected, "{name}");
    }
}

/// 30 by 20, with a line of the alphabetic kind alone, 12 below its top.
#[derive(Debug)]
struct Lined;

impl Lined {
    const SIZE: Size = Size::new(30.0, 20.0);

    fn line(kind: TextBaseline) -> Option<f64> {
        (kind == TextBaseline::Alphabetic).then_some(12.0)
    }
}

impl Inspect for Lined {
    fn kind(&self) -> &'static str {
        "Lined"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Lined {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().constrain(Self::SIZE))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(constraints.constrain(Self::SIZE))
    }

    fn compute_distance_to_actual_baseline(&self, kind: TextBaseline) -> RenderResult<Option<f64>> {
        Ok(Self::line(kind))
    }

    fn compute_dry_baseline(
        &self,
        _: BoxConstraints,
        kind: TextBaseline,
        _: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        Ok(Self::line(kind))
    }
}

/// The alphabetic line of `node` in a layout and as it is predicted. A box above it places the line
/// at 100, or the bottom of `node`, which is given as its height, where it has none.
fn line_of(node: TreeNode) -> (Option<f64>, Option<f64>) {
    let loose = BoxConstraints::loose(Size::new(200.0, 200.0));
    let reader = RenderBaseline::new(TextBaseline::Alphabetic, 100.0);
    let mut run = RenderTester::mount(box_node(Mounted::new(reader)).child(node.label("subject")))
        .with_constraints(loose)
        .run_layout();
    let subject = run.id("subject");
    let read = 100.0 - run.offset(subject).dy;
    let height = run.box_geometry(subject).height;
    let live = (read != height).then_some(read);
    let dry = run.dry_baseline(subject, loose, TextBaseline::Alphabetic);
    (live, dry)
}

/// An even turn keeps the line of the child where it was, and an odd one has none.
#[test]
fn only_an_even_turn_has_the_line_of_the_child() {
    for turns in -1..4 {
        let expected = (turns % 2 == 0).then_some(12.0);
        let turned = box_node(Mounted::new(RenderRotatedBox::new(turns))).child(box_node(Lined));
        assert_eq!(line_of(turned), (expected, expected), "{turns} turns");
    }
}

/// A space keeps the highest line of its planes, as they lie in it before any turn.
#[test]
fn a_space_has_the_highest_line_of_its_planes() {
    let turn = Placement3d::new(Matrix4::rotation_x(0.7), BackFace::Hidden);
    let space = || box_node(RenderSpace3d::new(vec![turn; 3])).child(box_node(Lined));
    assert_eq!(line_of(space()), (Some(12.0), Some(12.0)));
    // Beside a plate 60 tall the text lies 20 lower.
    let plate = || box_node(RenderColoredBox::red(10.0, 60.0));
    let with_plate = space().child(plate());
    assert_eq!(line_of(with_plate), (Some(32.0), Some(32.0)));
    let plates = box_node(RenderSpace3d::new(Vec::new())).child(plate());
    assert_eq!(line_of(plates), (None, None));
}

/// A box that places a line has it where it says, over a child without one too, and none without a
/// child.
#[test]
fn a_placed_line_is_where_it_was_placed() {
    let at = |offset| {
        box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            offset,
        )))
    };
    let over_text = at(25.0).child(box_node(Lined));
    assert_eq!(line_of(over_text), (Some(25.0), Some(25.0)));
    let over_a_plate = at(25.0).child(box_node(RenderColoredBox::red(10.0, 40.0)));
    // The plate stands on the line, so the box ends there: no line, and the line at the bottom,
    // read alike in the layout.
    assert_eq!(line_of(over_a_plate).1, Some(25.0));
    assert_eq!(line_of(at(25.0)), (None, None));

    // The box ends where the moved child does, which it says of its content too.
    let mut run = RenderTester::mount(at(25.0).child(box_node(Lined)))
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .run_layout();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(30.0, 33.0));
    assert_eq!(
        run.dry_layout(root, BoxConstraints::UNCONSTRAINED),
        Size::new(30.0, 33.0)
    );
}

/// 60 by 60 where it is laid out; asked about its size it fails.
#[derive(Debug)]
struct Unasked;

impl Inspect for Unasked {
    fn kind(&self) -> &'static str {
        "Unasked"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Unasked {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(60.0, 60.0)))
    }

    fn compute_dry_layout(
        &self,
        _: BoxConstraints,
        _: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Err(RenderError::contract_violation("Unasked", "asked"))
    }

    fn compute_max_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Err(RenderError::contract_violation("Unasked", "asked"))
    }
}

/// A box that fills its room takes it without asking the child, and the child's size where the
/// room has no end.
#[test]
fn a_box_that_fills_its_room_does_not_ask_its_child() {
    let fills = |fit| {
        let wide = Some(80.0);
        box_node(Mounted::new(RenderConstrainedOverflowBox::new(
            Alignment::TOP_LEFT,
            wide,
            wide,
            None,
            None,
            fit,
        )))
    };
    let room = BoxConstraints::loose(Size::new(50.0, 40.0));
    let mut run =
        RenderTester::mount(fills(OverflowBoxFit::Max).child(box_node(Unasked).label("child")))
            .with_constraints(room)
            .run_layout();
    let (root, child) = (run.root(), run.id("child"));
    assert_eq!(run.dry_layout(root, room), Size::new(50.0, 40.0));
    assert_eq!(run.box_geometry(root), Size::new(50.0, 40.0));
    assert_eq!(run.box_geometry(child), Size::new(80.0, 40.0));
    assert_eq!(run.offset(child), Offset::ZERO);

    let open_below = BoxConstraints::new(0.0, 50.0, 0.0, f64::INFINITY);
    let run = RenderTester::mount(fills(OverflowBoxFit::Max).child(box_node(Lined)))
        .with_constraints(open_below)
        .run_layout();
    assert_eq!(run.box_geometry(run.root()), Size::new(50.0, 20.0));
}

/// A turned box without a child has nothing to turn, so no layer, at its first frame and after a
/// change that could move one.
#[test]
fn a_turned_box_without_a_child_has_no_layer() {
    let mut run =
        RenderTester::mount(box_node(Mounted::new(RenderRotatedBox::new(1))).label("turned"))
            .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
            .run_frame();
    let turned = |run: &FrameRun| {
        let layers = run.structure();
        layers.iter().any(|layer| layer.contains("Transform"))
    };
    assert!(!turned(&run));
    let id = run.id("turned");
    update_render_object::<Mounted<RenderRotatedBox>>(run.owner_mut(), id, |node| {
        node.update(&mut RenderRotatedBox::new(3))
    });
    run.pump();
    assert!(!turned(&run));
    assert!(run.is_clean());
}

/// A child fitted into a box without width is neither seen nor announced.
#[test]
fn a_child_fitted_into_nothing_is_not_announced() {
    let announced = |width: f64| {
        let child = annotated(
            RenderSemanticsAnnotations::from_configuration(labelled("fitted")).with_container(true),
        )
        .child(box_node(RenderColoredBox::red(20.0, 10.0)));
        let run =
            RenderTester::mount(box_node(Mounted::new(RenderFittedBox::default())).child(child))
                .with_constraints(BoxConstraints::tight(Size::new(width, 50.0)))
                .with_semantics_enabled()
                .run_frame();
        announced_labels(&run)
    };
    assert_eq!(announced(40.0), ["fitted"]);
    assert_eq!(announced(0.0), Vec::<String>::new());
}

/// One bound of an overflow box never ends below or above the other, which the box has from its
/// room, and one that is no size counts as zero. The child takes the least or the most it may.
#[test]
fn one_bound_of_an_overflow_box_never_crosses_the_other() {
    let nan = Some(f64::NAN);
    for (min_width, max_width, max_height, least, most) in [
        (None, Some(50.0), None, (50.0, 100.0), (50.0, 100.0)),
        (Some(200.0), None, None, (200.0, 100.0), (200.0, 100.0)),
        (nan, None, Some(-10.0), (0.0, 0.0), (100.0, 0.0)),
    ] {
        for (asks, (width, height)) in [(0.0, least), (1000.0, most)] {
            let overflow = RenderConstrainedOverflowBox::new(
                Alignment::CENTER,
                min_width,
                max_width,
                None,
                max_height,
                OverflowBoxFit::Max,
            );
            let run = RenderTester::mount(
                box_node(Mounted::new(overflow))
                    .child(box_node(RenderColoredBox::red(asks, asks)).label("child")),
            )
            .with_constraints(BoxConstraints::tight(Size::new(100.0, 100.0)))
            .run_layout();
            let child = run.box_geometry(run.id("child"));
            assert_eq!(
                child,
                Size::new(width, height),
                "{min_width:?} to {max_width:?} over {asks}"
            );
        }
    }
}

/// A covering fit cuts what leaves the box, and nothing where the box has no area to show it in.
#[test]
fn a_box_without_area_cuts_nothing() {
    for (width, cuts) in [(40.0, true), (0.0, false)] {
        let fitted = RenderFittedBox::default()
            .with_fit(BoxFit::Cover)
            .with_clip_behavior(Clip::HardEdge);
        let run = RenderTester::mount(
            box_node(Mounted::new(fitted)).child(box_node(RenderColoredBox::red(20.0, 10.0))),
        )
        .with_constraints(BoxConstraints::tight(Size::new(width, 50.0)))
        .run_frame();
        let layers = run.structure();
        let clipped = layers.iter().any(|layer| layer.contains("Clip"));
        assert_eq!(clipped, cuts, "{width} wide: {layers:?}");
    }
}

/// What sizes or places nothing leaves an animated box as it is without it: a factor below 0 or
/// not finite, an alignment that is not finite, and a first value of the animation that is none.
#[test]
fn an_animated_box_passes_over_what_it_cannot_use() {
    let laid_out = |node: TreeNode| {
        let run = RenderTester::mount(
            node.child(box_node(RenderColoredBox::red(40.0, 20.0)).label("child")),
        )
        .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
        .run_frame();
        (run.box_geometry(run.root()), run.offset(run.id("child")))
    };
    let filled = Size::new(100.0, 100.0);
    let centred = Offset::new(30.0, 40.0);
    for factor in [-1.0, f64::NAN, f64::INFINITY] {
        let aligned = RenderAnimatedAlign::new(Rc::new(ConstantAnimation::new(Alignment::CENTER)))
            .with_width_factor(factor)
            .with_height_factor(factor);
        assert_eq!(
            laid_out(box_node(Mounted::new(aligned))),
            (filled, centred),
            "{factor}"
        );
        let unrolled = RenderAnimatedSizeFactor::new(
            Axis::Vertical,
            Rc::new(ConstantAnimation::new(f64::NAN)),
            Alignment::new(0.0, f64::NAN),
        )
        .with_cross_factor(factor);
        assert_eq!(
            laid_out(box_node(Mounted::new(unrolled))),
            (Size::new(100.0, 20.0), Offset::new(30.0, 0.0)),
            "{factor}: the whole of the child"
        );
    }
}
