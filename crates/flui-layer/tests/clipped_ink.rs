//! A pixel shows ink through a clip wherever it touches both. The scene keeps less of the two
//! than that, a box of what they share, and no reader of it may lose such a pixel, however the
//! maps above turn or stretch the box (ADR-0304 §4).

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_layer::{
    BoundaryContent, Chunk, ClipRectLayer, ContentVersion, DamageRect, Effect, SceneOwner,
    TransformLayer,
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
/// boundary that holds it, or a part of it in each.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turned {
    InTheContent,
    AboveTheBoundary,
    InBoth,
}

/// One arrangement of ink under a clip under a map to the surface.
#[derive(Debug)]
struct Case {
    clip: Rect<f64>,
    ink: Rect<f64>,
    /// The part of the map in the content of the ink.
    inner: Matrix4,
    /// The part above the boundary that holds it.
    outer: Matrix4,
    /// How wide the ink is blurred, 0 for a sharp one.
    sigma: f64,
    clipped: Clipped,
    turned: Turned,
}

impl Case {
    fn map(&self) -> Matrix4 {
        Matrix4::translation(300.0, 250.0, 0.0) * self.outer * self.inner
    }

    /// Whether the first effect of the content turns a layer that clips sharp ink, with a map above
    /// that makes a unit less than a pixel somewhere: the cull asks about such an effect alone by a
    /// bound that keeps less than the whole clip, the same known gap.
    fn turns_a_clip_it_holds(&self) -> bool {
        let (along, across) = (self.inner.m[0].abs(), self.inner.m[1].abs());
        let [a, b, c, d] = [0, 1, 4, 5].map(|at| self.outer.m[at]);
        let (sum, area) = (a * a + b * b + c * c + d * d, (a * d - b * c).abs());
        // The square of the least stretch of the map above, its smaller singular value.
        let least = (sum - (sum * sum - 4.0 * area * area).max(0.0).sqrt()) / 2.0;
        self.clipped == Clipped::ByALayer
            && self.turned == Turned::InBoth
            && self.sigma == 0.0
            && along.min(across) > 1e-9 * along.max(across)
            && least < 1.0 - 1e-9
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
    ][rng.below(3)];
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
        Turned::InBoth if rng.below(2) == 0 => (stretch(rng), any),
        // A layer that clips under the turn is kept whole in the bound the node stores, whatever
        // stands above, and so is any clip that cuts a blur.
        Turned::InBoth if sigma > 0.0 || clipped == Clipped::ByALayer => {
            (any, stretch(rng) * turn(rng) * stretch(rng))
        }
        // Of a list's own clip the bound keeps what it shows of the ink, grown by a pixel as large
        // as a unit there: under a scale below 1 the pixel is larger, the known gap of docs/gaps.md
        // "A clip in a node's own content under an ancestor's scale below 1".
        Turned::InBoth => {
            let factor = between(rng, 1.0, 3.0);
            (any, Matrix4::scaling(factor, factor, 1.0) * turn(rng))
        }
    };
    Case {
        clip,
        ink,
        inner,
        outer,
        sigma,
        clipped,
        turned,
    }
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

/// How far `at` stands from `quad`, a convex polygon, 0 inside it.
fn distance_to(quad: [Point<f64>; 4], at: Point<f64>) -> f64 {
    let cross = |from: Point<f64>, to: Point<f64>, at: Point<f64>| {
        (to.x - from.x) * (at.y - from.y) - (to.y - from.y) * (at.x - from.x)
    };
    let sides = [0, 1, 2, 3].map(|side| (quad[side], quad[(side + 1) % 4]));
    let turns = sides.map(|(from, to)| cross(from, to, at));
    if turns.iter().all(|&turn| turn >= 0.0) || turns.iter().all(|&turn| turn <= 0.0) {
        return 0.0;
    }
    sides
        .map(|(from, to)| {
            let (along_x, along_y) = (to.x - from.x, to.y - from.y);
            let long = along_x * along_x + along_y * along_y;
            let part = ((at.x - from.x) * along_x + (at.y - from.y) * along_y) / long;
            let part = part.clamp(0.0, 1.0);
            (at.x - from.x - along_x * part).hypot(at.y - from.y - along_y * part)
        })
        .into_iter()
        .fold(f64::INFINITY, f64::min)
}

/// The pixels of the surface that show some of the ink through the clip, as the renderer draws
/// them: each covers a part of the pixel, and it multiplies the two. A blur is as wide along both
/// axes of the surface, three sigmas by the longer side the map makes of a unit.
fn pixels(case: &Case) -> Vec<Rect<f64>> {
    let map = case.map();
    let quad = |rect: Rect<f64>| {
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
    };
    let (clip, ink) = (quad(case.clip), quad(case.ink));
    let m = &map.m;
    let blurred = 3.0 * case.sigma * m[0].hypot(m[1]).max(m[4].hypot(m[5]));
    let window = Rect::from_ltrb(0.0, 0.0, 800.0, 600.0);
    let Some(near) = map
        .transform_rect(&case.clip)
        .expand(1.0)
        .intersect(&map.transform_rect(&case.ink).expand(1.0 + blurred))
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
            let inked = area_in(ink, pixel) > 1e-6 || distance_to(ink, pixel.center()) < blurred;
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
    if case.turned != Turned::AboveTheBoundary {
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
    let (mut beside, mut blurred) = (0_u32, 0_u32);
    // A layer that clips under a turn, a tenth of the size: a pixel is 14 units wide there, and one
    // six units from the corner of what the two share touches each beside it.
    let turned_and_shrunk = Case {
        clip: Rect::from_ltrb(0.0, 0.0, 100.0, 100.0),
        ink: Rect::from_ltrb(0.0, 90.0, 50.0, 200.0),
        inner: Matrix4::rotation_z(std::f64::consts::FRAC_PI_4),
        outer: Matrix4::scaling(0.1, 0.1, 1.0),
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
        outer: Matrix4::scaling(1.0, 0.7, 1.0) * Matrix4::rotation_z(-std::f64::consts::FRAC_PI_4),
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
        let off = u32::from(pixels.iter().any(|at| shared.intersect(at).is_none()));
        if case.sigma == 0.0 {
            beside += off;
        } else {
            blurred += off;
        }

        let mut owner = SceneOwner::new();
        let mut oracle = Oracle::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let node = writer.mint_node();
        let mut around = BoundaryContent::builder();
        let above = Matrix4::translation(300.0, 250.0, 0.0) * case.outer;
        let above = Effect::from(TransformLayer::at_rest(above));
        around.push_effect(above, RenderId::new(1), 0);
        around.slot(node);
        around.pop_effect();
        writer.push(publish(root, around.finish()));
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
            assert!(subtree_meets(version, pixel, node), "{name}, the boundary");
            for entry in usize::from(case.turns_a_clip_it_holds())..entries {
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
    assert!(
        beside > 100 && blurred > 100,
        "{beside} cases show ink beside the box, and {blurred} a blur"
    );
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
