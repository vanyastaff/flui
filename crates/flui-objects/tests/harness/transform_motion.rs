//! Rows of the motion a transform states (ADR-0425 §2): `RenderAnimatedTransform` reads it from
//! its animation's `is_animating()` with the value, and `RenderTransform` and `RenderContainer`
//! carry a moving translation as a layer. Each row reads the motion where the engine does, on
//! the frame's `TransformLayer`, and where a coordinate query does, on the node's
//! `paint_effects`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, ConstantAnimation, Curve, CurvedAnimation, DrivenController,
    ProxyAnimation, Vsync,
};
use flui_foundation::geometry::{Matrix4, Rect, Size};
use flui_layer::{Layer, TrackTime};
use flui_objects::{
    RenderAlign, RenderAnimatedTransform, RenderColoredBox, RenderContainer, RenderFlex,
    RenderRepaintBoundary, RenderTransform, TransformMotion,
};
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{
    FrameRun, RenderReads, RenderTester, box_node, update_render_object,
};
use flui_rendering::traits::{Motion, RenderBox};
use flui_rendering::{RenderObject, RenderUpdateImpact};

/// Nodes a composited-layer update repaints in these shapes: the root row,
/// which re-records around the boundary's patched capture. A repaint of the
/// boundary's subtree paints the boundary, the transform and the child too.
const PATCH_REPAINTS: u64 = 1;

/// The child every row transforms: a red box of 40 × 40.
const CHILD: Size = Size::new(40.0, 40.0);

/// A controller on a clock of its own, driven by `tick_at`, and its owner.
fn controller(value: f64) -> (DrivenController, AnimationController) {
    let owner =
        AnimationController::builder(Duration::from_millis(100)).build_on(Some(&Vsync::new()));
    let handle = owner.controller().clone();
    handle.set_value(value).expect("no build is running");
    (owner, handle)
}

/// `node` under a repaint boundary under a row, so a layer update patches the
/// boundary's capture.
fn mounted(node: flui_rendering::testing::TreeNode) -> FrameRun {
    RenderTester::mount(
        box_node(RenderFlex::row())
            .child(box_node(Mounted::new(RenderRepaintBoundary)).child(node.label("transform"))),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame()
}

/// The motion of each `TransformLayer` the last frame built, in pre-order.
fn layer_motions(run: &FrameRun) -> Vec<Motion> {
    run.layer_tree().map_or_default(|tree| {
        tree.iter()
            .filter_map(|(_, node)| match node.layer() {
                Layer::Transform(layer) => Some(layer.motion()),
                _ => None,
            })
            .collect::<Vec<Motion>>()
    })
}

/// The motion `paint_effects` reports for the one `RenderAnimatedTransform`, `None` when it
/// reports no transform.
fn animated_effect(run: &FrameRun) -> Option<Motion> {
    let reads = run.read_all::<RenderAnimatedTransform, Option<Motion>>(|node| {
        RenderBox::paint_effects(node, CHILD)
            .transform
            .map(|transform| transform.motion())
    });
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
pub(super) fn harness_animated_transform_states_its_motion() {
    let (_owner, c) = controller(0.5);
    let proxy = ProxyAnimation::new(Rc::new(c.clone()) as Rc<dyn Animation<f64>>);
    let mut run = mounted(
        box_node(RenderAnimatedTransform::new(TransformMotion::Scale {
            scale: proxy.clone(),
        }))
        .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height))),
    );
    assert_eq!(
        layer_motions(&run),
        [Motion::AtRest],
        "a held scale is at rest"
    );

    // The start of a run changes the motion alone: the layer is patched.
    c.forward().expect("no build is running");
    let flipped = pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [Motion::Moving],
        "a running scale is moving"
    );
    assert_eq!(animated_effect(&run), Some(Motion::Moving));
    assert!(
        flipped <= PATCH_REPAINTS,
        "a flip of the motion alone patches the layer: {flipped} painted"
    );

    c.tick_at(Duration::from_millis(16));
    pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [Motion::Moving],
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
    assert_eq!(layer_motions(&run), [Motion::Moving]);
    c.tick_at(Duration::from_millis(200));
    pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [Motion::AtRest],
        "a completed run is at rest"
    );

    // `stop()` ends the run where it stands: the motion alone flips back.
    c.forward().expect("no build is running");
    pump(&mut run);
    assert_eq!(layer_motions(&run), [Motion::Moving]);
    c.stop().expect("no build is running");
    let stopped = pump(&mut run);
    assert_eq!(
        layer_motions(&run),
        [Motion::AtRest],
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
        [Motion::AtRest],
        "set_value ends the run"
    );

    // A swap to a parent at rest is read anew.
    c.forward().expect("no build is running");
    pump(&mut run);
    assert_eq!(animated_effect(&run), Some(Motion::Moving));
    proxy.set_parent(Rc::new(ConstantAnimation::new(0.5)));
    pump(&mut run);
    assert_eq!(layer_motions(&run), [Motion::AtRest], "a parent at rest");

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
    assert_eq!(layer_motions(&run), [Motion::Moving]);
    c.tick_at(Duration::from_millis(200));
    pump(&mut run);
    assert!(!c.is_animating());
    assert!(c.value() >= 1.0, "the run ended on the curve's NaN");
    assert_eq!(
        animated_effect(&run),
        Some(Motion::AtRest),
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
        box_node(RenderAnimatedTransform::new(TransformMotion::Scale {
            scale: ProxyAnimation::new(Rc::new(c.clone()) as Rc<dyn Animation<f64>>),
        }))
        .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height))),
    );
    c.forward().expect("no build is running");
    pump(&mut run);
    assert_eq!(layer_motions(&run), [Motion::Moving]);

    owner.dispose();
    assert!(!c.is_animating(), "a disposed source answers at rest");
    assert!(!run.pump().painted, "a disposal marks nothing");
    assert_eq!(
        animated_effect(&run),
        Some(Motion::Moving),
        "a disposal leaves the sample"
    );

    let transform = run
        .only::<RenderAnimatedTransform>()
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
        Some(Motion::AtRest),
        "the attach reads the disposed source at rest"
    );
}

/// What a transform or container under test reports, read off the frame.
#[derive(Debug, PartialEq)]
struct Reported {
    /// Where the red child stands in the window.
    child: Vec<Rect>,
    /// The motion of each transform layer the frame built.
    layers: Vec<Motion>,
}

fn reported(run: &FrameRun) -> Reported {
    Reported {
        child: run.draw_list().rects_of(Color::RED),
        layers: layer_motions(run),
    }
}

/// For `RenderTransform` and `RenderContainer`, `paint`, `paint_effects` and
/// the setters agree on a translation at rest (a child offset, no layer) and
/// moving (a layer): the child stands at the same place either way, the
/// motion's setter alone marks a paint at the crossing, a matrix change while
/// moving patches the layer, and a scale owns its layer on both sides.
pub(super) fn harness_a_moving_translation_owns_a_layer() {
    type SetMotion = fn(&mut FrameRun, Motion) -> RenderUpdateImpact;
    type SetMatrix = fn(&mut FrameRun, Matrix4) -> RenderUpdateImpact;
    type Effect = fn(&FrameRun) -> Option<Motion>;

    fn transform_motion(run: &mut FrameRun, motion: Motion) -> RenderUpdateImpact {
        let impact = Cell::new(RenderUpdateImpact::NONE);
        let id = run.only::<RenderTransform>().expect("one transform").render;
        update_render_object::<RenderTransform>(run.owner_mut(), id, |node| {
            impact.set(node.set_motion(motion));
            impact.get()
        });
        impact.get()
    }
    fn transform_matrix(run: &mut FrameRun, matrix: Matrix4) -> RenderUpdateImpact {
        let impact = Cell::new(RenderUpdateImpact::NONE);
        let id = run.only::<RenderTransform>().expect("one transform").render;
        update_render_object::<RenderTransform>(run.owner_mut(), id, |node| {
            impact.set(node.set_transform(matrix));
            impact.get()
        });
        impact.get()
    }
    fn transform_effect(run: &FrameRun) -> Option<Motion> {
        run.read_all::<RenderTransform, Option<Motion>>(|node| {
            RenderBox::paint_effects(node, CHILD)
                .transform
                .map(|transform| transform.motion())
        })[0]
            .1
    }
    fn container_motion(run: &mut FrameRun, motion: Motion) -> RenderUpdateImpact {
        let impact = Cell::new(RenderUpdateImpact::NONE);
        let id = run
            .only::<Mounted<RenderContainer>>()
            .expect("one container")
            .render;
        update_render_object::<Mounted<RenderContainer>>(run.owner_mut(), id, |node| {
            let next = node.configuration().clone().with_transform_motion(motion);
            impact.set(node.update(&mut { next }));
            impact.get()
        });
        impact.get()
    }
    fn container_matrix(run: &mut FrameRun, matrix: Matrix4) -> RenderUpdateImpact {
        let impact = Cell::new(RenderUpdateImpact::NONE);
        let id = run
            .only::<Mounted<RenderContainer>>()
            .expect("one container")
            .render;
        update_render_object::<Mounted<RenderContainer>>(run.owner_mut(), id, |node| {
            let next = node.configuration().clone().with_transform(matrix);
            impact.set(node.update(&mut { next }));
            impact.get()
        });
        impact.get()
    }
    fn container_effect(run: &FrameRun) -> Option<Motion> {
        run.read_all::<Mounted<RenderContainer>, Option<Motion>>(|node| {
            RenderObject::<BoxProtocol>::paint_effects(node, CHILD)
                .transform
                .map(|transform| transform.motion())
        })[0]
            .1
    }

    let translation = Matrix4::translation(10.0, 0.0, 0.0);
    let cases: [(
        &str,
        flui_rendering::testing::TreeNode,
        SetMotion,
        SetMatrix,
        Effect,
    ); 2] = [
        (
            "RenderTransform",
            box_node(RenderTransform::new(translation))
                .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height))),
            transform_motion,
            transform_matrix,
            transform_effect,
        ),
        (
            "RenderContainer",
            box_node(Mounted::new(
                RenderContainer::new().with_transform(translation),
            ))
            .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height))),
            container_motion,
            container_matrix,
            container_effect,
        ),
    ];
    for (name, node, set_motion, set_matrix, effect) in cases {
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
            set_motion(&mut run, Motion::Moving),
            RenderUpdateImpact::PAINT,
            "{name}: the motion alone crosses into a layer"
        );
        let crossing = pump(&mut run);
        let moving = reported(&run);
        assert_eq!(
            moving.layers,
            [Motion::Moving],
            "{name}: a moving translation is a layer"
        );
        assert_eq!(effect(&run), Some(Motion::Moving), "{name}");
        assert_eq!(
            moving.child, at_rest.child,
            "{name}: the statement moves no pixel"
        );
        assert_eq!(own_box(&run), moving.child[0], "{name}: moving");
        assert!(crossing > PATCH_REPAINTS, "{name}: the crossing repaints");

        assert_eq!(
            set_matrix(&mut run, Matrix4::translation(20.0, 0.0, 0.0)),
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
            set_motion(&mut run, Motion::AtRest),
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
        let _ = set_matrix(&mut run, Matrix4::scaling(0.5, 0.5, 1.0));
        pump(&mut run);
        assert_eq!(reported(&run).layers, [Motion::AtRest], "{name}");
        assert_eq!(
            set_motion(&mut run, Motion::Moving),
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE,
            "{name}: a scale keeps its layer"
        );
        let flipped = pump(&mut run);
        assert_eq!(reported(&run).layers, [Motion::Moving], "{name}");
        assert!(flipped <= PATCH_REPAINTS, "{name}: {flipped} painted");

        // The identity while moving is no layer, and a flip on it marks nothing.
        let _ = set_matrix(&mut run, Matrix4::IDENTITY);
        pump(&mut run);
        assert!(reported(&run).layers.is_empty(), "{name}");
        assert_eq!(
            set_motion(&mut run, Motion::AtRest),
            RenderUpdateImpact::NONE,
            "{name}: the identity has no layer to state"
        );
    }
}

/// A transform that states a track (ADR-0439 §2, §4) paints one layer that carries it, and a
/// hit test that names a time finds the child where the layer's sample at that time draws it,
/// to within half a pixel on each edge: mid-flight, at the start and at rest. A track that
/// replaces a moving one patches the layer and keeps the place the child is hit at. While the
/// track moves at the time asked about, the tree names no hit revision.
pub(super) fn harness_a_tracked_transform_is_hit_where_its_track_puts_it() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::PointerKind;
    use flui_interaction::pointer::HitTestResult;
    use flui_layer::{MotionTrack, Spring, SpringTrack, TrackTime, TransformTrack};
    use flui_rendering::pipeline::HitQuery;
    use flui_rendering::testing::Probe;

    fn set_track(run: &mut FrameRun, track: Option<TransformTrack>) -> RenderUpdateImpact {
        let impact = Cell::new(RenderUpdateImpact::NONE);
        let id = run.only::<RenderTransform>().expect("one transform").render;
        update_render_object::<RenderTransform>(run.owner_mut(), id, |node| {
            impact.set(node.set_track(track));
            impact.get()
        });
        impact.get()
    }
    /// The one transform layer of the last frame.
    fn layer(run: &FrameRun) -> flui_layer::TransformLayer {
        let layers: Vec<flui_layer::TransformLayer> = run.layer_tree().map_or_default(|tree| {
            tree.iter()
                .filter_map(|(_, node)| match node.layer() {
                    Layer::Transform(layer) => Some(layer.clone()),
                    _ => None,
                })
                .collect::<Vec<flui_layer::TransformLayer>>()
        });
        assert_eq!(layers.len(), 1, "one transform layer");
        layers[0].clone()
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

    let mut run = mounted(
        // The aligner is five buttons wide, so the button stays inside its ancestors' boxes
        // along the whole flight: a position outside a box never reaches its children.
        box_node(RenderTransform::new(Matrix4::IDENTITY)).child(
            box_node(Mounted::new(
                RenderAlign::new(Alignment::TOP_LEFT).with_width_factor(5.0),
            ))
            .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height)).label("button")),
        ),
    );
    assert!(layer_motions(&run).is_empty(), "the identity owns no layer");

    let start = TrackTime::from_nanos(2_000_000_000);
    let spring = Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring");
    let axis = |to: f64| {
        MotionTrack::from(SpringTrack::try_new(spring, start, 0.0, to, 0.25).expect("an axis"))
    };
    let track = TransformTrack::translation(axis(120.0), axis(0.0));
    let impact = set_track(&mut run, Some(track));
    assert_eq!(
        impact,
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS,
        "a first track brings the layer"
    );
    assert_eq!(set_track(&mut run, Some(track)), RenderUpdateImpact::NONE);
    pump(&mut run);
    let tracked = layer(&run);
    assert_eq!(tracked.track(), Some(&track));
    assert_eq!(tracked.motion(), Motion::Moving);
    // A hit revision promises nothing while the track moves at the time asked about: the same
    // revision answers differently a tick later (issue #3589).
    let mid = start.saturating_add(Duration::from_millis(60));
    assert_eq!(run.owner().hit_revision(mid), None, "mid-flight");
    assert!(
        run.owner().hit_revision(track.settles_at()).is_some(),
        "once the track settles"
    );

    for (at, name) in [
        (start, "at the start"),
        (mid, "mid-flight"),
        (track.settles_at(), "at rest"),
        (TrackTime::REST, "with no time named"),
    ] {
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
    let (drawn, _) = matrix.transform_point(0.0, 0.0);
    assert!(drawn > 41.0 && drawn < 79.0, "mid-flight at {drawn}");
    // A query that names no time reads the track at rest, where the button is not yet.
    let mut resting = HitTestResult::new();
    run.owner().hit_test(
        Offset::new(drawn + 20.0, 20.0),
        PointerKind::Touch,
        &mut resting,
    );
    let button = run.id("button");
    assert!(
        !resting.path().iter().any(|entry| entry.target == button),
        "the resting button stands at 120"
    );

    // Turned back mid-flight: the layer is patched, and at the switch the button is hit where
    // it was drawn under the track it replaces.
    let back = TransformTrack::translation(
        axis(120.0).try_retarget(mid, 0.0).expect("a retarget"),
        axis(0.0).try_retarget(mid, 0.0).expect("a retarget"),
    );
    assert_eq!(
        set_track(&mut run, Some(back)),
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    );
    assert!(
        pump(&mut run) <= PATCH_REPAINTS,
        "a retarget patches the layer"
    );
    assert_eq!(layer(&run).track(), Some(&back));
    assert!(hits(&run, drawn + 0.5, mid) && !hits(&run, drawn - 0.5, mid));
    assert!(
        hits(&run, 0.5, TrackTime::REST),
        "it comes back to rest at 0"
    );

    // Without a track the identity paints with no layer again.
    assert_eq!(
        set_track(&mut run, None),
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    );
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
/// Red-check: tell the corner of a small node by its own size, or leave the drawn track as it was
/// in `set_text_direction`.
/// ```diff
/// src/proxy/animated_transform.rs
/// -        let corner = centre.x.hypot(centre.y).max(OUTSIDE);
/// +        let corner = centre.x.hypot(centre.y).max(1e-3);
/// ```
/// ```diff
/// src/proxy/animated_transform.rs
///                  self.kind = Kind::Slide(direction);
///                  if self.drawn.is_some() {
/// -                    self.drawn = self.track_over(self.cell.size());
/// ```
pub(super) fn harness_an_animated_transforms_track_follows_its_node() {
    use flui_foundation::TextDirection;
    use flui_layer::{Spring, SpringTrack, TrackTime, TransformTrack};
    use flui_objects::{TranslationFraction, ValueTrack};

    fn moved(
        run: &mut FrameRun,
        change: impl Fn(&mut RenderAnimatedTransform) -> RenderUpdateImpact,
    ) -> TransformTrack {
        let id = run.only::<RenderAnimatedTransform>().expect("one").render;
        update_render_object::<RenderAnimatedTransform>(run.owner_mut(), id, change);
        run.read_all::<RenderAnimatedTransform, Option<TransformTrack>>(|node| {
            node.drawn_track().copied()
        })[0]
            .1
            .expect("a drawn track")
    }
    let start = TrackTime::from_nanos(2_000_000_000);
    let spring = Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring");
    let track = SpringTrack::try_new(spring, start, 0.0, 1.0, 1e-4)
        .expect("a track")
        .into();

    for motion in [
        TransformMotion::Scale {
            scale: ProxyAnimation::new(Rc::new(ConstantAnimation::new(1.0))),
        },
        TransformMotion::Rotation {
            turns: ProxyAnimation::new(Rc::new(ConstantAnimation::new(1.0))),
        },
    ] {
        let mut run = mounted(
            box_node(RenderAnimatedTransform::new(motion))
                .child(box_node(RenderColoredBox::red(0.0, 0.0))),
        );
        let drawn = moved(&mut run, |node| {
            node.set_track(Some(ValueTrack::Scalar(track)))
        });
        // Just before it settles a point ten pixels out is a tenth of a pixel from its rest.
        let rests = drawn.settles_at();
        let near = TrackTime::from_nanos(rests.as_nanos() - 1);
        let (x, y) = drawn.matrix_at(near).transform_point(10.0, 0.0);
        assert!((x - 10.0).hypot(y) < 0.11, "at ({x}, {y}) as it settles");
    }

    let mut run = mounted(
        box_node(RenderAnimatedTransform::new(TransformMotion::Slide {
            offset: ProxyAnimation::new(Rc::new(ConstantAnimation::new(TranslationFraction::ZERO))),
            text_direction: TextDirection::Ltr,
        }))
        .child(box_node(RenderColoredBox::red(CHILD.width, CHILD.height))),
    );
    let mid = start.saturating_add(Duration::from_millis(60));
    let across = |track: TransformTrack| track.matrix_at(mid).transform_point(0.0, 0.0).0;
    let ltr = across(moved(&mut run, |node| {
        node.set_track(Some(ValueTrack::Pair(track, track)))
    }));
    let rtl = across(moved(&mut run, |node| {
        node.set_text_direction(TextDirection::Rtl)
    }));
    assert!(ltr > 1.0, "on its way: {ltr}");
    assert_eq!(rtl, -ltr);
}
