//! `SceneVersion::native_views`: where a frame shows each native view of its window (ADR-0577
//! §4), and the damage a view makes.

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Matrix4, Offset, RRect, Rect};
use flui_foundation::{IdMint, NativeViewId, PopupId, RenderId};
use flui_layer::{
    BoundaryContent, Chunk, ClipEdges, ClipRRectLayer, ClipRectLayer, ColorFilterLayer,
    ContentBuilder, CubicBezier, CubicBezierTrack, DamageRegion, DrawnView, EffectLayer, GridStep,
    MotionTrack, OffsetLayer, OpacityLayer, Placement, PopupLayer, SceneNodeId, SceneOp,
    SceneOwner, SceneWriter, ShownViews, SurfaceKey, TrackTime, TransformLayer, TransformMotion,
    TransformTrack,
};
use flui_painting::Canvas;
use flui_painting::paint::Clip;

const SURFACE: SurfaceKey = SurfaceKey::new((800, 600), flui_foundation::SurfaceGeneration::ZERO);
/// The box every view here is drawn in.
const BOX: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 100.0, 50.0);

fn ids<const N: usize>() -> [NativeViewId; N] {
    let mint = IdMint::new();
    std::array::from_fn(|_| mint.next().expect("a fresh mint issues"))
}

fn draw(writer: &mut SceneWriter<'_>, content: &mut ContentBuilder, view: NativeViewId) {
    let mut canvas = Canvas::new();
    canvas.draw_native_view(view, BOX);
    let version = writer.next_content_version().expect("a version");
    let owner = RenderId::new(usize::try_from(view.get()).expect("a small id"));
    content.chunk(Arc::new(Chunk::new(owner, 0, version, canvas.finish())));
}

/// A root that draws `view` under `effects`.
fn under(view: NativeViewId, effects: &[EffectLayer]) -> SceneOwner {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut content = BoundaryContent::builder();
    for (ordinal, effect) in (0_u32..).zip(effects) {
        content.push_effect(effect.clone(), RenderId::new(77), ordinal);
    }
    draw(&mut writer, &mut content, view);
    let content = Arc::new(content.finish());
    writer.push(SceneOp::Publish {
        node: root,
        content,
    });
    owner.apply(SURFACE).expect("the scene applies");
    owner
}

/// A node for each of `views`, in that order under the root.
fn nodes(views: &[NativeViewId]) -> (SceneOwner, Vec<SceneNodeId>) {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    // Minted in the order opposite to the paint's.
    let mut nodes: Vec<_> = views.iter().map(|_| writer.mint_node()).collect();
    nodes.reverse();
    let mut top = BoundaryContent::builder();
    for (&node, &view) in nodes.iter().zip(views) {
        let mut content = BoundaryContent::builder();
        draw(&mut writer, &mut content, view);
        let content = Arc::new(content.finish());
        writer.push(SceneOp::Publish { node, content });
        top.slot(node);
    }
    let content = Arc::new(top.finish());
    writer.push(SceneOp::Publish {
        node: root,
        content,
    });
    owner.apply(SURFACE).expect("the scene applies");
    (owner, nodes)
}

fn shown(owner: &SceneOwner, at: TrackTime) -> Vec<DrawnView> {
    let mut out = ShownViews::default();
    owner.current().native_views(at, &mut out);
    out.views().to_vec()
}

fn only(owner: &SceneOwner, at: TrackTime) -> DrawnView {
    let [view] = shown(owner, at)[..] else {
        panic!("one view: {:?}", shown(owner, at));
    };
    view
}

/// The view's box goes through every offset and transform above it, and is cut by the rect of each
/// clip: a rounded one is the hole's to round.
#[test]
fn a_view_is_shown_where_its_chain_puts_it() {
    let [view] = ids();
    let owner = under(
        view,
        &[
            EffectLayer::from(ClipRectLayer::new(
                Rect::from_ltrb(0.0, 0.0, 200.0, 65.0),
                Clip::HardEdge,
            )),
            EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(2.0, 2.0, 1.0))),
            EffectLayer::from(OffsetLayer::new(Offset::new(10.0, 20.0))),
            EffectLayer::from(ClipRRectLayer::new(
                RRect::from_rect_circular(Rect::from_ltrb(5.0, 0.0, 500.0, 500.0), 8.0),
                Clip::AntiAlias,
            )),
            EffectLayer::from(OpacityLayer::new(0.5)),
        ],
    );
    let shown = only(&owner, TrackTime::REST);
    assert_eq!((shown.view, shown.dst), (view, BOX));
    assert_eq!(shown.transform.transform_point(0.0, 0.0), (20.0, 40.0));
    assert_eq!(shown.transform.transform_point(100.0, 50.0), (220.0, 140.0));
    assert_eq!(shown.visible, Rect::from_ltrb(30.0, 40.0, 200.0, 65.0));
}

/// Nothing of a view its clips leave out is shown, nor of one in a node no slot reaches.
#[test]
fn a_view_out_of_sight_is_not_shown() {
    let [view, other] = ids();
    let away = ClipRectLayer::new(Rect::from_ltrb(300.0, 0.0, 400.0, 50.0), Clip::HardEdge);
    let owner = under(view, &[EffectLayer::from(away)]);
    assert_eq!(shown(&owner, TrackTime::REST), []);
    assert!(
        owner.current().holds_native_views(),
        "it is in the scene all the same"
    );

    let (mut owner, nodes) = nodes(&[view, other]);
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut top = BoundaryContent::builder();
    top.slot(nodes[1]);
    let content = Arc::new(top.finish());
    writer.push(SceneOp::Publish {
        node: root,
        content,
    });
    owner.apply(SURFACE).expect("one slot less");
    assert_eq!(only(&owner, TrackTime::REST).view, other);
}

/// A layer that changes the pixels under it, or draws them elsewhere, has no view of a system.
#[test]
fn a_view_is_not_shown_where_its_pixels_would_be_changed() {
    let [view] = ids();
    let popup: PopupId = IdMint::new().next().expect("a fresh mint issues");
    let identity = EffectLayer::from(ColorFilterLayer::identity());
    let mut leaning = Matrix4::IDENTITY;
    leaning.m[3] = 0.001;
    for (name, effect) in [
        (
            "a perspective",
            EffectLayer::from(TransformLayer::at_rest(leaning)),
        ),
        ("a filter", identity),
        ("a popup", EffectLayer::from(PopupLayer::new(popup, BOX))),
    ] {
        let owner = under(view, &[effect]);
        assert_eq!(shown(&owner, TrackTime::REST), [], "under {name}");
    }
}

/// Views come in the order they are painted, whatever nodes hold them, and one drawn twice is shown
/// where it is painted last.
#[test]
fn views_come_back_to_front() {
    let [first, second, third] = ids();
    let (mut owner, nodes) = nodes(&[first, second, third, first]);
    let mut writer = owner.writer();
    writer.push(SceneOp::Place {
        node: nodes[3],
        placement: Placement::try_new(Offset::new(30.0, 0.0)).expect("a finite offset"),
    });
    owner.apply(SURFACE).expect("a move");
    let shown = shown(&owner, TrackTime::REST);
    let order: Vec<_> = shown.iter().map(|shown| shown.view).collect();
    assert_eq!(order, [second, third, first]);
    assert_eq!(shown[2].visible, Rect::from_xywh(30.0, 0.0, 100.0, 50.0));
}

/// A track moves the view in time with no new version: the frame's own time says where it is.
#[test]
fn a_view_is_shown_where_its_track_has_it() {
    let [view] = ids();
    let start = TrackTime::from_nanos(1_000_000_000);
    let across = |to: f64| -> MotionTrack {
        CubicBezierTrack::try_new(
            CubicBezier::LINEAR,
            start,
            Duration::from_millis(100),
            0.0,
            to,
        )
        .expect("a curve track")
        .into()
    };
    let slide = TransformTrack::translation(across(100.0), across(0.0));
    let slide = TransformLayer::tracked(Matrix4::IDENTITY, slide);
    let owner = under(view, &[EffectLayer::from(slide)]);
    let left = |at| only(&owner, at).visible.left();
    assert_eq!(left(start), 0.0);
    let half = left(TrackTime::from_nanos(1_050_000_000));
    assert!((half - 50.0).abs() < 1e-6, "{half}");
    assert_eq!(left(TrackTime::REST), 100.0);
}

/// A view that moves damages where it was and where it is; one that stands damages nothing.
#[test]
fn a_view_that_moves_damages_both_places() {
    let views = ids::<2>();
    let (mut owner, nodes) = nodes(&views);
    let mut writer = owner.writer();
    let placement = Placement::try_new(Offset::new(400.0, 300.0)).expect("a finite offset");
    let node = nodes[0];
    writer.push(SceneOp::Place { node, placement });
    owner.apply(SURFACE).expect("a move");
    let DamageRegion::Region(region) = owner.patch_damage() else {
        panic!("a region, not {:?}", owner.patch_damage());
    };
    assert_eq!(region.rects().len(), 2, "{region:?}");

    let mut writer = owner.writer();
    writer.push(SceneOp::Place { node, placement });
    owner.apply(SURFACE).expect("nothing moves");
    assert_eq!(owner.patch_damage(), DamageRegion::Unchanged);
}

/// The effects over a shown view are told from the rest: a layer that draws aside records the two
/// apart by it.
#[test]
fn the_layers_over_a_view_are_told() {
    let [view] = ids();
    let fade = EffectLayer::from(OpacityLayer::new(0.5));
    let clip = |left| {
        let rect = Rect::from_ltrb(left, 0.0, left + 100.0, 50.0);
        EffectLayer::from(ClipRectLayer::new(rect, Clip::HardEdge))
    };
    for (left, is_shown) in [(0.0, true), (300.0, false)] {
        let owner = under(view, &[clip(left), fade.clone()]);
        let mut shown = ShownViews::default();
        owner.current().native_views(TrackTime::REST, &mut shown);
        let root = owner.current().root();
        let over = |entry: u32| {
            let entry = flui_layer::EntryIndex::try_from(entry as usize).expect("a small index");
            shown.is_over_a_view(flui_layer::EntryAddress { node: root, entry })
        };
        assert_eq!([over(0), over(1), over(2)], [is_shown, is_shown, false]);
        shown.retain(|_, _| false);
        assert_eq!(shown.views(), []);
        assert!(!shown.is_over_a_view(flui_layer::EntryAddress {
            node: root,
            entry: flui_layer::EntryIndex::try_from(0).expect("a small index"),
        }));
    }
}

/// The way to a view names each map with the motion its driver states, and each clip where it
/// stands among them: what tells the pixels it is drawn on. A map a track moves is moving while it
/// does.
#[test]
fn the_way_to_a_view_is_told_with_its_motions() {
    let [view] = ids();
    let start = TrackTime::from_nanos(1_000_000_000);
    let flight = Duration::from_millis(100);
    let across = |from, to| -> MotionTrack {
        CubicBezierTrack::try_new(CubicBezier::LINEAR, start, flight, from, to)
            .expect("a curve track")
            .into()
    };
    let by = |x| Matrix4::translation(x, 0.0, 0.0);
    let slide = TransformTrack::translation(across(4.0, 8.0), across(0.0, 0.0));
    let clip = Rect::from_ltrb(0.0, 0.0, 50.0, 50.0);
    let owner = under(
        view,
        &[
            EffectLayer::from(TransformLayer::moving(by(1.0))),
            EffectLayer::from(ClipRectLayer::new(clip, Clip::HardEdge)),
            EffectLayer::from(OffsetLayer::new(Offset::new(2.0, 0.0))),
            EffectLayer::from(TransformLayer::tracked(Matrix4::IDENTITY, slide)),
        ],
    );
    let way = |at| {
        let mut shown = ShownViews::default();
        owner.current().native_views(at, &mut shown);
        // Past the root's own place, which is the surface's.
        shown.steps(&shown.views()[0])[1..].to_vec()
    };
    for (at, slid, motion) in [
        (start, 4.0, TransformMotion::Moving),
        (TrackTime::REST, 8.0, TransformMotion::AtRest),
    ] {
        let wanted = [
            GridStep::Map(by(1.0), TransformMotion::Moving),
            GridStep::Clip(clip, ClipEdges::Fitted),
            GridStep::Map(by(2.0), TransformMotion::AtRest),
            GridStep::Map(by(slid), motion),
        ];
        assert_eq!(way(at), wanted);
    }
}
