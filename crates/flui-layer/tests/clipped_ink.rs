//! A pixel shows ink through a clip wherever it touches both. The scene keeps less of the two
//! than that, a box of what they share, and no reader of it may lose such a pixel, however the
//! maps above turn or stretch the box (ADR-0304 §4).

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_foundation::testing::goals::Goals;
use flui_layer::{
    BoundaryContent, Chunk, ClipRectLayer, ContentVersion, CubicBezier, CubicBezierTrack,
    DamageRect, Effect, SceneOwner, TrackTime, TransformLayer, TransformTrack,
};
use flui_painting::Canvas;
use flui_painting::paint::{BlurStyle, Clip, MaskFilter, Paint};
use flui_painting::styling::Color;

use crate::scene_cull::{address, subtree_meets};
use crate::scene_damage::{Oracle, Rng, SURFACE, covered, publish, shown};

/// What clips the ink.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Clipped {
    ByItsList,
    ByALayer,
}

/// Where the map to the surface stands: over the ink in its own content, over the slot of the
/// boundary that holds it, a part of it in each, or a part over that slot and a part above the
/// boundary that slots it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turned {
    InTheContent,
    AboveTheBoundary,
    InBoth,
    AboveTwice,
}

/// One arrangement of ink under a clip under a map to the surface.
#[derive(Debug)]
struct Case {
    clip: Rect<f64>,
    ink: Rect<f64>,
    /// The part of the map nearest to the ink: in its content, or over the slot of its boundary.
    inner: Matrix4,
    /// The part above the boundary that draws the other, with the place on the surface.
    outer: Matrix4,
    /// How wide the ink is blurred, 0 for a sharp one.
    sigma: f64,
    clipped: Clipped,
    turned: Turned,
}

impl Case {
    fn map(&self) -> Matrix4 {
        self.outer * self.inner
    }
}

/// A number in `low..high`.
fn between(rng: &mut Rng, low: f64, high: f64) -> f64 {
    low + (high - low) * rng.coord(10_000) / 10_000.0
}

/// Ink that crosses a corner or a side of its clip, or stands beside it by less than a pixel,
/// under a turn, a stretch or both.
fn any_case(rng: &mut Rng) -> Case {
    let clip = Rect::from_xywh(0.0, 0.0, between(rng, 0.2, 14.0), between(rng, 0.2, 14.0));
    let ink = Rect::from_xywh(
        between(rng, -10.0, 15.0),
        between(rng, -10.0, 15.0),
        between(rng, 0.2, 14.0),
        between(rng, 0.2, 14.0),
    );
    let turn = |rng: &mut Rng| match rng.below(6) {
        0 => Matrix4::IDENTITY,
        1 => Matrix4::rotation_z(std::f64::consts::FRAC_PI_2),
        _ => Matrix4::rotation_z(between(rng, 0.0, std::f64::consts::TAU)),
    };
    let stretch =
        |rng: &mut Rng| Matrix4::scaling(between(rng, 0.2, 3.0), between(rng, 0.2, 3.0), 1.0);
    let turned = [
        Turned::InTheContent,
        Turned::AboveTheBoundary,
        Turned::InBoth,
        Turned::AboveTwice,
    ][rng.below(4)];
    let any = stretch(rng) * turn(rng) * stretch(rng);
    let sigma = if rng.below(3) == 0 {
        between(rng, 0.5, 4.0)
    } else {
        0.0
    };
    let clipped = [Clipped::ByALayer, Clipped::ByItsList][rng.below(2)];
    let (inner, outer) = match turned {
        Turned::InTheContent => (any, Matrix4::IDENTITY),
        Turned::AboveTheBoundary => (Matrix4::IDENTITY, any),
        Turned::InBoth | Turned::AboveTwice => {
            let above = stretch(rng) * turn(rng) * stretch(rng);
            match rng.below(3) {
                0 => (stretch(rng), any),
                1 => (any, stretch(rng)),
                _ => (any, above),
            }
        }
    };
    Case {
        clip,
        ink,
        inner,
        outer: placed(outer),
        sigma,
        clipped,
        turned,
    }
}

/// `above`, with the space it maps in the middle of the surface.
fn placed(above: Matrix4) -> Matrix4 {
    Matrix4::translation(300.0, 250.0, 0.0) * above
}

/// The corners of `rect` under `map`.
fn quad(map: &Matrix4, rect: Rect<f64>) -> [Point<f64>; 4] {
    [
        (rect.min.x, rect.min.y),
        (rect.max.x, rect.min.y),
        (rect.max.x, rect.max.y),
        (rect.min.x, rect.max.y),
    ]
    .map(|(x, y)| {
        let (x, y) = map.transform_point(x, y);
        Point::new(x, y)
    })
}

/// The area `quad`, a convex polygon, has in `pixel`.
fn area_in(quad: [Point<f64>; 4], pixel: Rect<f64>) -> f64 {
    let mut shape = quad.to_vec();
    // How far inside each side of the pixel a point stands.
    type Inside = fn(Point<f64>, Rect<f64>) -> f64;
    let sides: [Inside; 4] = [
        |at, pixel| at.x - pixel.min.x,
        |at, pixel| pixel.max.x - at.x,
        |at, pixel| at.y - pixel.min.y,
        |at, pixel| pixel.max.y - at.y,
    ];
    for inside in sides {
        let mut cut = Vec::with_capacity(shape.len() + 1);
        for (at, &from) in shape.iter().enumerate() {
            let to = shape[(at + 1) % shape.len()];
            let (here, there) = (inside(from, pixel), inside(to, pixel));
            if here >= 0.0 {
                cut.push(from);
            }
            if (here < 0.0) != (there < 0.0) {
                let part = here / (here - there);
                cut.push(Point::new(
                    from.x + (to.x - from.x) * part,
                    from.y + (to.y - from.y) * part,
                ));
            }
        }
        shape = cut;
    }
    let twice: f64 = shape
        .iter()
        .enumerate()
        .map(|(at, from)| {
            let to = shape[(at + 1) % shape.len()];
            from.x * to.y - to.x * from.y
        })
        .sum();
    twice.abs() / 2.0
}

/// How far `at` stands from `rect`, 0 inside it.
fn distance_to(rect: Rect<f64>, at: Point<f64>) -> f64 {
    let past = |low: f64, at: f64, high: f64| (low - at).max(at - high).max(0.0);
    past(rect.min.x, at.x, rect.max.x).hypot(past(rect.min.y, at.y, rect.max.y))
}

/// The pixels of the surface that show some of the ink through the clip, as the renderer draws
/// them: each covers a part of the pixel, and it multiplies the two. A blur reaches three sigmas
/// around the ink in its own space, and the map carries it (ADR-0545 §1).
fn pixels(case: &Case) -> Vec<Rect<f64>> {
    let map = case.map();
    let (clip, ink) = (quad(&map, case.clip), quad(&map, case.ink));
    let back = map.try_inverse().expect("a map of full rank");
    let blurred = 3.0 * case.sigma;
    let window = Rect::from_ltrb(0.0, 0.0, 800.0, 600.0);
    let Some(near) = map
        .transform_rect(&case.clip)
        .expand(1.0)
        .intersect(&map.transform_rect(&case.ink.expand(blurred)).expand(1.0))
        .and_then(|near| near.intersect(&window))
    else {
        return Vec::new();
    };
    let mut shown = Vec::new();
    let mut top = near.min.y.floor();
    while top < near.max.y {
        let mut left = near.min.x.floor();
        while left < near.max.x {
            let pixel = Rect::from_xywh(left, top, 1.0, 1.0);
            let centre = pixel.center();
            let (x, y) = back.transform_point(centre.x, centre.y);
            let inked =
                area_in(ink, pixel) > 1e-6 || distance_to(case.ink, Point::new(x, y)) < blurred;
            if inked && area_in(clip, pixel) > 1e-6 {
                shown.push(pixel);
            }
            left += 1.0;
        }
        top += 1.0;
    }
    shown
}

/// The ink as its display list draws it, clipped there where the list does it.
fn ink(case: &Case, version: ContentVersion) -> Arc<Chunk> {
    let mut canvas = Canvas::new();
    if case.clipped == Clipped::ByItsList {
        canvas.clip_rect(case.clip);
    }
    let mut paint = Paint::fill(Color::RED);
    if let Some(blur) = MaskFilter::blur(BlurStyle::Normal, case.sigma) {
        paint = paint.with_mask_filter(blur);
    }
    canvas.draw_rect(case.ink, &paint);
    Arc::new(Chunk::new(RenderId::new(3), 0, version, canvas.finish()))
}

/// The content of the boundary that holds the ink: its part of the map, the clip where a layer
/// has it, and the ink.
fn content(case: &Case, ink: Arc<Chunk>) -> BoundaryContent {
    let mut effects = Vec::new();
    if matches!(case.turned, Turned::InTheContent | Turned::InBoth) {
        effects.push(Effect::from(TransformLayer::at_rest(case.inner)));
    }
    if case.clipped == Clipped::ByALayer {
        effects.push(Effect::from(ClipRectLayer::new(case.clip, Clip::AntiAlias)));
    }
    let depth = effects.len();
    let mut content = BoundaryContent::builder();
    for (ordinal, effect) in (0..).zip(effects) {
        content.push_effect(effect, RenderId::new(2), ordinal);
    }
    content.chunk(ink);
    for _ in 0..depth {
        content.pop_effect();
    }
    content.finish()
}

/// Every pixel that shows ink through a clip is damaged when the ink is painted again, and met
/// by a cull that asks about it, whether a list or a layer clips the ink and wherever the map to
/// the surface stands. A diff of the layers finds it too, where the clip is the list's.
///
/// Fails against a scene, and a diff, that map the box the two share as it is: a turned pixel
/// that touches each beside a corner of it is lost, and so is a blur of what the clip cut away,
/// which a map that turns and scales the axes apart brings back into the clip.
pub(crate) fn a_pixel_that_shows_ink_through_a_clip_is_never_lost() {
    // The cases with such a pixel off the box the clip and the ink share.
    let goals = Goals::new();
    let beside = goals.must_times(100, "ink shows beside the box it shares with its clip");
    let blurred = goals.must_times(100, "a blur shows beside that box");
    // A layer that clips under a turn, a tenth of the size: a pixel is 14 units wide there, and one
    // six units from the corner of what the two share touches each beside it.
    let turned_and_shrunk = Case {
        clip: Rect::from_ltrb(0.0, 0.0, 100.0, 100.0),
        ink: Rect::from_ltrb(0.0, 90.0, 50.0, 200.0),
        inner: Matrix4::rotation_z(std::f64::consts::FRAC_PI_4),
        outer: placed(Matrix4::scaling(0.1, 0.1, 1.0)),
        sigma: 0.0,
        clipped: Clipped::ByALayer,
        turned: Turned::InBoth,
    };
    // Two turns that cancel out, one above the clip's layer and one above its boundary: how far
    // the blur reaches past its sigma is told by what the two make together, and neither says it.
    let turned_back = Case {
        clip: Rect::from_ltrb(100.0, 205.0, 102.0, 400.0),
        ink: Rect::from_ltrb(0.0, 0.0, 200.0, 200.0),
        inner: Matrix4::rotation_z(std::f64::consts::FRAC_PI_4),
        outer: placed(
            Matrix4::scaling(1.0, 0.7, 1.0) * Matrix4::rotation_z(-std::f64::consts::FRAC_PI_4),
        ),
        sigma: 6.0,
        clipped: Clipped::ByALayer,
        turned: Turned::InBoth,
    };
    let random = (1..=1_500_u64).map(|round| {
        let seed = 0x9E37_79B9_7F4A_7C15 ^ round.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (Some(seed), any_case(&mut Rng(seed)))
    });
    let directed = [turned_and_shrunk, turned_back].map(|case| (None, case));
    for (seed, case) in directed.into_iter().chain(random) {
        let pixels = pixels(&case);
        let shared = case.ink.intersect(&case.clip).unwrap_or(Rect::ZERO);
        let shared = case.map().transform_rect(&shared);
        let off = pixels.iter().any(|at| shared.intersect(at).is_none());
        if case.sigma == 0.0 {
            beside.reach_if(off);
        } else {
            blurred.reach_if(off);
        }

        let mut owner = SceneOwner::new();
        let mut oracle = Oracle::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let node = writer.mint_node();
        // The boundary whose slot holds the part of the map nearest to the ink.
        let between = (case.turned == Turned::AboveTwice).then(|| writer.mint_node());
        let mut around = BoundaryContent::builder();
        let above = Effect::from(TransformLayer::at_rest(case.outer));
        around.push_effect(above, RenderId::new(1), 0);
        around.slot(between.unwrap_or(node));
        around.pop_effect();
        writer.push(publish(root, around.finish()));
        if let Some(between) = between {
            let mut around = BoundaryContent::builder();
            let inner = Effect::from(TransformLayer::at_rest(case.inner));
            around.push_effect(inner, RenderId::new(4), 0);
            around.slot(node);
            around.pop_effect();
            writer.push(publish(between, around.finish()));
        }
        let version = writer.next_content_version().expect("a version");
        writer.push(publish(node, content(&case, ink(&case, version))));
        owner.apply(SURFACE).expect("ink under a clip under a map");
        oracle.diff(owner.current());

        let mut writer = owner.writer();
        let version = writer.next_content_version().expect("a version");
        writer.push(publish(node, content(&case, ink(&case, version))));
        owner.apply(SURFACE).expect("the ink painted again");
        let damage = shown(owner.patch_damage());
        let diffed = shown(oracle.diff(owner.current()).0);
        let entries = content(&case, ink(&case, version)).entries().len();
        for &pixel in &pixels {
            let name = format!("seed {seed:x?}: {case:?}, {pixel:?}");
            let at = DamageRect::try_covering(pixel, SURFACE.size)
                .expect("finite")
                .expect("on the surface");
            assert!(covered(&damage, at), "{name}, damaged {damage:?}");
            if case.clipped == Clipped::ByItsList {
                assert!(covered(&diffed, at), "{name}, a diff found {diffed:?}");
            }
            let version = owner.current();
            for boundary in between.into_iter().chain([node]) {
                assert!(
                    subtree_meets(version, pixel, boundary),
                    "{name}, the boundary {boundary:?}"
                );
            }
            for entry in 0..entries {
                let missed = version.subtree_cull(pixel).missed(address(node, entry));
                assert_eq!(missed, 0, "{name}, entry {entry} of the content");
            }
        }

        // What showed is drawn over where the ink loses its map and its clip, and where it goes.
        let mut bare = BoundaryContent::builder();
        bare.chunk(ink(&case, version));
        let gone = BoundaryContent::builder().finish();
        for (named, left) in [("bare", bare.finish()), ("gone", gone)] {
            if left.entries().len() == entries {
                continue;
            }
            owner
                .writer()
                .push(publish(node, content(&case, ink(&case, version))));
            owner.apply(SURFACE).expect("the ink as it was");
            oracle.diff(owner.current());
            owner.writer().push(publish(node, left));
            owner.apply(SURFACE).expect("the ink without its effects");
            let damage = shown(owner.patch_damage());
            let diffed = shown(oracle.diff(owner.current()).0);
            for &pixel in &pixels {
                let name = format!("seed {seed:x?}: {case:?}, {named}, {pixel:?}");
                let at = DamageRect::try_covering(pixel, SURFACE.size)
                    .expect("finite")
                    .expect("on the surface");
                assert!(covered(&damage, at), "{name}, damaged {damage:?}");
                if case.clipped == Clipped::ByItsList {
                    assert!(covered(&diffed, at), "{name}, a diff found {diffed:?}");
                }
            }
        }
    }
}

/// A pixel that shows ink through a clip while a motion track turns the two, or scales them down to a
/// third, is damaged when the ink is painted again or goes, and met by a cull, at every place of the motion:
/// a patch holds whatever tick shows it. However far the maps above the track and below it scale the
/// axes apart, and where a clip inside the track cuts what the first left once more.
///
/// Red-check: a clip in a motion cuts where the motion is told from alone
/// ```diff
/// src/scene/geometry/chain.rs
/// -                    let past = self.carried + self.spans;
/// +                    let past = self.carried;
/// ```
///
/// Red-check: so does one above an effect that goes
/// ```diff
/// src/scene/geometry/chain.rs
/// -            Link::Clip(..) => ctms.push((ctm, carried + spans)),
/// +            Link::Clip(..) => ctms.push((ctm, carried)),
/// ```
pub(crate) fn a_pixel_that_shows_ink_through_a_clip_in_a_motion_is_never_lost() {
    let goals = Goals::new();
    let thrice = goals.must_times(20, "a second clip cuts what shows");
    for round in 1..=1_000_u64 {
        let seed = 0x9E37_79B9_7F4A_7C15 ^ round.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let rng = &mut Rng(seed);
        let stretch = |rng: &mut Rng| {
            let (along, across) = (between(rng, 1.0, 4.0), between(rng, 0.05, 1.0));
            if rng.below(2) == 0 {
                Matrix4::scaling(along, across, 1.0)
            } else {
                Matrix4::scaling(across, along, 1.0)
            }
        };
        let above = placed(stretch(rng));
        let mut case = any_case(rng);
        case.sigma = 0.0;
        case.inner = stretch(rng);
        case.turned = Turned::InTheContent;
        let turns = rng.below(4) != 0;
        let (from, to) = if turns {
            (0.0, std::f64::consts::TAU)
        } else {
            (1.0, 1.0 / 3.0)
        };
        let (linear, whole) = (CubicBezier::LINEAR, Duration::from_secs(1));
        let way = CubicBezierTrack::try_new(linear, TrackTime::ZERO, whole, from, to)
            .expect("a track")
            .into();
        let track = if turns {
            TransformTrack::rotation(way, Point::ZERO)
        } else {
            TransformTrack::scale(way, Point::ZERO)
        };
        // Over the slot, inside the track.
        let second = (rng.below(2) == 0).then(|| {
            let corner = (between(rng, -5.0, 10.0), between(rng, -5.0, 10.0));
            let (width, height) = (between(rng, 0.2, 14.0), between(rng, 0.2, 14.0));
            Rect::from_xywh(corner.0, corner.1, width, height)
        });

        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let node = writer.mint_node();
        let mut around = BoundaryContent::builder();
        let effects = [
            Some(Effect::from(TransformLayer::at_rest(above))),
            Some(Effect::from(TransformLayer::tracked(
                Matrix4::IDENTITY,
                track,
            ))),
            second.map(|clip| Effect::from(ClipRectLayer::new(clip, Clip::AntiAlias))),
        ];
        let depth = effects.iter().flatten().count();
        for (ordinal, effect) in (0..).zip(effects.into_iter().flatten()) {
            around.push_effect(effect, RenderId::new(1), ordinal);
        }
        around.slot(node);
        for _ in 0..depth {
            around.pop_effect();
        }
        writer.push(publish(root, around.finish()));
        for _ in 0..2 {
            let version = writer.next_content_version().expect("a version");
            writer.push(publish(node, content(&case, ink(&case, version))));
            owner.apply(SURFACE).expect("ink under a clip in a motion");
            writer = owner.writer();
        }
        let damage = shown(owner.patch_damage());
        let painted = owner.current().clone();
        (owner.writer()).push(publish(node, BoundaryContent::builder().finish()));
        owner.apply(SURFACE).expect("the ink and its clip gone");
        let gone = shown(owner.patch_damage());

        for step in 0..=48 {
            let at = from + (to - from) * f64::from(step) / 48.0;
            case.outer = if turns {
                above * Matrix4::rotation_z(at)
            } else {
                above * Matrix4::scaling(at, at, 1.0)
            };
            let through_the_second = second.map(|clip| quad(&case.outer, clip));
            for pixel in pixels(&case) {
                if let Some(quad) = through_the_second {
                    if area_in(quad, pixel) <= 1e-6 {
                        continue;
                    }
                    thrice.reach_if(true);
                }
                let at = DamageRect::try_covering(pixel, SURFACE.size)
                    .expect("finite")
                    .expect("on the surface");
                let name = format!("seed {seed:x}: {case:?}, {second:?}, {pixel:?}");
                assert!(covered(&damage, at), "{name}, damaged {damage:?}");
                assert!(covered(&gone, at), "{name}, gone from {gone:?}");
                assert!(subtree_meets(&painted, pixel, node), "{name}");
            }
        }
    }
}

/// Ink without a bound beside a blur, under a clip: all that shows of the two is the clip, so a
/// map that scales the axes apart above it adds nothing of the blur when the content goes.
pub(crate) fn a_blur_beside_ink_without_a_bound_ends_at_the_clip() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut plain = Canvas::new();
    plain.draw_paint(&Paint::fill(Color::RED));
    let blur = MaskFilter::blur(BlurStyle::Normal, 30.0).expect("a positive sigma");
    let ink = Rect::from_ltrb(10.0, 10.0, 90.0, 90.0);
    let mut shadow = Canvas::new();
    shadow.draw_rect(ink, &Paint::fill(Color::RED).with_mask_filter(blur));
    let mut content = BoundaryContent::builder();
    let above = Matrix4::translation(100.0, 200.0, 0.0) * Matrix4::scaling(1.0, 0.1, 1.0);
    let clip = Rect::from_ltrb(0.0, 0.0, 100.0, 100.0);
    for (ordinal, effect) in (0..).zip([
        Effect::from(TransformLayer::at_rest(above)),
        Effect::from(ClipRectLayer::hard_edge(clip)),
    ]) {
        content.push_effect(effect, RenderId::new(2), ordinal);
    }
    for (owner, canvas) in (3..).zip([plain, shadow]) {
        let version = writer.next_content_version().expect("a version");
        let chunk = Chunk::new(RenderId::new(owner), 0, version, canvas.finish());
        content.chunk(Arc::new(chunk));
    }
    content.pop_effect();
    content.pop_effect();
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("two inks under a clip");
    owner
        .writer()
        .push(publish(root, BoundaryContent::builder().finish()));
    owner.apply(SURFACE).expect("they go");
    let kept = DamageRect::try_covering(Rect::from_ltrb(100.0, 200.0, 200.0, 210.0), SURFACE.size)
        .expect("finite")
        .expect("on the surface");
    assert_eq!(shown(owner.patch_damage()), [kept]);
}
