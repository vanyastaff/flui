//! Rows of the motion a transform states (ADR-0425 §2): `RenderAnimatedTransform` reads it from
//! its animation's `is_animating()` with the value, and `RenderTransform` and `RenderContainer`
//! carry a moving translation as a layer. Each row reads the motion where the engine does, on
//! the frame's `TransformLayer`, and where a coordinate query does, on the node's
//! `paint_effects`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationRegistry, AnimationStatus, ConstantAnimation, Curve,
    CurvedAnimation, DrivenController, ProxyAnimation, StatusObserver,
};
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_foundation::{
    ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, Subscription, TextDirection,
};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitTestResult;
use flui_layer::{
    Layer, MotionTrack, Spring, SpringTrack, TrackTime, TransformLayer, TransformTrack,
};
use flui_objects::{
    Movement, RenderAlign, RenderAnimatedMatrix, RenderAnimatedTransform, RenderColoredBox,
    RenderContainer, RenderFlex, RenderRepaintBoundary, RenderSizedOverflowBox, RenderTransform,
    Scaling, Shifting, Sliding, TranslationFraction, Turning,
};
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::{Mounted, Render, Through};
use flui_rendering::pipeline::HitQuery;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{
    FrameRun, Probe, RenderReads, RenderTester, box_node, update_render_object,
};
use flui_rendering::traits::{PaintTransform, TransformMotion};
use flui_rendering::{RenderObject, RenderUpdateImpact};

/// Nodes a composited-layer update repaints in these shapes: the root row,
/// which re-records around the boundary's patched capture. A repaint of the
/// boundary's subtree paints the boundary, the transform and the child too.
const PATCH_REPAINTS: u64 = 1;

/// The child every row transforms: a red box of 40 × 40.
const CHILD: Size = Size::new(40.0, 40.0);

/// A controller on a clock of its own, driven by `tick_at`, and its owner.
fn controller(value: f64) -> (DrivenController, AnimationController) {
    let owner = AnimationController::builder(Duration::from_millis(100))
        .build_on(Some(&AnimationRegistry::new()));
    let handle = owner.controller().clone();
    handle.set_value(value).expect("no build is running");
    (owner, handle)
}

/// `node` under a repaint boundary under a row, so a layer update patches the
/// boundary's capture.
fn mounted(node: flui_rendering::testing::TreeNode) -> FrameRun {
    RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(box_node(Mounted::new(RenderRepaintBoundary)).child(node.label("transform"))),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame()
}

/// The motion of each `TransformLayer` the last frame built, in pre-order.
fn layer_motions(run: &FrameRun) -> Vec<TransformMotion> {
    run.layer_tree().map_or_default(|tree| {
        tree.iter()
            .filter_map(|(_, node)| match node.layer() {
                Layer::Transform(layer) => Some(layer.motion()),
                _ => None,
            })
            .collect::<Vec<TransformMotion>>()
    })
}

/// The motion `paint_effects` reports for the one `RenderAnimatedTransform`, `None` when it
/// reports no transform.
fn animated_effect(run: &FrameRun) -> Option<TransformMotion> {
    let reads = run.read_all::<Mounted<RenderAnimatedTransform<Scaling>>, Option<TransformMotion>>(
        |node| {
            RenderObject::<BoxProtocol>::paint_effects(node, CHILD)
                .and_then(|effects| effects.transform)
                .map(|transform| transform.motion())
        },
    );
    assert_eq!(reads.len(), 1, "one animated transform in the tree");
    reads[0].1
}

/// Pumps one frame and returns the nodes it painted.
fn pump(run: &mut FrameRun) -> u64 {
    let before = run.owner().counters().nodes_painted;
    run.pump();
    run.owner().counters().nodes_painted - before
}

/// A curve that follows its progress to 0.75 and answers NaN at the end: a
/// run whose last value is not finite.
struct NonFiniteAtTheEnd;

impl Curve for NonFiniteAtTheEnd {
    fn transform(&self, t: f64) -> f64 {
        if t >= 1.0 { f64::NAN } else { 0.5 + 0.25 * t }
    }
}

/// A scale over a controller the row drives: moving while a run holds the
/// controller, at rest after the run completes, after `stop()`, after
/// `set_value`, after a swap to a parent at rest and after a run that ends on
/// a value that is not finite. A flip of the motion alone patches the layer;
/// an end on the identity removes it. A disposal mid-run leaves the sample
/// and marks nothing, and the next attach reads the source at rest.
#[test]
fn harness_animated_transform_states_its_motion() {
    let (_owner, c) = controller(0.5);
    let proxy = ProxyAnimation::new(Rc::new(c.clone()) as Rc<dyn Animation<f64>>);
    let mut run = mounted(
        box_node(Mounted::new(RenderAnimatedTransform::<Scaling>::new(
            Rc::new(proxy.clone()),
        )))
        .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height))),
    );
    assert_eq!(
        layer_motions(&run),
        [TransformMotion::AtRest],
        "a held scale is at rest"
    );

    // The start of a run changes the motion alone: the layer is patched.
    c.forward().expect("no build is running");
    let flipped = pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [TransformMotion::Moving],
        "a running scale is moving"
    );
    assert_eq!(animated_effect(&run), Some(TransformMotion::Moving));
    assert!(
        flipped <= PATCH_REPAINTS,
        "a flip of the motion alone patches the layer: {flipped} painted"
    );

    c.tick_at(Duration::from_millis(16));
    pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [TransformMotion::Moving],
        "a tick inside the run"
    );

    // The run ends on the identity: the layer goes, which is a paint.
    c.tick_at(Duration::from_millis(200));
    let ended = pump(&mut run);
    assert!(!c.is_animating());
    assert!(layer_motions(&run).is_empty(), "the identity has no layer");
    assert_eq!(animated_effect(&run), None);
    assert!(
        ended > PATCH_REPAINTS,
        "an end on the identity repaints: {ended} painted"
    );

    // A run that completes off the identity comes to rest on its layer.
    c.animate_to(0.75, None).expect("no build is running");
    c.tick_at(Duration::from_millis(16));
    pump(&mut run);
    assert_eq!(layer_motions(&run), [TransformMotion::Moving]);
    c.tick_at(Duration::from_millis(200));
    pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [TransformMotion::AtRest],
        "a completed run is at rest"
    );

    // `stop()` ends the run where it stands: the motion alone flips back.
    c.forward().expect("no build is running");
    pump(&mut run);
    assert_eq!(layer_motions(&run), [TransformMotion::Moving]);
    c.stop().expect("no build is running");
    let stopped = pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [TransformMotion::AtRest],
        "a stopped run is at rest"
    );
    assert!(
        stopped <= PATCH_REPAINTS,
        "a stop patches the layer: {stopped} painted"
    );

    c.forward().expect("no build is running");
    pump(&mut run);
    c.set_value(0.6).expect("no build is running");
    pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [TransformMotion::AtRest],
        "set_value ends the run"
    );

    // A swap to a parent at rest is read anew.
    c.forward().expect("no build is running");
    pump(&mut run);
    assert_eq!(animated_effect(&run), Some(TransformMotion::Moving));
    proxy.set_parent(Rc::new(ConstantAnimation::new(0.5)));
    pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [TransformMotion::AtRest],
        "a parent at rest"
    );

    // A run that ends on a value that is not finite keeps the last finite
    // value and still comes to rest.
    c.set_value(0.0).expect("no build is running");
    let curved = CurvedAnimation::new(
        Rc::new(c.clone()) as Rc<dyn Animation<f64>>,
        NonFiniteAtTheEnd,
    );
    proxy.set_parent(Rc::new(curved));
    c.forward().expect("no build is running");
    c.tick_at(Duration::from_millis(16));
    pump(&mut run);
    assert_eq!(layer_motions(&run), [TransformMotion::Moving]);
    c.tick_at(Duration::from_millis(200));
    pump(&mut run);
    assert!(!c.is_animating());
    assert!(c.value() >= 1.0, "the run ended on the curve's NaN");
    assert_eq!(
        animated_effect(&run),
        Some(TransformMotion::AtRest),
        "a non-finite end comes to rest"
    );

    disposal_keeps_the_sample_until_reattach();
}

/// A disposal mid-run calls no listener: the node keeps its whole last
/// sample, a moving layer, and marks nothing. A detach drops the
/// subscription, and the attach that follows reads the disposed source at
/// rest.
fn disposal_keeps_the_sample_until_reattach() {
    let (mut owner, c) = controller(0.5);
    let mut run = mounted(
        box_node(Mounted::new(RenderAnimatedTransform::<Scaling>::new(
            Rc::new(ProxyAnimation::new(
                Rc::new(c.clone()) as Rc<dyn Animation<f64>>
            )),
        )))
        .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height))),
    );
    c.forward().expect("no build is running");
    pump(&mut run);
    assert_eq!(layer_motions(&run), [TransformMotion::Moving]);

    owner.dispose();
    assert!(!c.is_animating(), "a disposed source answers at rest");
    assert!(!run.pump().painted, "a disposal marks nothing");
    assert_eq!(
        animated_effect(&run),
        Some(TransformMotion::Moving),
        "a disposal leaves the sample"
    );

    let transform = run
        .only::<Mounted<RenderAnimatedTransform<Scaling>>>()
        .expect("one animated transform")
        .render;
    let boundary = run
        .only::<Mounted<RenderRepaintBoundary>>()
        .expect("one boundary")
        .render;
    let token = run
        .owner_mut()
        .detach_render_subtrees(&[transform])
        .expect("the transform detaches");
    flui_rendering::testing::append_child(run.owner_mut(), boundary, transform);
    run.owner_mut()
        .attach_render_subtrees(token)
        .expect("the transform reattaches");
    pump(&mut run);
    assert_eq!(
        animated_effect(&run),
        Some(TransformMotion::AtRest),
        "the attach reads the disposed source at rest"
    );
}

/// What a transform or container under test reports, read off the frame.
#[derive(Debug, PartialEq)]
struct Reported {
    /// Where the red child stands in the window.
    child: Vec<Rect>,
    /// The motion of each transform layer the frame built.
    layers: Vec<TransformMotion>,
}

fn reported(run: &FrameRun) -> Reported {
    Reported {
        child: run.draw_list().rects_of(Color::RED),
        layers: layer_motions(run),
    }
}

/// For `RenderTransform` and `RenderContainer`, the picture, the layer and what an update marks
/// agree on a translation at rest (a child offset, no layer) and moving (a layer): the child stands
/// at the same place either way, the motion alone marks a paint at the crossing, a new matrix while
/// moving patches the layer, and a scale owns its layer on both sides.
#[test]
fn harness_a_moving_translation_owns_a_layer() {
    type Show = fn(&mut FrameRun, Matrix4, TransformMotion) -> RenderUpdateImpact;
    type Effect = fn(&FrameRun) -> Option<TransformMotion>;

    fn transform(matrix: Matrix4, motion: TransformMotion) -> RenderTransform {
        RenderTransform::new(matrix).with_motion(motion)
    }
    fn container(matrix: Matrix4, motion: TransformMotion) -> RenderContainer {
        RenderContainer::new().with_transform(PaintTransform::new(matrix, motion))
    }
    fn effect<R: RenderObject<BoxProtocol>>(run: &FrameRun) -> Option<TransformMotion> {
        run.read_all::<R, Option<TransformMotion>>(|node| {
            RenderObject::<BoxProtocol>::paint_effects(node, CHILD)
                .and_then(|effects| effects.transform)
                .map(|transform| transform.motion())
        })[0]
            .1
    }

    let translation = Matrix4::translation(10.0, 0.0, 0.0);
    let child = || box_node(RenderColoredBox::red(CHILD.width, CHILD.height));
    let cases: [(&str, flui_rendering::testing::TreeNode, Show, Effect); 2] = [
        (
            "RenderTransform",
            box_node(Mounted::new(transform(
                translation,
                TransformMotion::AtRest,
            )))
            .child(child()),
            |run, matrix, motion| updated(run, transform(matrix, motion)),
            effect::<Mounted<RenderTransform>>,
        ),
        (
            "RenderContainer",
            box_node(Mounted::new(container(
                translation,
                TransformMotion::AtRest,
            )))
            .child(child()),
            |run, matrix, motion| updated(run, container(matrix, motion)),
            effect::<Mounted<RenderContainer>>,
        ),
    ];
    for (name, node, show, effect) in cases {
        let mut run = mounted(node);
        let at_rest = reported(&run);
        assert!(
            at_rest.layers.is_empty(),
            "{name}: a translation at rest is an offset"
        );
        assert_eq!(effect(&run), None, "{name}: no effect for an offset");
        assert_eq!(
            at_rest.child,
            [Rect::from_xywh(10.0, 0.0, CHILD.width, CHILD.height)],
            "{name}"
        );
        // The node's own box moves with the picture, by a layer or without.
        let own_box = |run: &FrameRun| {
            let nodes = run.owner().presented_nodes(TrackTime::REST);
            let own = nodes.iter().find(|node| node.name == name);
            own.expect("the node is presented").rect
        };
        assert_eq!(own_box(&run), at_rest.child[0], "{name}: at rest");

        assert_eq!(
            show(&mut run, translation, TransformMotion::Moving),
            RenderUpdateImpact::PAINT,
            "{name}: the motion alone crosses into a layer"
        );
        let crossing = pump(&mut run);
        let moving = reported(&run);
        assert_eq!(
            moving.layers,
            [TransformMotion::Moving],
            "{name}: a moving translation is a layer"
        );
        assert_eq!(effect(&run), Some(TransformMotion::Moving), "{name}");
        assert_eq!(
            moving.child, at_rest.child,
            "{name}: the statement moves no pixel"
        );
        assert_eq!(own_box(&run), moving.child[0], "{name}: moving");
        assert!(crossing > PATCH_REPAINTS, "{name}: the crossing repaints");

        let farther = Matrix4::translation(20.0, 0.0, 0.0);
        assert_eq!(
            show(&mut run, farther, TransformMotion::Moving),
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS,
            "{name}: a moving translation patches its layer"
        );
        let patched = pump(&mut run);
        assert!(patched <= PATCH_REPAINTS, "{name}: {patched} painted");
        assert_eq!(
            reported(&run).child,
            [Rect::from_xywh(20.0, 0.0, CHILD.width, CHILD.height)],
            "{name}"
        );

        assert_eq!(
            show(&mut run, farther, TransformMotion::AtRest),
            RenderUpdateImpact::PAINT,
            "{name}: coming to rest crosses back to an offset"
        );
        pump(&mut run);
        let rested = reported(&run);
        assert!(rested.layers.is_empty(), "{name}");
        assert_eq!(
            rested.child,
            [Rect::from_xywh(20.0, 0.0, CHILD.width, CHILD.height)],
            "{name}"
        );

        // A scale owns its layer at rest and moving: the flip is a patch.
        let half = Matrix4::scaling(0.5, 0.5, 1.0);
        let _ = show(&mut run, half, TransformMotion::AtRest);
        pump(&mut run);
        assert_eq!(reported(&run).layers, [TransformMotion::AtRest], "{name}");
        assert_eq!(
            show(&mut run, half, TransformMotion::Moving),
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE,
            "{name}: a scale keeps its layer"
        );
        let flipped = pump(&mut run);
        assert_eq!(reported(&run).layers, [TransformMotion::Moving], "{name}");
        assert!(flipped <= PATCH_REPAINTS, "{name}: {flipped} painted");

        // The identity while moving is no layer, and a flip on it marks nothing.
        let _ = show(&mut run, Matrix4::IDENTITY, TransformMotion::Moving);
        pump(&mut run);
        assert!(reported(&run).layers.is_empty(), "{name}");
        assert_eq!(
            show(&mut run, Matrix4::IDENTITY, TransformMotion::AtRest),
            RenderUpdateImpact::NONE,
            "{name}: the identity has no layer to state"
        );
    }
}

/// Gives the one node of configuration `T` its `next` one; what that marked.
fn updated<T: Render>(run: &mut FrameRun, mut next: T) -> RenderUpdateImpact
where
    Mounted<T>: RenderObject<BoxProtocol>,
{
    let impact = Cell::new(RenderUpdateImpact::NONE);
    let id = run.only::<Mounted<T>>().expect("one node").render;
    update_render_object::<Mounted<T>>(run.owner_mut(), id, |node| {
        impact.set(node.update(&mut next));
        impact.get()
    });
    impact.get()
}

/// Where the tracks of these rows start.
const START: TrackTime = TrackTime::from_nanos(2_000_000_000);

/// A spring from 0 to `to` that starts at [`START`], with 60 ms of it about half the way.
fn spring_to(to: f64) -> MotionTrack {
    let spring = Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring");
    let distance = to.abs().max(1.0) * 1e-4;
    MotionTrack::from(SpringTrack::try_new(spring, START, 0.0, to, distance).expect("a track"))
}

/// The track of the transform layer of the last frame, which has one.
fn drawn(run: &FrameRun) -> TransformTrack {
    let layers = layers(run);
    let [layer] = layers.as_slice() else {
        panic!("one transform layer expected, found {}", layers.len());
    };
    layer.track().expect("the layer carries a track").clone()
}

fn layers(run: &FrameRun) -> Vec<TransformLayer> {
    run.layer_tree().map_or_default(|tree| {
        tree.iter()
            .filter_map(|(_, node)| match node.layer() {
                Layer::Transform(layer) => Some(layer.clone()),
                _ => None,
            })
            .collect::<Vec<TransformLayer>>()
    })
}

/// Whether a touch at `(x, 20)` that asks about `at` reaches the button.
fn hits(run: &FrameRun, x: f64, at: TrackTime) -> bool {
    let mut result = HitTestResult::new();
    run.owner().hit_test(
        Offset::new(x, 20.0),
        HitQuery::at(PointerKind::Touch, at),
        &mut result,
    );
    let button = run.id("button");
    result.path().iter().any(|entry| entry.target == button)
}

/// A button of [`CHILD`]'s size, at the left of a node five of it wide, so that it stays inside the
/// boxes around it all its way: a point outside a box never reaches its children.
fn button_in<T: Render<Children = Through>>(config: T) -> FrameRun
where
    Mounted<T>: RenderObject<BoxProtocol>,
{
    mounted(
        box_node(Mounted::new(config)).child(
            box_node(Mounted::new(
                RenderAlign::new(Alignment::TOP_LEFT).with_width_factor(5.0),
            ))
            .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height)).label("button")),
        ),
    )
}

/// A transform that states a track (ADR-0439 §2, §4) paints one layer that carries it, and a
/// hit test that names a time finds the child where the layer's sample at that time draws it,
/// to within half a pixel on each edge: mid-flight, at the start and at rest. A track that
/// replaces a moving one patches the layer and keeps the place the child is hit at. While the
/// track moves at the time asked about, the tree names no hit revision. Where hits do not follow,
/// the child is hit where it was laid out the whole way.
#[test]
fn harness_a_tracked_transform_is_hit_where_its_track_puts_it() {
    // One animation through every update: another would be another value to read.
    let still: Rc<dyn Animation<Offset>> = Rc::new(ConstantAnimation::new(Offset::ZERO));
    let drawn_by = |track: Option<(MotionTrack, MotionTrack)>| {
        RenderAnimatedTransform::<Shifting>::new(Rc::clone(&still)).with_track(track)
    };
    let mut run = button_in(drawn_by(None));
    assert!(layer_motions(&run).is_empty(), "the identity owns no layer");

    let track = (spring_to(120.0), spring_to(0.0));
    assert_eq!(
        updated(&mut run, drawn_by(Some(track))),
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS,
        "a first track brings the layer"
    );
    assert_eq!(
        updated(&mut run, drawn_by(Some(track))),
        RenderUpdateImpact::NONE
    );
    pump(&mut run);
    let layers = layers(&run);
    let [tracked] = layers.as_slice() else {
        panic!("one transform layer expected, found {}", layers.len());
    };
    assert_eq!(tracked.motion(), TransformMotion::Moving);
    let settled = drawn(&run).settles_at();
    // A hit revision promises nothing while the track moves at the time asked about: the same
    // revision answers differently a tick later (issue #3589).
    let mid = START.saturating_add(Duration::from_millis(60));
    assert_eq!(run.owner().hit_revision(mid), None, "mid-flight");
    assert!(
        run.owner().hit_revision(settled).is_some(),
        "once the track settles"
    );

    let times = [
        (START, "at the start"),
        (mid, "mid-flight"),
        (settled, "at rest"),
        (TrackTime::REST, "with no time named"),
    ];
    for (at, name) in times {
        // Where the raster side draws the button's left edge at that tick.
        let (matrix, _motion) = tracked.sample(at);
        let (left, _) = matrix.transform_point(0.0, 0.0);
        assert!(hits(&run, left + 0.5, at), "{name}: inside the left edge");
        assert!(!hits(&run, left - 0.5, at), "{name}: outside the left edge");
        assert!(
            hits(&run, left + CHILD.width - 0.5, at),
            "{name}: inside the right edge"
        );
        assert!(
            !hits(&run, left + CHILD.width + 0.5, at),
            "{name}: outside the right edge"
        );
    }
    let (matrix, _motion) = tracked.sample(mid);
    let (seen, _) = matrix.transform_point(0.0, 0.0);
    assert!(seen > 41.0 && seen < 79.0, "mid-flight at {seen}");
    assert!(
        !hits(&run, seen + 20.0, TrackTime::REST),
        "a query that names no time finds the button at 120, where it is not yet"
    );

    // Where hits stay with the layout, no time moves them, and nothing is painted for it.
    assert_eq!(
        updated(
            &mut run,
            drawn_by(Some(track)).with_transform_hit_tests(false)
        ),
        RenderUpdateImpact::NONE
    );
    for (at, name) in times {
        assert!(
            hits(&run, 0.5, at) && hits(&run, CHILD.width - 0.5, at),
            "{name}: hit where it was laid out"
        );
        assert!(!hits(&run, CHILD.width + 0.5, at), "{name}: and only there");
    }
    let _ = updated(&mut run, drawn_by(Some(track)));

    // Turned back mid-flight: the layer is patched, and at the switch the button is hit where
    // it was drawn under the track it replaces.
    let turned = |axis: MotionTrack| axis.try_retarget(mid, 0.0).expect("a retarget");
    assert_eq!(
        updated(&mut run, drawn_by(Some((turned(track.0), turned(track.1))))),
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    );
    assert!(
        pump(&mut run) <= PATCH_REPAINTS,
        "a retarget patches the layer"
    );
    assert_eq!(drawn(&run).matrix_at(TrackTime::REST), Matrix4::IDENTITY);
    assert!(hits(&run, seen + 0.5, mid) && !hits(&run, seen - 0.5, mid));
    assert!(
        hits(&run, 0.5, TrackTime::REST),
        "it comes back to rest at 0"
    );

    // Without a track the identity paints with no layer again.
    assert_eq!(updated(&mut run, drawn_by(None)), RenderUpdateImpact::PAINT);
    pump(&mut run);
    assert!(layer_motions(&run).is_empty(), "no track, no layer");
    assert!(
        run.owner().hit_revision(mid).is_some(),
        "no track left to move at any time"
    );
}

/// The track a `RenderAnimatedTransform` draws is told by the node it moves: a spring over a node
/// of no size, whose child draws outside it, still runs to its rest, and a slide whose direction
/// turns mid-run goes on along the mirrored way.
///
/// Red-check: tell the corner of a small node by its own size.
/// ```diff
/// src/proxy/animated_transform.rs
/// -    centre.x.hypot(centre.y).max(OUTSIDE)
/// +    centre.x.hypot(centre.y).max(1e-3)
/// ```
/// Red-check: mark nothing for another reading direction.
/// ```diff
/// src/proxy/animated_transform.rs
/// -    if shown == next {
/// +    if true {
/// ```
#[test]
fn harness_an_animated_transforms_track_follows_its_node() {
    /// The track drawn over a child of `size`.
    fn track_of<M: Movement>(size: Size, node: RenderAnimatedTransform<M>) -> TransformTrack {
        // A box of no size paints nothing itself: the child draws outside it.
        let run = mounted(
            box_node(Mounted::new(node))
                .child(box_node(RenderColoredBox::red(size.width, size.height))),
        );
        drawn(&run)
    }
    let still = || Rc::new(ConstantAnimation::new(1.0));
    // Its own rest is coarse, a quarter of a turn or of the size: the node says how near is near.
    let spring = Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring");
    let track = SpringTrack::try_new(spring, START, 0.0, 1.0, 0.25).expect("a track");
    let track = Some(MotionTrack::from(track));
    for tracked in [
        track_of(
            Size::ZERO,
            RenderAnimatedTransform::<Scaling>::new(still()).with_track(track),
        ),
        track_of(
            Size::ZERO,
            RenderAnimatedTransform::<Turning>::new(still()).with_track(track),
        ),
    ] {
        // Just before it settles a point fifty pixels out is within an eighth of one of its rest.
        let rests = tracked.settles_at();
        let near = TrackTime::from_nanos(rests.as_nanos() - 1);
        let (x, y) = tracked.matrix_at(near).transform_point(50.0, 0.0);
        assert!((x - 50.0).hypot(y) < 0.126, "at ({x}, {y}) as it settles");
    }

    let still: Rc<dyn Animation<TranslationFraction>> =
        Rc::new(ConstantAnimation::new(TranslationFraction::ZERO));
    let read = |direction| {
        RenderAnimatedTransform::<Sliding>::new(Rc::clone(&still))
            .with_text_direction(direction)
            .with_track(Some((spring_to(1.0), spring_to(1.0))))
    };
    let mut run = button_in(read(TextDirection::Ltr));
    let mid = START.saturating_add(Duration::from_millis(60));
    let across = |run: &FrameRun| drawn(run).matrix_at(mid).transform_point(0.0, 0.0).0;
    let ltr = across(&run);
    let _ = updated(&mut run, read(TextDirection::Rtl));
    pump(&mut run);
    assert!(ltr > 1.0, "on its way: {ltr}");
    assert_eq!(across(&run), -ltr);
}

/// A value whose way over the node is none is shown by no layer, whatever the value alone says: a
/// slide of a node with no width stays where it lies, one past what a float holds shows nothing,
/// and each change of the value between them and a common one leaves no stale picture.
///
/// Red-check: let an update pass a node that has no layer to patch, or that has none left.
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/paint/layer_updates.rs
///         }
///         if !without_effect.is_empty() {
/// -            return None;
/// +            return Some(());
/// ```
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/paint/layer_updates.rs
///             if fresh.len() != slots.indices.len() || OwnReach::of(&fresh) != slots.reach {
/// -                return None;
/// +                continue;
/// ```
#[test]
fn harness_an_animated_transform_that_loses_its_layer_is_repainted() {
    let place = Rc::new(Cell::new(0.25));
    let source = ManualSlide {
        changed: ChangeNotifier::new(),
        across: Rc::clone(&place),
    };
    let mut run = button_in(RenderAnimatedTransform::<Sliding>::new(Rc::new(
        source.clone(),
    )));
    let width = 5.0 * CHILD.width;
    let shown = |run: &mut FrameRun, dx: f64| {
        place.set(dx);
        source.changed.notify_listeners();
        run.pump();
        (
            run.draw_list().rects_of(Color::RED),
            layer_motions(run).len(),
        )
    };
    let at = |x: f64| vec![Rect::from_xywh(x, 0.0, CHILD.width, CHILD.height)];
    assert_eq!(shown(&mut run, 0.5), (at(0.5 * width), 1));
    // The product with the width overflows: no layer, though the value alone has one.
    assert_eq!(shown(&mut run, f64::MAX), (vec![], 0));
    assert_eq!(shown(&mut run, 0.25), (at(0.25 * width), 1));

    // A node of no width, where every fraction is no way.
    place.set(0.25);
    let mut run = mounted(
        box_node(Mounted::new(RenderAnimatedTransform::<Sliding>::new(
            Rc::new(source.clone()),
        )))
        .child(
            box_node(Mounted::new(RenderSizedOverflowBox::new(
                Alignment::TOP_LEFT,
                Size::new(0.0, CHILD.height),
            )))
            .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height)).label("button")),
        ),
    );
    for dx in [0.5, 0.75] {
        assert_eq!(shown(&mut run, dx), (at(0.0), 0), "at {dx} of nothing");
    }
}

/// A slide that is under way all the time, at the fraction the test sets.
#[derive(Debug, Clone)]
struct ManualSlide {
    changed: ChangeNotifier,
    across: Rc<Cell<f64>>,
}

impl Listenable for ManualSlide {
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.changed.listen(listener)
    }
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.changed.listen_with_recovery(relay)
    }
}

impl Animation<TranslationFraction> for ManualSlide {
    fn value(&self) -> TranslationFraction {
        TranslationFraction::new(self.across.get(), 0.0)
    }
    fn status(&self) -> AnimationStatus {
        AnimationStatus::Forward
    }
    fn is_animating(&self) -> bool {
        true
    }
    fn listen_status_with_recovery(&self, _: StatusObserver) -> Subscription {
        self.changed.listen(Rc::new(|| {}))
    }
}

/// A transform turns about its alignment and its origin together: either is set without clearing the
/// other, and `None` takes one away alone.
///
/// Red-check: let an alignment clear the origin.
/// ```diff
/// src/layout/transform.rs
/// -        self.view.alignment = alignment.into();
/// +        self.view.alignment = alignment.into();
/// +        self.view.origin = None;
/// ```
#[test]
fn harness_a_transform_pivots_about_its_alignment_and_its_origin() {
    let double = || RenderTransform::new(Matrix4::scaling(2.0, 2.0, 1.0));
    let right = Offset::new(10.0, 0.0);
    for (name, config, corner) in [
        ("neither", double(), (0.0, 0.0)),
        ("origin", double().with_origin(right), (-10.0, 0.0)),
        (
            "both",
            double()
                .with_origin(right)
                .with_alignment(Alignment::CENTER),
            (-30.0, -20.0),
        ),
        (
            "the other way",
            double()
                .with_alignment(Alignment::CENTER)
                .with_origin(right),
            (-30.0, -20.0),
        ),
        (
            "no alignment",
            double()
                .with_origin(right)
                .with_alignment(Alignment::CENTER)
                .with_alignment(None),
            (-10.0, 0.0),
        ),
    ] {
        let run = mounted(
            box_node(Mounted::new(config))
                .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height)).label("button")),
        );
        let place = run
            .owner()
            .transform_to(run.id("button"), run.id("transform"))
            .expect("the button is below the transform");
        assert_eq!(place.transform_point(0.0, 0.0), corner, "{name}");
    }
}

/// A drawn track rests where its picture does, however much finer the widget stated it, and the tree
/// takes the report of that rest for the whole motion. The way over the box is worked out once: each
/// paint states the same track.
///
/// Red-check: work the track out at every question.
/// ```diff
/// src/proxy/animated_transform.rs
/// -            && fit.size == size
/// +            && fit.size == size && false
/// ```
/// Red-check: wait for a rest later than the one drawn.
/// ```diff
/// src/proxy/animated_transform.rs
/// -            .is_some_and(|drawn| drawn.is_settled(at));
/// +            .is_some_and(|drawn| drawn.is_settled(at) && drawn.settles_at() > at);
/// ```
#[test]
fn harness_a_drawn_track_rests_where_its_picture_does() {
    let node = RenderAnimatedTransform::<Sliding>::new(Rc::new(ConstantAnimation::new(
        TranslationFraction::new(1.0, 0.0),
    )))
    .with_track(Some((spring_to(1.0), spring_to(0.0))));
    let mut run = button_in(node);
    let stated = || {
        run.read_all::<Mounted<RenderAnimatedTransform<Sliding>>, _>(|node| {
            RenderObject::<BoxProtocol>::paint_effects(node, Size::new(200.0, 40.0))?.track
        })
        .remove(0)
        .1
        .expect("a track")
    };
    assert!(Arc::ptr_eq(&stated(), &stated()));

    let rests = drawn(&run).settles_at();
    assert!(rests < spring_to(1.0).settles_at(), "a pixel is coarser");
    let before = TrackTime::from_nanos(rests.as_nanos() - 1);
    assert_eq!(run.owner_mut().settle_tracks(before), 0);
    assert_eq!(run.owner_mut().settle_tracks(rests), 1);
    pump(&mut run);
    let layers = layers(&run);
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].track(), None, "the value is drawn again");
}

/// A track whose way over the box is past what a float holds leaves the value to draw, and each new
/// value is shown.
///
/// Red-check: take every stated track for a drawn one.
/// ```diff
/// src/proxy/animated_transform.rs
/// -        (self.fit.borrow().as_ref()).is_none_or(|fit| fit.drawn.is_some())
/// +        (self.fit.borrow().as_ref()).is_none_or(|fit| fit.drawn.is_some() || true)
/// ```
#[test]
fn harness_a_track_that_cannot_be_drawn_leaves_the_value() {
    let place = Rc::new(Cell::new(0.25));
    let source = ManualSlide {
        changed: ChangeNotifier::new(),
        across: Rc::clone(&place),
    };
    let mut run = button_in(
        RenderAnimatedTransform::<Sliding>::new(Rc::new(source.clone()))
            .with_track(Some((spring_to(1e307), spring_to(0.0)))),
    );
    for dx in [0.5, 0.75] {
        place.set(dx);
        source.changed.notify_listeners();
        run.pump();
        let at = Rect::from_xywh(dx * 5.0 * CHILD.width, 0.0, CHILD.width, CHILD.height);
        assert_eq!(run.draw_list().rects_of(Color::RED), [at], "at {dx}");
    }

    // A factor that is finite where its way about the centre is not.
    let (_owner, c) = controller(0.5);
    let mut run = button_in(
        RenderAnimatedTransform::<Scaling>::new(Rc::new(c.clone()))
            .with_track(Some(spring_to(1e307))),
    );
    for factor in [0.75, 0.25] {
        c.set_value(factor).expect("no build is running");
        pump(&mut run);
        let [at] = run.draw_list().rects_of(Color::RED)[..] else {
            panic!("the button at {factor}");
        };
        assert_eq!(at.width(), factor * CHILD.width);
    }
}

/// A turn counted past what the angle in radians can hold still shows the child.
///
/// Red-check: multiply the whole count of turns.
/// ```diff
/// src/proxy/animated_transform.rs
/// -        about_centre(Matrix4::rotation_z(turns.rem_euclid(1.0) * TAU), size)
/// +        about_centre(Matrix4::rotation_z(turns * TAU), size)
/// ```
#[test]
fn harness_a_turn_past_counting_shows_its_child() {
    let turns = Rc::new(ConstantAnimation::new(f64::MAX));
    let run = button_in(RenderAnimatedTransform::<Turning>::new(turns));
    assert_eq!(run.draw_list().rects_of(Color::RED).len(), 1);
}

/// The matrix of a scene that a gesture pans.
#[derive(Debug, Clone)]
struct Panned {
    changed: ChangeNotifier,
    matrix: Rc<Cell<Matrix4>>,
    held: Rc<Cell<bool>>,
}

impl Listenable for Panned {
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.changed.listen(listener)
    }
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.changed.listen_with_recovery(relay)
    }
}

impl Animation<Matrix4> for Panned {
    fn value(&self) -> Matrix4 {
        self.matrix.get()
    }
    fn status(&self) -> AnimationStatus {
        AnimationStatus::Forward
    }
    fn is_animating(&self) -> bool {
        self.held.get()
    }
    fn listen_status_with_recovery(&self, _: StatusObserver) -> Subscription {
        self.changed.listen(Rc::new(|| {}))
    }
}

/// A matrix an animation holds is shown, hit and stated as that of a `RenderTransform`: a
/// translation at rest has no layer, one that is held has, each step of it patches that layer, and
/// a matrix that is not finite leaves the last one shown.
///
/// Red-check: mark a paint for a step of a layer that is there.
/// ```diff
/// src/layout/transform.rs
///         (true, true) if is_moved || motion(shown) != motion(next) => {
/// -            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
/// +            RenderUpdateImpact::PAINT
///         }
/// ```
///
/// Red-check: take every matrix for a usable one.
/// ```diff
/// /crates/flui-rendering/src/layout/tracked.rs
///         self.to_col_major_array()
///             .iter()
/// -            .all(|value| value.is_finite())
/// +            .all(|_| true)
/// ```
#[test]
fn harness_animated_matrix_is_shown_as_the_animation_goes() {
    let source = Panned {
        changed: ChangeNotifier::new(),
        matrix: Rc::new(Cell::new(Matrix4::translation(60.0, 0.0, 0.0))),
        held: Rc::new(Cell::new(false)),
    };
    let mut run = button_in(RenderAnimatedMatrix::new(Rc::new(source.clone())));
    let step = |run: &mut FrameRun, matrix: Matrix4, held: bool| {
        source.matrix.set(matrix);
        source.held.set(held);
        source.changed.notify_listeners();
        let painted = pump(run);
        let [at] = run.draw_list().rects_of(Color::RED)[..] else {
            panic!("the button under {matrix:?}");
        };
        (painted, at.min_x(), layer_motions(run))
    };
    let pan = |x: f64| Matrix4::translation(x, 0.0, 0.0);

    assert_eq!(layer_motions(&run), [], "at rest it is an offset");
    let (_, x, motions) = step(&mut run, pan(60.0), true);
    assert_eq!((x, &motions[..]), (60.0, &[TransformMotion::Moving][..]));
    let (patched, x, motions) = step(&mut run, pan(75.0), true);
    assert_eq!((x, &motions[..]), (75.0, &[TransformMotion::Moving][..]));
    assert!(patched <= PATCH_REPAINTS, "a step paints {patched}");
    assert!(run.hit(80.0, 20.0).contains(&run.id("button")));
    assert!(!run.hit(70.0, 20.0).contains(&run.id("button")));

    let (_, x, motions) = step(&mut run, pan(f64::NAN), false);
    assert_eq!(
        (x, &motions[..]),
        (75.0, &[][..]),
        "the last usable matrix, at rest again"
    );
}

/// The matrix is taken about the alignment in the size of the child, and another alignment moves
/// what is shown.
///
/// Red-check: take the matrix about the top left whatever is asked.
/// ```diff
/// src/proxy/animated_matrix.rs
/// -                .map_or(Offset::ZERO, |alignment| alignment.along_size(shown.size));
/// +                .map_or(Offset::ZERO, |_| Offset::ZERO);
/// ```
///
/// Red-check: mark nothing for another alignment.
/// ```diff
/// src/proxy/animated_matrix.rs
/// -        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
/// +        RenderUpdateImpact::NONE
/// ```
#[test]
fn harness_animated_matrix_pivots_about_its_alignment() {
    let twice: Rc<dyn Animation<Matrix4>> =
        Rc::new(ConstantAnimation::new(Matrix4::scaling(2.0, 2.0, 1.0)));
    let about = |alignment: Alignment| {
        RenderAnimatedMatrix::new(Rc::clone(&twice)).with_alignment(alignment)
    };
    let mut run = mounted(
        box_node(Mounted::new(about(Alignment::CENTER)))
            .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height))),
    );
    let shown = |run: &FrameRun| run.draw_list().rects_of(Color::RED);
    assert_eq!(shown(&run), [Rect::from_xywh(-20.0, -20.0, 80.0, 80.0)]);

    let _ = updated(&mut run, about(Alignment::BOTTOM_RIGHT));
    run.pump();
    assert_eq!(shown(&run), [Rect::from_xywh(-40.0, -40.0, 80.0, 80.0)]);
}
