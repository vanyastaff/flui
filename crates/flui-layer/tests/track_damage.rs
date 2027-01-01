//! What a scene's tracks change between two times (ADR-0530): the damage of a tick, held to
//! the patch between two scenes whose layers stand where the tracks have them, and the bounds
//! a version stores, which hold at every tick.

use std::sync::LazyLock;
use std::time::Duration;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Corners, Edges, Matrix4, Offset, Point, Rect, Size};
use flui_foundation::testing::goals::Goals;
use flui_foundation::testing::heap::HeapCounts;
use flui_layer::{
    BackdropFilterLayer, BackdropGroupKey, BlurTrack, BoundaryContent, ClipMotion, ClipRRectLayer,
    ClipRectLayer, ClipSuperellipseLayer, ClipTrack, ColorFilterLayer, ColorTrack, ContentExtent,
    CubicBezier, CubicBezierTrack, DamageRect, DamageRegion, EffectLayer, FollowerLayer,
    ImageFilterLayer, Layer, LayerLink, LeaderLayer, MotionTrack, OpacityLayer, RedrawScratch,
    Region, SceneNodeId, SceneOwner, SceneVersion, Spring, SpringTrack, SubtreeBounds, TrackSample,
    TrackTime, TransformLayer, TransformTrack,
};
use flui_painting::paint::{
    BlendMode, Clip, FilterLength, ImageFilter, ImageSampling, ImageTransform,
};

use crate::scene_damage::{
    Item, Model, Rng, SURFACE, chunk, covered, covering, effect, initial, place, publish, shown,
};

const START: TrackTime = TrackTime::from_nanos(5_000_000);

fn after(millis: u64) -> TrackTime {
    START.saturating_add(Duration::from_millis(millis))
}

/// A value on its way for a fifth of a second or so, on a curve or on a spring at one of the
/// dampings its closed form splits on, thrown at the start in half of the cases.
fn motion(rng: &mut Rng, from: f64, to: f64) -> MotionTrack {
    let thrown = TrackSample {
        value: from,
        velocity: [0.0, 0.0, 900.0, -900.0][rng.below(4)] * (to - from).abs() / 200.0,
    };
    if rng.below(2) == 0 {
        let curve = [
            CubicBezier::LINEAR,
            CubicBezier::EASE_IN_OUT,
            CubicBezier::try_new(0.3, -0.8, 0.7, 1.9).expect("a curve that leaves its ends"),
        ][rng.below(3)];
        let duration = Duration::from_millis(200);
        CubicBezierTrack::try_continuing_from(curve, START, duration, thrown, to)
            .expect("a curve track")
            .into()
    } else {
        let spring = Spring::try_with_damping_ratio(1.0, 900.0, [0.3, 1.0, 2.0][rng.below(3)])
            .expect("a spring");
        SpringTrack::try_released(spring, START, thrown, to, 0.5)
            .expect("a spring track")
            .into()
    }
}

pub(crate) fn slide(rng: &mut Rng, base: Matrix4) -> TransformLayer {
    let (across, down) = (rng.coord(300) - 150.0, rng.coord(300) - 150.0);
    let track = TransformTrack::translation(motion(rng, across, 0.0), motion(rng, 0.0, down));
    TransformLayer::tracked(base, track)
}

/// A scale to its size, to nothing, or from beyond it, about a point of the window.
fn grow(rng: &mut Rng, base: Matrix4) -> TransformLayer {
    let (from, to) = [(0.0, 1.0), (0.5, 1.5), (2.0, 0.5), (1.0, 0.0)][rng.below(4)];
    let about = Point::new(rng.coord(600), rng.coord(400));
    TransformLayer::tracked(base, TransformTrack::scale(motion(rng, from, to), about))
}

/// No group, or the one group of the panes that share a backdrop.
fn shared_backdrop(rng: &mut Rng) -> Option<BackdropGroupKey> {
    static SHARED: LazyLock<BackdropGroupKey> = LazyLock::new(BackdropGroupKey::new);
    (rng.below(2) == 0).then(|| SHARED.clone())
}

/// Every kind of step a chain has, a third of them on a track.
fn moving_effect(rng: &mut Rng) -> EffectLayer {
    let turn = Matrix4::translation(200.0, 100.0, 0.0) * Matrix4::rotation_z(0.3);
    match rng.below(20) {
        0 | 1 => EffectLayer::from(slide(rng, Matrix4::IDENTITY)),
        2 => EffectLayer::from(slide(rng, turn)),
        3 => EffectLayer::from(OpacityLayer::tracked(motion(rng, 0.0, 1.0), Offset::ZERO)),
        4 => EffectLayer::from(TransformLayer::at_rest(turn)),
        5 => EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
            3.0,
        )))),
        6 => {
            // Shown at half its size about a point of its own, which moves with it.
            let shrink = ImageTransform::try_new(2.0, 0.0, 0.0, 2.0, 40.0, 0.0)
                .expect("a scale has an inverse");
            EffectLayer::from(ImageFilterLayer::new(ImageFilter::Transform {
                transform: shrink,
                sampling: ImageSampling::Linear,
            }))
        }
        7 => EffectLayer::from(grow(rng, Matrix4::IDENTITY)),
        8 => EffectLayer::from(grow(rng, turn)),
        9 => {
            let about = Point::new(rng.coord(600), rng.coord(400));
            let track = TransformTrack::rotation(motion(rng, 0.0, 0.4), about);
            EffectLayer::from(TransformLayer::tracked(turn, track))
        }
        10 => {
            let (from, to) = [(0.0, 6.0), (4.0, 0.0), (2.0, 5.0)][rng.below(3)];
            let blur = BlurTrack::new(motion(rng, from, to));
            EffectLayer::from(ImageFilterLayer::new(blur))
        }
        11 => {
            let (from, to) = [(0.0, 6.0), (4.0, 0.0)][rng.below(2)];
            let blur = BlurTrack::new(motion(rng, from, to));
            let glass = Rect::from_xywh(rng.coord(600), rng.coord(400), 90.0, 50.0);
            let glass = BackdropFilterLayer::new(blur, BlendMode::SrcOver, glass);
            EffectLayer::from(glass.with_group(shared_backdrop(rng)))
        }
        12 => {
            let blur = ImageFilter::blur(FilterLength::new(2.0));
            let glass = Rect::from_xywh(rng.coord(600), rng.coord(400), 60.0, 70.0);
            let glass = BackdropFilterLayer::new(blur, BlendMode::SrcOver, glass);
            EffectLayer::from(glass.with_group(shared_backdrop(rng)))
        }
        kind @ (13 | 14) => {
            let card = Rect::from_xywh(rng.coord(500), rng.coord(300), 160.0, 120.0);
            let side = [(); 4].map(|()| motion(rng, 0.0, 70.0));
            let [top, right, bottom, left] = side;
            let [tl, tr, br, bl] = [(); 4].map(|()| motion(rng, 0.0, 70.0));
            let radii = Corners::new(tl, tr, br, bl);
            let sides = Edges::new(top, right, bottom, left);
            let corners = ClipTrack::new(card, ClipMotion::new(sides, radii));
            if kind == 13 {
                EffectLayer::from(ClipRRectLayer::new(corners, Clip::AntiAlias))
            } else {
                EffectLayer::from(ClipSuperellipseLayer::new(corners, Clip::AntiAlias))
            }
        }
        _ => effect(rng),
    }
}

/// `items` with every track taken out where it stands at `at`, and no leader or follower: the
/// renderer resolves a follower against the scene at rest, which such a scene is not. Corners stand
/// at rest at every time: a patch damages all that a clip of another shape holds, a tick its
/// corners alone (`corners_damage_their_boxes_alone`).
fn standing(items: &[Item], at: TrackTime) -> Vec<Item> {
    let mut out = Vec::new();
    for item in items {
        let Item::Effect {
            owner,
            layer,
            clip,
            items,
        } = item
        else {
            out.push(item.clone());
            continue;
        };
        let layer = match layer.as_layer() {
            Layer::Leader(_) | Layer::Follower(_) => continue,
            Layer::Transform(moving) if moving.track().is_some() => {
                EffectLayer::from(TransformLayer::moving(moving.sample(at).0))
            }
            Layer::Opacity(fading) if fading.track().is_some() => {
                EffectLayer::from(OpacityLayer::new(fading.composite_at(at).alpha()))
            }
            Layer::ImageFilter(blurring) if blurring.track().is_some() => {
                EffectLayer::from(ImageFilterLayer::new(blurring.filter_at(at).into_owned()))
            }
            Layer::BackdropFilter(glass) if glass.track().is_some() => {
                let (blur, mode) = (glass.filter_at(at).into_owned(), glass.blend_mode());
                let still = BackdropFilterLayer::new(blur, mode, glass.bounds());
                EffectLayer::from(still.with_group(glass.group().cloned()))
            }
            Layer::ClipRRect(clip) if clip.track().is_some() => {
                EffectLayer::from(ClipRRectLayer::anti_alias(clip.clip_rrect()))
            }
            Layer::ClipSuperellipse(clip) if clip.track().is_some() => {
                EffectLayer::from(ClipSuperellipseLayer::anti_alias(clip.clip_superellipse()))
            }
            _ => layer.clone(),
        };
        out.push(Item::Effect {
            owner: *owner,
            layer,
            clip: *clip,
            items: standing(items, at),
        });
    }
    out
}

/// Publishes `model`'s nodes with what `shown` makes of their items, in one patch.
fn show(owner: &mut SceneOwner, model: &mut Model, shown: impl Fn(&[Item]) -> Vec<Item>) {
    let items: Vec<Vec<Item>> = model.items.iter().map(|items| shown(items)).collect();
    let kept = std::mem::replace(&mut model.items, items);
    let mut writer = owner.writer();
    for node in 0..model.ids.len() {
        writer.push(publish(model.ids[node], model.content(node)));
    }
    model.items = kept;
    owner.apply(SURFACE).expect("the same tree applies");
}

fn bounds(version: &SceneVersion, node: SceneNodeId) -> ContentExtent {
    version
        .node(node)
        .expect("a live node")
        .subtree_bounds()
        .bounds
}

/// [`bounds`] with the pixels that the motions, the filters and the turns inside add on the
/// surface.
fn reached(version: &SceneVersion, node: SceneNodeId) -> ContentExtent {
    let SubtreeBounds { kernel, turned, .. } =
        (version.node(node)).expect("a live node").subtree_bounds();
    match bounds(version, node) {
        ContentExtent::Finite(rect) if !rect.is_empty() => {
            ContentExtent::Finite(rect.expand(kernel + turned))
        }
        drawn => drawn,
    }
}

/// Whether what `whole` bounds holds what `part` does, to a rounding.
fn holds(whole: ContentExtent, part: ContentExtent) -> bool {
    match (whole, part) {
        (ContentExtent::Unbounded, _) => true,
        (ContentExtent::Finite(_), ContentExtent::Unbounded) => false,
        (ContentExtent::Finite(whole), ContentExtent::Finite(part)) => {
            part.width() <= 0.0 || whole.expand(1e-6).contains_rect(&part)
        }
    }
}

/// Random trees with tracks under and over every kind of step: between two times a tick
/// damages at least what the patch does between two scenes that stand as the tracks have them
/// then, and mostly nothing more; and what each boundary draws in either scene lies in the
/// bound the tracked one stores for it.
///
/// Red-check: read `before` in `track_damage` at the second time too, and where a layer left is not
/// damaged.
/// ```diff
/// src/scene/footprint.rs
/// -    let (before, after) = (geometry.at(from), geometry.at(to));
/// +    let (before, after) = (geometry.at(to), geometry.at(to));
/// ```
///
/// Red-check: leave out the closures of `before`, and a filter that moved off its content is cut.
/// ```diff
/// src/scene/footprint.rs
/// -        &[(before, version), (after, version)],
/// +        &[(after, version)],
/// ```
///
/// Red-check: store `Moment::At(REST)`, and the bounds hold the last place alone.
/// ```diff
/// src/scene/geometry/scope.rs
/// -        layer_links(layer, None, None, Moment::Any, &mut links);
/// +        layer_links(layer, None, None, Moment::At(crate::track::TrackTime::REST), &mut links);
/// ```
#[test]
fn a_tick_damages_what_its_tracks_changed() {
    let goals = Goals::new();
    let partial = goals.must_times(500, "a tick repaints a part");
    let exact = goals.must_times(1_500, "a tick damages what the patch does");
    let bounded = goals.must_times(3_000, "a boundary has a bound");
    let mut scratch = RedrawScratch::default();
    for case in 0..3_000_u64 {
        let seed = 0x9E37_79B9_7F4A_7C15 ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut rng = Rng(seed);
        let mut owner = SceneOwner::new();
        let mut model = Model::of(moving_effect, 6);
        initial(&mut rng, &mut owner, &mut model);
        // The tree with its tracks, less its leader and follower.
        for items in &mut model.items {
            items.retain(|item| {
                !matches!(item, Item::Effect { layer, .. }
                    if matches!(layer.as_layer(), Layer::Leader(_) | Layer::Follower(_)))
            });
        }
        show(&mut owner, &mut model, <[Item]>::to_vec);
        let tracked = owner.current().clone();
        let from = after(rng.next() % 260);
        let to = from.saturating_add(Duration::from_millis([8, 16, 120][rng.below(3)]));

        show(&mut owner, &mut model, |items| standing(items, from));
        let stood = owner.current().clone();
        show(&mut owner, &mut model, |items| standing(items, to));
        let case = format!("case {case} (seed {seed:#x})");
        for &node in &model.ids {
            let stored = reached(&tracked, node);
            bounded.reach_if(matches!(stored, ContentExtent::Finite(_)));
            for (scene, at) in [(&stood, from), (owner.current(), to)] {
                let drawn = reached(scene, node);
                assert!(
                    holds(stored, drawn),
                    "{case}: {node:?} at {at:?} draws {drawn:?}, past {stored:?}"
                );
            }
        }

        let tick = tracked.track_damage(from, to, SURFACE.size, &mut scratch);
        match (owner.patch_damage(), tick) {
            (patch, tick) if patch == tick => exact.reach(),
            (_, DamageRegion::Full(_)) | (DamageRegion::Unchanged, _) => {}
            // Past the most rects a region has, the closest two are joined, which two regions
            // need not do alike.
            (DamageRegion::Region(patch), _) if patch.rects().len() == Region::MAX => {}
            (DamageRegion::Region(patch), DamageRegion::Region(tick)) => {
                for &rect in patch.rects() {
                    assert!(covered(tick.rects(), rect), "{case}: {rect:?} of {tick:?}");
                }
            }
            (patch, tick) => panic!("{case}: {tick:?} in place of {patch:?}"),
        }
        partial.reach_if(matches!(tick, DamageRegion::Region(_)));
    }
}

fn linear(from: f64, to: f64) -> MotionTrack {
    CubicBezierTrack::try_new(
        CubicBezier::LINEAR,
        START,
        Duration::from_millis(100),
        from,
        to,
    )
    .expect("a curve track")
    .into()
}

/// A card whose sides lie a quarter of a pixel inside whole ones, so a rounding of the time a
/// tick is read at moves no edge over a pixel.
const CARD: Rect<f64> = Rect::from_ltrb(400.25, 300.25, 439.75, 339.75);

/// A slide from 200 pixels left of its place, in a tenth of a second.
fn from_the_left() -> EffectLayer {
    let track = TransformTrack::translation(linear(-200.0, 0.0), linear(0.0, 0.0));
    EffectLayer::from(TransformLayer::tracked(Matrix4::IDENTITY, track))
}

/// A scene of the root alone, `write` its content.
fn scene(
    write: impl FnOnce(&mut flui_layer::ContentBuilder, flui_layer::ContentVersion),
) -> SceneOwner {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let root = writer.current().root();
    let mut content = BoundaryContent::builder();
    write(&mut content, version);
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("the scene applies");
    owner
}

fn tick(owner: &SceneOwner, from: TrackTime, to: TrackTime) -> DamageRegion {
    (owner.current()).track_damage(from, to, SURFACE.size, &mut RedrawScratch::default())
}

fn region(rects: &[DamageRect]) -> DamageRegion {
    let mut region = Region::new(rects[0]);
    for &rect in &rects[1..] {
        region.insert(rect);
    }
    DamageRegion::Region(region)
}

/// A layer that jumped between two ticks damages the place it left and the place it took, not
/// the way between them, which no picture showed. One that rested before both, or whose track
/// has not begun, damages nothing.
#[test]
fn a_tick_leaves_out_the_way_between() {
    let owner = scene(|content, version| {
        content.push_effect(from_the_left(), RenderId::new(1), 0);
        content.chunk(chunk(2, version, CARD));
        content.pop_effect();
        content.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 800.0, 600.0)));
    });
    // The pixel a moving translation carries is on each side.
    let at = |left: f64| covering(left - 1.0, 299.0, left + 41.0, 341.0);
    assert_eq!(
        tick(&owner, START, after(50)),
        region(&[at(200.0), at(300.0)])
    );
    assert_eq!(
        tick(&owner, after(95), after(500)),
        region(&[covering(389.0, 299.0, 441.0, 341.0)]),
        "the last ten pixels"
    );
    for (from, to) in [
        (after(50), after(50)),
        (after(100), after(500)),
        (after(500), TrackTime::REST),
        (TrackTime::ZERO, START),
    ] {
        assert_eq!(tick(&owner, from, to), DamageRegion::Unchanged, "{from:?}");
    }
}

/// A fade damages what it fades, a moving blur all the strongest of its motion spreads over,
/// glass its pane and what the strongest blur reads around it,
/// and a clip above a slide cuts what the slide damages.
#[test]
fn a_fade_and_a_clipped_slide_damage_what_they_show() {
    let fading = scene(|content, version| {
        content.push_effect(
            EffectLayer::from(OpacityLayer::tracked(linear(0.0, 1.0), Offset::ZERO)),
            RenderId::new(1),
            0,
        );
        content.chunk(chunk(2, version, Rect::from_xywh(40.0, 30.0, 20.0, 10.0)));
    });
    assert_eq!(
        tick(&fading, START, after(50)),
        region(&[covering(40.0, 30.0, 60.0, 40.0)])
    );
    assert_eq!(
        tick(&fading, after(100), after(200)),
        DamageRegion::Unchanged
    );

    let sharpening = scene(|content, version| {
        content.push_effect(
            EffectLayer::from(ImageFilterLayer::new(BlurTrack::new(linear(4.0, 0.0)))),
            RenderId::new(1),
            0,
        );
        content.chunk(chunk(2, version, Rect::from_xywh(40.0, 30.0, 20.0, 10.0)));
    });
    assert_eq!(
        tick(&sharpening, START, after(50)),
        region(&[covering(19.0, 9.0, 81.0, 61.0)]),
        "five times the strongest deviation and a pixel past the card"
    );
    assert_eq!(
        tick(&sharpening, after(100), after(200)),
        DamageRegion::Unchanged
    );

    let still = linear(1.0, 1.0);
    let lightening = scene(|content, version| {
        let light = ColorTrack::new([linear(0.2, 0.8), still, still, still]);
        content.push_effect(
            EffectLayer::from(ColorFilterLayer::tint(light)),
            RenderId::new(1),
            0,
        );
        content.chunk(chunk(2, version, Rect::from_xywh(40.0, 30.0, 20.0, 10.0)));
        content.pop_effect();
        content.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 200.0, 100.0)));
    });
    assert_eq!(lightening.current().tracks_settle_at(), Some(after(100)));
    assert_eq!(
        tick(&lightening, START, after(50)),
        region(&[covering(40.0, 30.0, 60.0, 40.0)]),
        "the ink that takes the colour alone"
    );
    assert_eq!(
        tick(&lightening, after(100), after(200)),
        DamageRegion::Unchanged
    );

    let frosting = scene(|content, _| {
        let blur = BlurTrack::new(linear(0.0, 4.0));
        let glass = Rect::from_xywh(200.0, 100.0, 60.0, 40.0);
        content.push_effect(
            EffectLayer::from(BackdropFilterLayer::new(blur, BlendMode::SrcOver, glass)),
            RenderId::new(1),
            0,
        );
    });
    assert_eq!(
        tick(&frosting, START, after(50)),
        region(&[covering(184.0, 84.0, 276.0, 156.0)]),
        "the pane, and the four deviations around it its strongest blur reads"
    );
    assert_eq!(
        tick(&frosting, after(100), after(200)),
        DamageRegion::Unchanged
    );

    let clipped = scene(|content, version| {
        let clip = ClipRectLayer::hard_edge(Rect::from_xywh(300.0, 0.0, 120.0, 600.0));
        content.push_effect(EffectLayer::from(clip), RenderId::new(1), 0);
        content.push_effect(from_the_left(), RenderId::new(2), 0);
        content.chunk(chunk(3, version, CARD));
    });
    assert_eq!(
        tick(&clipped, START, after(80)),
        region(&[covering(359.0, 299.0, 401.0, 341.0)]),
        "the place it left is outside the clip"
    );
}

/// `card` cut from the insets `from` to the insets `to`, given from the top clockwise, with corners
/// of `radii`.
fn cut(card: Rect, from: [f64; 4], to: [f64; 4], radii: &Corners<MotionTrack>) -> ClipTrack {
    let [top, right, bottom, left] = [0, 1, 2, 3].map(|side| linear(from[side], to[side]));
    let insets = Edges::new(top, right, bottom, left);
    ClipTrack::new(card, ClipMotion::new(insets, *radii))
}

/// Sides that move damage strips along their way, as deep as the corners at their ends, and nothing
/// between them: a row that opens downwards, a box that opens on every side, whose strips meet and
/// stay four, one that shifts, and one that comes out of nothing. The bounds of the clip hold its
/// whole way, and no side leaves the box.
///
/// Red-check: leave `beside` out, and the four strips join into the whole box.
/// ```diff
/// src/scene/footprint.rs
/// -                    .fold(part, |part, &before| beside(part, before));
/// +                    .fold(part, |part, &_| part);
/// ```
///
/// Red-check: leave the radius out of a strip's depth, and the corners at the lower side stay where
/// they were.
/// ```diff
/// src/track/clip.rs
/// -            (from - to).abs() + widest(corners[0]).max(widest(corners[1]))
/// +            (from - to).abs()
/// ```
#[test]
fn sides_damage_strips_along_their_way() {
    const PAGE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 800.0, 600.0);
    let card = Rect::from_xywh(100.0, 100.0, 600.0, 400.0);
    let show = |from: [f64; 4], to: [f64; 4], radius: f64| {
        scene(|content, version| {
            let clip = cut(card, from, to, &Corners::all(linear(radius, radius)));
            let clip = ClipRRectLayer::new(clip, Clip::AntiAlias);
            content.push_effect(EffectLayer::from(clip), RenderId::new(1), 0);
            content.chunk(chunk(2, version, PAGE));
        })
    };
    let opens = show([0.0, 0.0, 300.0, 0.0], [0.0, 0.0, 100.0, 0.0], 10.0);
    // The lower side goes from 200 to 300 in the first half.
    assert_eq!(
        tick(&opens, START, after(50)),
        region(&[covering(100.0, 190.0, 700.0, 300.0)])
    );
    assert_eq!(
        tick(&opens, after(100), after(200)),
        DamageRegion::Unchanged
    );

    let square = show([40.0; 4], [0.0; 4], 0.0);
    let DamageRegion::Region(ring) = tick(&square, START, after(50)) else {
        panic!("a part of the window");
    };
    assert_eq!(ring.rects().len(), 4, "{ring:?}");
    assert_eq!(ring.bounds(), covering(120.0, 120.0, 680.0, 480.0));
    // A margin of one pixel on both sides of each strip.
    let (around, hole) = (562 * 362, 518 * 318);
    assert_eq!(ring.area(), around - hole, "no pixel is left out: {ring:?}");

    let shifts = show([0.0, 300.0, 0.0, 0.0], [0.0, 0.0, 0.0, 300.0], 0.0);
    assert_eq!(
        tick(&shifts, START, after(50)),
        region(&[
            covering(100.0, 100.0, 250.0, 500.0),
            covering(400.0, 100.0, 550.0, 500.0),
        ])
    );

    let appears = show([200.0, 0.0, 200.0, 0.0], [0.0, -50.0, 0.0, 0.0], 0.0);
    assert_eq!(
        tick(&appears, START, after(50)),
        region(&[covering(100.0, 200.0, 700.0, 400.0)]),
        "nothing was shown before"
    );
    let track = cut(
        card,
        [200.0, 0.0, 200.0, 20.0],
        [50.0, -50.0, 0.0, 10.0],
        &Corners::all(linear(0.0, 0.0)),
    );
    assert_eq!(track.bounds(), Rect::from_ltrb(110.0, 150.0, 700.0, 500.0));
}

/// Each side and each corner is damaged by its own radii, where all four differ: a strip is as deep as
/// the two corners at its own ends, and a corner that moves alone is one box, a square one beside it
/// or not. Where the radii fill a side but for less than a pixel the whole clip is damaged: the
/// renderer fits them anew to the side it moved to a pixel.
///
/// Red-check: give a side in `difference` the corners of the one across.
/// ```diff
/// src/track/clip.rs
/// -    let top = depth(one.top(), other.top(), [0, 1]);
/// +    let top = depth(one.top(), other.top(), [2, 3]);
/// ```
///
/// Red-check: give a corner the place of another.
/// ```diff
/// src/track/clip.rs
/// -        let x = [min.x, max.x - side, max.x - side, min.x][corner];
/// +        let x = [max.x - side, min.x, max.x - side, min.x][corner];
/// ```
///
/// Red-check: let `fits` take radii that fill the side.
/// ```diff
/// src/scene/footprint.rs
/// -        taken == 0.0 || taken + 1.0 / scale <= side
/// +        taken == 0.0 || taken <= side
/// ```
#[test]
fn corners_that_differ_damage_their_own_places() {
    const PAGE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 800.0, 600.0);
    let card = Rect::from_xywh(100.0, 100.0, 600.0, 400.0);
    let first_half = |to: [f64; 4], radii: [(f64, f64); 4]| {
        let shown = scene(|content, version| {
            let [tl, tr, br, bl] = radii.map(|(from, to)| linear(from, to));
            let clip = cut(card, [0.0; 4], to, &Corners::new(tl, tr, br, bl));
            let clip = ClipRRectLayer::new(clip, Clip::AntiAlias);
            content.push_effect(EffectLayer::from(clip), RenderId::new(1), 0);
            content.chunk(chunk(2, version, PAGE));
        });
        tick(&shown, START, after(50))
    };
    // The wider corner at the one end of a side, then at the other.
    let (rising, falling) = ([10.0, 20.0, 30.0, 40.0], [40.0, 30.0, 20.0, 10.0]);
    for (radii, side, strip) in [
        (rising, 0, covering(100.0, 100.0, 700.0, 130.0)),
        (rising, 1, covering(660.0, 100.0, 700.0, 500.0)),
        (rising, 2, covering(100.0, 450.0, 700.0, 500.0)),
        (rising, 3, covering(100.0, 100.0, 150.0, 500.0)),
        (falling, 0, covering(100.0, 100.0, 700.0, 150.0)),
        (falling, 1, covering(660.0, 100.0, 700.0, 500.0)),
        (falling, 2, covering(100.0, 470.0, 700.0, 500.0)),
        (falling, 3, covering(100.0, 100.0, 150.0, 500.0)),
    ] {
        let radii = radii.map(|radius| (radius, radius));
        // It goes 10 in the first half.
        let mut to = [0.0; 4];
        to[side] = 20.0;
        assert_eq!(first_half(to, radii), region(&[strip]), "side {side}");
    }
    for (corner, place) in [
        (0, covering(100.0, 100.0, 140.0, 140.0)),
        (1, covering(660.0, 100.0, 700.0, 140.0)),
        (2, covering(660.0, 460.0, 700.0, 500.0)),
        (3, covering(100.0, 460.0, 140.0, 500.0)),
    ] {
        let mut radii = [10.0, 0.0, 30.0, 0.0].map(|radius| (radius, radius));
        radii[corner] = (40.0, 20.0);
        let damage = first_half([0.0; 4], radii);
        assert_eq!(damage, region(&[place]), "corner {corner}");
    }

    let whole = region(&[covering(100.0, 100.0, 700.0, 500.0)]);
    for (radius, damage) in [
        (195.0, whole),
        (194.0, region(&[covering(100.0, 296.0, 700.0, 500.0)])),
    ] {
        // The lower side goes from 500 to 490, by which the corners are 390 of it or 388.
        let pill = [(radius, radius); 4];
        assert_eq!(first_half([0.0, 0.0, 20.0, 0.0], pill), damage, "{radius}");
    }
}

/// Corners that move damage the four boxes that hold them at both times, as they land through the
/// steps above them: a turn, a clip that cuts one side off, a blur that spreads them, glass that
/// reads one. A clip that does not cut damages nothing, and a radius past what the box holds
/// moves nothing there.
///
/// Red-check: take the smaller radius in `difference`.
/// ```diff
/// src/track/clip.rs
/// -    let widest = |corner: usize| ones[corner].max(others[corner]);
/// +    let widest = |corner: usize| ones[corner].min(others[corner]);
/// ```
///
/// Red-check: map the corners by the identity.
/// ```diff
/// src/scene/footprint.rs
/// -        match reach(part) {
/// +        match Reach::Rect(part) {
/// ```
#[test]
fn corners_damage_their_boxes_alone() {
    const PAGE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 800.0, 600.0);
    let card = Rect::from_xywh(200.0, 100.0, 200.0, 120.0);
    let show = |above: Option<EffectLayer>, radius: MotionTrack, behavior| {
        scene(|content, version| {
            if let Some(above) = above {
                content.push_effect(above, RenderId::new(9), 0);
            }
            let clip = ClipRRectLayer::new(
                cut(card, [0.0; 4], [0.0; 4], &Corners::all(radius)),
                behavior,
            );
            content.push_effect(EffectLayer::from(clip), RenderId::new(1), 0);
            content.chunk(chunk(2, version, PAGE));
        })
    };
    // The far edges stand on whole pixels as the near ones do, at a radius that is whole.
    let boxes = |side: f64| {
        let (left, top, right, bottom) = (200.0, 100.0, 400.0, 220.0);
        [
            covering(left, top, left + side, top + side),
            covering(right - side, top, right, top + side),
            covering(right - side, bottom - side, right, bottom),
            covering(left, bottom - side, left + side, bottom),
        ]
    };
    let closes = || linear(40.0, 0.0);
    let plain = show(None, closes(), Clip::AntiAlias);
    assert_eq!(tick(&plain, START, after(50)), region(&boxes(40.0)));
    assert_eq!(
        tick(&plain, after(50), after(100)),
        region(&[covering(200.0, 100.0, 400.0, 220.0)]),
        "a corner under two pixels is drawn with the sides"
    );
    assert_eq!(
        tick(&plain, after(50), after(75)),
        region(&boxes(20.0)),
        "the wider of the two"
    );
    assert_eq!(
        tick(&plain, after(100), after(200)),
        DamageRegion::Unchanged
    );
    let opens = show(None, linear(0.0, 40.0), Clip::AntiAlias);
    assert_eq!(tick(&opens, after(50), after(100)), region(&boxes(40.0)));
    let uncut = show(None, closes(), Clip::None);
    assert_eq!(
        uncut.current().tracks_settle_at(),
        None,
        "no tick to ask for"
    );
    assert_eq!(plain.current().tracks_settle_at(), Some(after(100)));
    assert_eq!(tick(&uncut, START, after(50)), DamageRegion::Unchanged);
    let round = show(None, linear(300.0, 100.0), Clip::AntiAlias);
    assert_eq!(tick(&round, START, after(50)), DamageRegion::Unchanged);

    for (map, card) in [
        (
            Matrix4::scaling(2.0, 1.0, 1.0),
            covering(400.0, 100.0, 800.0, 220.0),
        ),
        (
            Matrix4::scaling(0.05, 0.05, 1.0),
            covering(10.0, 5.0, 20.0, 11.0),
        ),
    ] {
        let above = TransformLayer::at_rest(map).into();
        let scaled = show(Some(above), closes(), Clip::AntiAlias);
        assert_eq!(
            tick(&scaled, START, after(50)),
            region(&[card]),
            "the renderer may cut the sides otherwise"
        );
    }

    let half = ClipRectLayer::hard_edge(Rect::from_xywh(0.0, 0.0, 300.0, 600.0));
    let halved = show(Some(half.into()), closes(), Clip::AntiAlias);
    let [left_top, _, _, left_bottom] = boxes(40.0);
    assert_eq!(
        tick(&halved, START, after(50)),
        region(&[left_top, left_bottom])
    );

    let mut quarter = Matrix4::translation(500.0, 0.0, 0.0);
    quarter.m[..6].copy_from_slice(&[0.0, 1.0, 0.0, 0.0, -1.0, 0.0]);
    let turned = show(
        Some(TransformLayer::at_rest(quarter).into()),
        closes(),
        Clip::AntiAlias,
    );
    // (x, y) lands on (500 - y, x).
    assert_eq!(
        tick(&turned, START, after(50)),
        region(&[
            covering(360.0, 200.0, 400.0, 240.0),
            covering(360.0, 360.0, 400.0, 400.0),
            covering(280.0, 360.0, 320.0, 400.0),
            covering(280.0, 200.0, 320.0, 240.0),
        ])
    );

    let blur = ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(2.0)));
    let blurred = show(Some(blur.into()), closes(), Clip::AntiAlias);
    let DamageRegion::Region(spread) = tick(&blurred, START, after(50)) else {
        panic!("a part of the window");
    };
    for corner in [
        covering(195.0, 95.0, 245.0, 145.0),
        covering(355.0, 175.0, 405.0, 225.0),
    ] {
        assert!(covered(spread.rects(), corner), "{corner:?} of {spread:?}");
    }

    let glass = scene(|content, version| {
        let clip = ClipRRectLayer::new(
            cut(card, [0.0; 4], [0.0; 4], &Corners::all(closes())),
            Clip::AntiAlias,
        );
        content.push_effect(EffectLayer::from(clip), RenderId::new(1), 0);
        content.chunk(chunk(2, version, PAGE));
        content.pop_effect();
        let blur = ImageFilter::blur(FilterLength::new(1.0));
        let pane = Rect::from_xywh(150.0, 90.0, 70.0, 80.0);
        let pane = BackdropFilterLayer::new(blur, BlendMode::SrcOver, pane);
        content.push_effect(EffectLayer::from(pane), RenderId::new(3), 0);
    });
    let DamageRegion::Region(under) = tick(&glass, START, after(50)) else {
        panic!("a part of the window");
    };
    assert!(covered(under.rects(), covering(150.0, 90.0, 220.0, 170.0)));
}

/// A tick takes the whole of a backdrop filter that reads where its tracks moved something,
/// and one of a filter that itself moves takes it where it was and where it is, not all along
/// its way.
#[test]
fn a_tick_closes_over_the_backdrops_it_meets() {
    let glass = |left: f64| {
        EffectLayer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(1.0)),
            BlendMode::SrcOver,
            Rect::from_xywh(left, 280.0, 100.0, 80.0),
        ))
    };
    let owner = scene(|content, version| {
        content.push_effect(from_the_left(), RenderId::new(1), 0);
        content.chunk(chunk(2, version, CARD));
        content.pop_effect();
        content.push_effect(glass(330.0), RenderId::new(3), 0);
        content.pop_effect();
    });
    let DamageRegion::Region(under) = tick(&owner, START, after(50)) else {
        panic!("a part of the window");
    };
    assert_eq!(under.rects().len(), 2, "{under:?}");
    assert!(covered(under.rects(), covering(330.0, 280.0, 430.0, 360.0)));

    let owner = scene(|content, version| {
        content.push_effect(from_the_left(), RenderId::new(1), 0);
        content.push_effect(glass(600.0), RenderId::new(2), 0);
        content.chunk(chunk(3, version, Rect::from_xywh(640.0, 300.0, 10.0, 10.0)));
    });
    let DamageRegion::Region(moved) = tick(&owner, START, after(100)) else {
        panic!("a part of the window");
    };
    for left in [400.0, 600.0] {
        let place = covering(left, 280.0, left + 100.0, 360.0);
        assert!(covered(moved.rects(), place), "{left}: {moved:?}");
    }
    assert!(
        moved
            .rects()
            .iter()
            .all(|rect| rect.right() - rect.left() < 150),
        "{moved:?} leaves out the way"
    );
}

/// A follower stands where its leader stops for the whole of the leader's slide, as the
/// renderer draws it, so a tick damages the leader's branch and not the follower. A follower
/// that itself slides moves by its own track from that place.
#[test]
fn a_follower_stands_where_its_leader_stops() {
    let link = LayerLink::new();
    let owner = scene(|content, version| {
        content.push_effect(from_the_left(), RenderId::new(1), 0);
        content.push_effect(
            EffectLayer::from(LeaderLayer::with_offset(
                link,
                Size::new(10.0, 10.0),
                Offset::new(500.0, 100.0),
            )),
            RenderId::new(2),
            0,
        );
        content.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
        content.pop_effect();
        content.pop_effect();
        content.push_effect(
            EffectLayer::from(FollowerLayer::new(link)),
            RenderId::new(4),
            0,
        );
        content.chunk(chunk(5, version, Rect::from_xywh(0.0, 200.0, 10.0, 10.0)));
        content.pop_effect();
        content.push_effect(from_the_left(), RenderId::new(6), 0);
        content.push_effect(
            EffectLayer::from(FollowerLayer::new(link)),
            RenderId::new(7),
            0,
        );
        content.chunk(chunk(8, version, Rect::from_xywh(0.0, 400.0, 10.0, 10.0)));
    });
    let around = |left: f64, top: f64| covering(left - 1.0, top - 1.0, left + 11.0, top + 11.0);
    assert_eq!(
        tick(&owner, START, after(50)),
        region(&[
            around(300.0, 100.0),
            around(400.0, 100.0),
            around(300.0, 500.0),
            around(400.0, 500.0),
        ])
    );
}

/// A slide under a perspective is told in the flat picture the camera shows: a tick damages
/// where the card was and is shown, and leaves the rest of the window.
#[test]
fn a_slide_under_a_perspective_damages_where_it_is_shown() {
    let mut perspective = Matrix4::IDENTITY;
    perspective.m[3] = 0.001;
    let owner = scene(|content, version| {
        let tilted = TransformLayer::at_rest(perspective);
        content.push_effect(EffectLayer::from(tilted), RenderId::new(1), 0);
        content.push_effect(from_the_left(), RenderId::new(2), 0);
        content.chunk(chunk(3, version, CARD));
    });
    let damage = shown(tick(&owner, START, after(50)));
    // The slide is 200 px from its place at the start and 100 halfway.
    let mut most = SURFACE.size;
    for by in [-200.0, -100.0] {
        let shown_at = |x: f64, y: f64| {
            let x = x + by;
            (x / (1.0 + 0.001 * x), y / (1.0 + 0.001 * x))
        };
        let (left, bottom) = shown_at(CARD.left(), CARD.bottom());
        let (right, top) = shown_at(CARD.right(), CARD.top());
        assert!(
            covered(&damage, covering(left, top, right, bottom)),
            "{damage:?} leaves the card {by} px from its place"
        );
        most.0 = most.0.min(covering(left, top, right, bottom).left());
    }
    assert!(
        damage
            .iter()
            .all(|rect| rect.left() + 6 >= most.0 && rect.right() <= 262),
        "{damage:?} is where the card is shown"
    );
}

/// What turns or grows about a point lands, at every time, inside the bound its boundary
/// stores and inside the damage of a patch that repaints it, whose owner names no time: under
/// a map that stretches the way it turns, a turn of its own inside, and a clip around the card or across it.
///
/// Red-check: leave the sweep of a motion unmapped, as though `Sweep::under` changed nothing.
/// ```diff
/// src/damage/sweep.rs
///      pub(crate) fn under(self, matrix: &Matrix4) -> Option<Self> {
/// +        return Some(self);
/// ```
///
/// Red-check: leave `stretch` at 1 in `Sweep::under`.
/// ```diff
/// src/damage/sweep.rs
/// -                let stretch = stretch * uneven(matrix);
/// +                let stretch = stretch * 1.0;
/// ```
///
/// Red-check: read a turn's box by its sides.
/// ```diff
/// src/damage/sweep.rs
/// -                let radius = x.hypot(y) * stretch;
/// +                let radius = x.max(y) * stretch;
/// ```
///
/// Red-check: tell a scale from its rest.
/// ```diff
/// src/damage/sweep.rs
/// -                let there = scaled_about(largest, about) * self.base();
/// +                let there = self.base();
/// ```
#[test]
fn a_bound_holds_a_turn_and_a_scale_at_every_time() {
    let about = Point::new(420.0, 320.0);
    let cut = Rect::from_ltrb(390.0, 285.0, 430.0, 325.0);
    let tilted = Matrix4::translation(300.0, 200.0, 0.0) * Matrix4::rotation_z(0.5);
    let stretched = Matrix4::translation(100.0, 60.0, 0.0) * Matrix4::scaling(1.0, 0.3, 1.0);
    let half = Matrix4::translation(200.0, 100.0, 0.0) * Matrix4::scaling(0.5, 0.5, 1.0);
    let tracks = [
        TransformTrack::rotation(linear(0.0, 1.0), about),
        TransformTrack::rotation(linear(-0.1, 0.2), about),
        TransformTrack::scale(linear(0.0, 1.5), about),
        TransformTrack::scale(linear(2.0, -0.5), about),
    ];
    // None, one around the card, and one that cuts it at two sides.
    let clips = [None, Some(CARD.expand(5.0)), Some(cut)];
    for outside in [Matrix4::IDENTITY, tilted, stretched, half * tilted] {
        for inside in [
            Matrix4::IDENTITY,
            Matrix4::translation(30.0, 0.0, 0.0) * tilted,
        ] {
            for (track, clip) in tracks
                .iter()
                .flat_map(|track| clips.map(|clip| (track, clip)))
            {
                let ink = clip.map_or(CARD, |clip| CARD.intersect(&clip).expect("they meet"));
                let mut owner = SceneOwner::new();
                let write = |owner: &mut SceneOwner| {
                    let mut writer = owner.writer();
                    let version = writer.next_content_version().expect("a version");
                    let root = writer.current().root();
                    let mut content = BoundaryContent::builder();
                    let still = EffectLayer::from(TransformLayer::at_rest(outside));
                    content.push_effect(still, RenderId::new(1), 0);
                    let moving = TransformLayer::tracked(inside, track.clone());
                    content.push_effect(EffectLayer::from(moving), RenderId::new(2), 0);
                    if let Some(clip) = clip {
                        let clip = ClipRectLayer::hard_edge(clip);
                        content.push_effect(EffectLayer::from(clip), RenderId::new(3), 0);
                    }
                    content.chunk(chunk(4, version, CARD));
                    writer.push(publish(root, content.finish()));
                    owner.apply(SURFACE).expect("the scene applies");
                    root
                };
                let root = write(&mut owner);
                write(&mut owner);
                let stored = bounds(owner.current(), root);
                let patch = owner.patch_damage();
                let layer = TransformLayer::tracked(inside, track.clone());
                for step in 0..=100 {
                    let matrix = outside * layer.sample(after(step)).0;
                    let drawn = matrix.transform_rect(&ink);
                    let case = format!("{track:?} at {step} ms over {inside:?} in {outside:?}");
                    assert!(
                        holds(stored, ContentExtent::Finite(drawn)),
                        "{case}: {drawn:?} past {stored:?}"
                    );
                    let shown = drawn.intersect(&Rect::from_xywh(0.0, 0.0, 800.0, 600.0));
                    let Some(shown) =
                        shown.filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)
                    else {
                        continue;
                    };
                    let place = covering(shown.left(), shown.top(), shown.right(), shown.bottom());
                    match &patch {
                        DamageRegion::Region(patch) => {
                            assert!(
                                covered(patch.rects(), place),
                                "{case}: {place:?} of {patch:?}"
                            );
                        }
                        DamageRegion::Full(_) => {}
                        DamageRegion::Unchanged => panic!("{case}: the patch damages nothing"),
                    }
                }
            }
        }
    }
}

/// A card that grows about its own middle takes, over the whole motion, the box it has at its
/// largest: what is beside it is not repainted with it.
#[test]
fn a_scale_about_the_middle_is_bounded_by_its_largest_box() {
    let middle = Point::new(420.0, 320.0);
    let mut owner = scene(|content, version| {
        let track = TransformTrack::scale(linear(0.0, 2.0), middle);
        let layer = TransformLayer::tracked(Matrix4::IDENTITY, track);
        content.push_effect(EffectLayer::from(layer), RenderId::new(1), 0);
        content.chunk(chunk(2, version, CARD));
    });
    let root = owner.current().root();
    let largest = CARD.expand(CARD.width() / 2.0);
    assert_eq!(
        bounds(owner.current(), root),
        ContentExtent::Finite(largest)
    );
    let mut writer = owner.writer();
    writer.push(place(root, 0.0, 200.0));
    owner.apply(SURFACE).expect("the root moves");
    let DamageRegion::Region(moved) = owner.patch_damage() else {
        panic!("a part of the window");
    };
    assert!(
        moved
            .rects()
            .iter()
            .all(|rect| rect.right() - rect.left() < 90),
        "{moved:?}"
    );
}

/// The extent of a track holds every value it takes, and a spring's is no wider than those:
/// thrown away from its rest and toward it, past it or short of it.
#[test]
fn a_tracks_extent_holds_its_motion() {
    let mut rng = Rng(0x5DEE_CE66_D1CE_4E5B);
    for case in 0..600 {
        let (from, to) = (rng.coord(400) - 200.0, rng.coord(400) - 200.0);
        let track = motion(&mut rng, from, to);
        let (least, greatest) = track.extent();
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        let span = track.settles_at().saturating_duration_since(START);
        for step in 0..=4_000_u32 {
            let value = track
                .evaluate(START.saturating_add(span * step / 4_000))
                .value;
            (low, high) = (low.min(value), high.max(value));
        }
        assert!(
            least <= low + 1e-9 && high <= greatest + 1e-9,
            "case {case}: {low}..{high} past {least}..{greatest} of {track:?}"
        );
        if let MotionTrack::Spring(_) = track {
            // A turn after the settle time is within the rest distance of the rest.
            assert!(
                low - least <= 0.51 && greatest - high <= 0.51,
                "case {case}: {least}..{greatest} for {low}..{high} of {track:?}"
            );
        }
    }

    // The squares of these control points leave the range of a number.
    let steep = CubicBezier::try_new(0.3, 1e200, 0.7, 0.0).expect("finite control points");
    let whole = Duration::from_millis(100);
    let track = CubicBezierTrack::try_new(steep, START, whole, 0.0, 1.0).expect("a curve track");
    let track = MotionTrack::from(track);
    let top = (0..100).map(|n| track.evaluate(after(n)).value);
    let top = top.fold(0.0, f64::max);
    assert!(top > 4e199 && track.extent().1 >= top, "{top}");
}

/// A tick's damage asks nothing of the heap once its vectors have the room, over a boundary
/// placed by another, a clip and a backdrop filter.
pub(crate) fn a_warm_ticks_damage_allocates_nothing() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let (root, card) = (writer.current().root(), writer.mint_node());
    let mut content = BoundaryContent::builder();
    content.slot(card);
    writer.push(publish(root, content.finish()));
    let mut content = BoundaryContent::builder();
    content.push_effect(from_the_left(), RenderId::new(1), 0);
    content.chunk(chunk(2, version, CARD));
    content.pop_effect();
    content.push_effect(
        EffectLayer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(2.0)),
            BlendMode::SrcOver,
            Rect::from_xywh(250.0, 280.0, 60.0, 60.0),
        )),
        RenderId::new(3),
        0,
    );
    writer.push(publish(card, content.finish()));
    writer.push(place(card, 10.0, 10.0));
    owner.apply(SURFACE).expect("a card on a slide");

    let scene = owner.current().clone();
    let mut scratch = RedrawScratch::default();
    let ticks = |scratch: &mut RedrawScratch| {
        (0..12)
            .filter(|n| {
                let from = after(n * 8);
                let to = after(n * 8 + 8);
                let damage = scene.track_damage(from, to, SURFACE.size, scratch);
                let closed = scene.close_damage(damage, SURFACE.size, to, scratch);
                matches!(closed, DamageRegion::Region(_))
            })
            .count()
    };
    assert_eq!(ticks(&mut scratch), 12);
    let (heap, partial) = HeapCounts::during(|| ticks(&mut scratch));
    assert_eq!(partial, 12);
    assert_eq!(
        (heap.allocations, heap.reallocations),
        (0, 0),
        "12 ticks: {heap:?}"
    );
}
