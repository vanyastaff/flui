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
use flui_painting::paint::{Clip, Paint};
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
    clipped: Clipped,
    turned: Turned,
}

impl Case {
    fn map(&self) -> Matrix4 {
        Matrix4::translation(300.0, 250.0, 0.0) * self.outer * self.inner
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
    // A bound a node stores takes the pixels above the node as no larger than its units.
    let zoom = |rng: &mut Rng| {
        let factor = between(rng, 1.0, 3.0);
        Matrix4::scaling(factor, factor, 1.0)
    };
    let turned = [
        Turned::InTheContent,
        Turned::AboveTheBoundary,
        Turned::InBoth,
    ][rng.below(3)];
    let any = stretch(rng) * turn(rng) * stretch(rng);
    let (inner, outer) = match turned {
        Turned::InTheContent => (any, Matrix4::IDENTITY),
        Turned::AboveTheBoundary => (Matrix4::IDENTITY, any),
        Turned::InBoth => (any, zoom(rng) * turn(rng)),
    };
    // What is left of a layer's clip is empty where the two are apart, and a stored bound
    // knows then how far a pixel reaches where nothing above its node turns or shrinks it.
    let clipped = if ink.intersect(&clip).is_some() && rng.below(2) == 0 {
        Clipped::ByALayer
    } else {
        Clipped::ByItsList
    };
    Case {
        clip,
        ink,
        inner,
        outer,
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

/// The pixels that show some of the ink through the clip, drawn as the renderer draws them: each
/// covers a part of the pixel, and it multiplies the two.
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
    let Some(near) = map
        .transform_rect(&case.clip)
        .expand(1.0)
        .intersect(&map.transform_rect(&case.ink).expand(1.0))
    else {
        return Vec::new();
    };
    let mut shown = Vec::new();
    let mut top = near.min.y.floor();
    while top < near.max.y {
        let mut left = near.min.x.floor();
        while left < near.max.x {
            let pixel = Rect::from_xywh(left, top, 1.0, 1.0);
            if area_in(clip, pixel) > 1e-6 && area_in(ink, pixel) > 1e-6 {
                shown.push(pixel);
            }
            left += 1.0;
        }
        top += 1.0;
    }
    shown
}

/// The content of the boundary that holds the ink: its part of the map, the clip where a layer
/// has it, and the ink.
fn content(case: &Case, version: ContentVersion) -> BoundaryContent {
    let mut canvas = Canvas::new();
    if case.clipped == Clipped::ByItsList {
        canvas.clip_rect(case.clip);
    }
    canvas.draw_rect(case.ink, &Paint::fill(Color::RED));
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
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(3),
        0,
        version,
        canvas.finish(),
    )));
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
/// that touches each beside a corner of it is lost.
pub(crate) fn a_pixel_that_shows_ink_through_a_clip_is_never_lost() {
    // The cases with such a pixel off the box the clip and the ink share.
    let mut beside = 0_u32;
    for round in 0..1_500_u64 {
        let seed = 0x9E37_79B9_7F4A_7C15 ^ (round + 1).wrapping_mul(0x2545_F491_4F6C_DD1D);
        let case = any_case(&mut Rng(seed));
        let pixels = pixels(&case);
        let shared = case.ink.intersect(&case.clip).unwrap_or(Rect::ZERO);
        let shared = case.map().transform_rect(&shared);
        beside += u32::from(pixels.iter().any(|at| shared.intersect(at).is_none()));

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
        writer.push(publish(node, content(&case, version)));
        owner.apply(SURFACE).expect("ink under a clip under a map");
        oracle.diff(owner.current());

        let mut writer = owner.writer();
        let version = writer.next_content_version().expect("a version");
        writer.push(publish(node, content(&case, version)));
        owner.apply(SURFACE).expect("the ink painted again");
        let damage = shown(owner.patch_damage());
        let diffed = shown(oracle.diff(owner.current()).0);
        let entries = content(&case, version).entries().len();
        for pixel in pixels {
            let name = format!("seed {seed:#x}: {case:?}, {pixel:?}");
            let at = DamageRect::try_covering(pixel, SURFACE.size)
                .expect("finite")
                .expect("on the surface");
            assert!(covered(&damage, at), "{name}, damaged {damage:?}");
            if case.clipped == Clipped::ByItsList {
                assert!(covered(&diffed, at), "{name}, a diff found {diffed:?}");
            }
            let version = owner.current();
            assert!(subtree_meets(version, pixel, node), "{name}, the boundary");
            for entry in 0..entries {
                let missed = version.subtree_cull(pixel).missed(address(node, entry));
                assert_eq!(missed, 0, "{name}, entry {entry} of the content");
            }
        }
    }
    assert!(beside > 100, "{beside} cases show ink beside the box");
}
