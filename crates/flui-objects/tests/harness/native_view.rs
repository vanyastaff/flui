//! Rows of [`RenderNativeView`]: the place of a system's view, over a stand-in that a frame shows
//! where it cannot show the view (ADR-0577).

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::{IdMint, NativeViewId};
use flui_interaction::pointer::HitTestBehavior;
use flui_layer::Layer;
use flui_objects::{
    RenderAbsorbPointer, RenderAlign, RenderClipOval, RenderColoredBox, RenderConstrainedBox,
    RenderIgnorePointer, RenderListener, RenderNativeView, RenderSemanticsAnnotations, RenderStack,
    RenderTransform, SubtreeAnchor,
};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, DrawOp};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::input_regions::InputRegionKind;
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::StackParentData;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, TreeNode, box_node};

use super::{annotated, configure, labelled};

const PLACE: Size = Size::new(80.0, 40.0);

fn a_view() -> NativeViewId {
    IdMint::new().next().expect("a fresh mint issues")
}

/// The place of a view named in `stands`, over a labelled box that stands in for it.
fn place(stands: &SubtreeAnchor, shown: Option<NativeViewId>) -> FrameRun {
    let stand_in = annotated(
        RenderSemanticsAnnotations::from_configuration(labelled("stand-in")).with_container(true),
    )
    .label("stand-in")
    .child(box_node(RenderColoredBox::red(PLACE.width, PLACE.height)).label("ink"));
    let place = RenderNativeView::new(stands.clone()).showing(shown);
    RenderTester::mount(box_node(Mounted::new(place)).label("place").child(stand_in))
        .with_constraints(super::loose(200.0))
        .with_semantics_enabled()
        .run_frame()
}

/// The draws of the frame, in order: a box by its rectangle, the hole of a view by its own.
fn draws(run: &FrameRun) -> Vec<(Option<NativeViewId>, Rect)> {
    let tree = run.layer_tree().expect("a painted frame");
    let mut draws = Vec::new();
    for (_, node) in tree.iter() {
        let Layer::Picture(picture) = node.layer() else {
            continue;
        };
        draws.extend(
            picture
                .picture()
                .iter()
                .filter_map(|command| match &command.op {
                    DrawOp::Rect { rect, .. } => Some((None, *rect)),
                    DrawOp::NativeView { view, dst } => Some((Some(*view), *dst)),
                    _ => None,
                }),
        );
    }
    draws
}

/// The stand-in is painted under the hole, and not in place of it: a frame that shows no view
/// there shows the stand-in, with no word from the window.
pub(super) fn harness_native_view_is_a_hole_over_what_stands_in_for_it() {
    let (stands, view) = (SubtreeAnchor::new(), a_view());
    let mut run = place(&stands, None);
    let id = run.id("place");
    let whole = Rect::from_origin_size(Point::ZERO, PLACE);
    assert_eq!(draws(&run), [(None, whole)]);
    assert_eq!(stands.get(), Some(id), "the window reads its size there");
    assert_eq!(run.owner().box_size(id), Some(PLACE));

    let shown = RenderNativeView::new(stands.clone()).showing(Some(view));
    configure(&mut run, id, shown);
    run.pump();
    assert_eq!(draws(&run), [(None, whole), (Some(view), whole)]);

    configure(&mut run, id, RenderNativeView::new(stands));
    run.pump();
    assert_eq!(draws(&run), [(None, whole)]);
}

pub(super) fn harness_native_view_takes_the_pointer_and_the_screen_reader_from_its_stand_in() {
    let stands = SubtreeAnchor::new();
    let mut run = place(&stands, None);
    let (id, ink) = (run.id("place"), run.id("ink"));
    let speaks = |run: &FrameRun| {
        let owner = run.owner().semantics_owner().expect("semantics is enabled");
        let stand_in = run.id("stand-in").into();
        owner.tree().find_by_accessibility_id(stand_in).is_some()
    };
    assert_eq!((run.hit_first(5.0, 5.0), speaks(&run)), (Some(ink), true));

    // A frame with a hole for it is on its way, or cannot have one: the user sees the stand-in.
    let ready = RenderNativeView::new(stands.clone()).showing(Some(a_view()));
    configure(&mut run, id, ready);
    run.pump();
    assert_eq!((run.hit_first(5.0, 5.0), speaks(&run)), (Some(ink), true));
    assert_eq!(parts(&run), []);

    let shown = RenderNativeView::new(stands)
        .showing(Some(a_view()))
        .seen(true);
    configure(&mut run, id, shown);
    run.pump();
    assert_eq!((run.hit_first(5.0, 5.0), speaks(&run)), (Some(id), false));
    let owner = run.owner().semantics_owner().expect("semantics is enabled");
    let stands = owner.tree().find_by_accessibility_id(id.into());
    let stands = stands.expect("the view has a place in the tree");
    let stands = owner.tree().get(stands).expect("the tree has it");
    assert_eq!(stands.config().native_view(), Some(a_view()));
}

/// Boxes over a view that fills a window of 100 by 60.
fn covered_by(over: impl IntoIterator<Item = TreeNode>) -> FrameRun {
    let place = RenderNativeView::new(SubtreeAnchor::new())
        .showing(Some(a_view()))
        .seen(true);
    let place = box_node(Mounted::new(place))
        .label("place")
        .child(box_node(RenderColoredBox::red(WINDOW.width, WINDOW.height)));
    let stack = box_node(Mounted::new(RenderStack::new())).child(place);
    let stack = over.into_iter().fold(stack, TreeNode::child);
    RenderTester::mount(stack).with_size(WINDOW).run_frame()
}

const WINDOW: Size = Size::new(100.0, 60.0);

fn at(left: f64, top: f64) -> StackParentData {
    StackParentData::new().with_left(left).with_top(top)
}

fn button(width: f64, height: f64) -> TreeNode {
    let listener = RenderListener::new(HitTestBehavior::Opaque);
    let label = box_node(RenderColoredBox::green(width / 2.0, height / 2.0));
    let label = box_node(Mounted::new(RenderAlign::new(Alignment::CENTER))).child(label);
    let sized = RenderConstrainedBox::new(BoxConstraints::tight(Size::new(width, height)));
    box_node(Mounted::new(listener)).child(box_node(Mounted::new(sized)).child(label))
}

fn full_of(node: TreeNode) -> TreeNode {
    node.with_stack_parent_data(at(0.0, 0.0).with_right(0.0).with_bottom(0.0))
}

/// The parts that are the view's own.
fn parts(run: &FrameRun) -> Vec<Rect> {
    let regions = run.owner().input_regions().into_iter();
    let is_part = |kind| matches!(kind, InputRegionKind::NativeView(_));
    regions
        .filter(|region| is_part(region.kind()))
        .map(|region| region.rect())
        .collect()
}

/// Asserts that a press in the middle of each pixel is the view's where the page's hit test finds
/// the view, and nowhere else; `except` of the pixels may be the page's though nothing is there.
fn assert_parts_are_the_hit_tests_answer(case: &str, run: &FrameRun, except: usize) {
    let (parts, view) = (parts(run), run.id("place"));
    for (at, a) in parts.iter().enumerate() {
        for b in &parts[at + 1..] {
            let both = a.intersect(b).filter(|both| !both.is_empty());
            assert_eq!(both, None, "{case}: two parts share a place");
        }
    }
    let mut lost = 0;
    for (x, y) in (0..60).flat_map(|y| (0..100).map(move |x| (x, y))) {
        let point = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
        let is_found = run.hit(point.x, point.y).contains(&view);
        let is_part = parts.iter().any(|part| part.contains(point));
        assert!(
            is_found || !is_part,
            "{case}: a press at {point:?} is the page's"
        );
        lost += usize::from(is_found && !is_part);
    }
    assert!(
        lost <= except,
        "{case}: {lost} pixels of the view take no press"
    );
}

pub(super) fn harness_native_view_has_the_presses_nothing_over_it_takes() {
    let scene = |over: Vec<TreeNode>| covered_by(over);
    let nothing = scene(vec![]);
    let whole = Rect::from_origin_size(Point::ZERO, WINDOW);
    assert_eq!(parts(&nothing), [whole]);

    let ignored = || box_node(Mounted::new(RenderIgnorePointer::new(true)));
    let absorbing = || box_node(Mounted::new(RenderAbsorbPointer::new(true)));
    let clear = || {
        let sized = RenderConstrainedBox::new(BoxConstraints::tight(WINDOW));
        box_node(Mounted::new(sized))
    };
    let round = || {
        let clip = RenderClipOval::new(Clip::AntiAlias);
        box_node(Mounted::new(clip)).child(button(20.0, 20.0))
    };
    // A page of controls over the view, one of them across its edge.
    let controls = || {
        box_node(Mounted::new(RenderStack::new()))
            .child(button(20.0, 10.0).with_stack_parent_data(at(5.0, 5.0)))
            .child(button(30.0, 20.0).with_stack_parent_data(at(20.0, 10.0)))
            .child(button(20.0, 10.0).with_stack_parent_data(at(90.0, 40.0)))
    };
    let round_corners = 100;
    let cases = [
        (
            "a control",
            vec![button(20.0, 10.0).with_stack_parent_data(at(30.0, 20.0))],
            0,
        ),
        ("a page of controls", vec![full_of(controls())], 0),
        (
            "what lets presses through",
            vec![full_of(ignored().child(button(100.0, 60.0)))],
            0,
        ),
        ("a clear box", vec![full_of(clear())], 0),
        ("a barrier", vec![full_of(absorbing().child(clear()))], 0),
        (
            "a button moved in from beside the view",
            vec![
                box_node(Mounted::new(RenderTransform::translate(-60.0, 0.0)))
                    .child(button(20.0, 10.0))
                    .with_stack_parent_data(at(100.0, 20.0)),
            ],
            0,
        ),
        (
            "a button grown past its box",
            vec![
                box_node(Mounted::new(RenderTransform::uniform_scale(3.0)))
                    .child(button(10.0, 10.0))
                    .with_stack_parent_data(at(45.0, 25.0)),
            ],
            0,
        ),
        (
            "a round button",
            vec![round().with_stack_parent_data(at(40.0, 20.0))],
            round_corners,
        ),
    ];
    for (case, over, except) in cases {
        assert_parts_are_the_hit_tests_answer(case, &scene(over), except);
    }
}

/// Bars that cross one another leave 46 by 26 places between them. The host is told of no more parts
/// than it can take, and what is not a part is the page's.
pub(super) fn harness_native_view_has_a_bounded_number_of_parts() {
    let across = (0..45).map(|at| (f64::from(at) * 2.0 + 1.0, 0.0, 1.0, 60.0));
    let down = (0..25).map(|at| (0.0, f64::from(at) * 2.0 + 1.0, 100.0, 1.0));
    let bars = across.chain(down);
    let bars = bars.map(|(left, top, width, height)| {
        button(width, height).with_stack_parent_data(at(left, top))
    });
    let crossed = covered_by(bars);
    assert_parts_are_the_hit_tests_answer("crossed bars", &crossed, 6000);
    assert!((1..=512).contains(&parts(&crossed).len()));
}

/// What keeps presses from the view, around it, keeps its whole place, and a clip cuts it.
pub(super) fn harness_native_view_has_no_press_its_ancestors_keep() {
    let place = || {
        let place = RenderNativeView::new(SubtreeAnchor::new())
            .showing(Some(a_view()))
            .seen(true);
        box_node(Mounted::new(place))
            .label("place")
            .child(box_node(RenderColoredBox::red(80.0, 40.0)))
    };
    let mount = |node: TreeNode| {
        RenderTester::mount(box_node(Mounted::new(RenderStack::new())).child(node))
            .with_size(WINDOW)
            .run_frame()
    };
    let ignored = box_node(Mounted::new(RenderIgnorePointer::new(true))).child(place());
    assert_eq!(parts(&mount(ignored)), []);
    let absorbed = box_node(Mounted::new(RenderAbsorbPointer::new(true))).child(place());
    assert_eq!(parts(&mount(absorbed)), []);
    let clip = RenderClipOval::new(Clip::AntiAlias);
    let clipped = box_node(Mounted::new(clip)).child(place());
    let whole = Rect::from_ltrb(0.0, 0.0, 80.0, 40.0);
    assert_eq!(
        parts(&mount(clipped)),
        [whole],
        "the frame cuts the view's shape"
    );
    let outside = place().with_stack_parent_data(at(50.0, 30.0));
    let seen = Rect::from_ltrb(50.0, 30.0, 100.0, 60.0);
    assert_eq!(parts(&mount(outside)), [seen]);
}
