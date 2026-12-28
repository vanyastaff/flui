//! A path filled or stroked in a gradient, drawn as tiles or from triangles at
//! the frame's own route (ADR-0512, ADR-0515): the colours of the gradient's
//! rectangle under the coverage of the path's solid fill, whatever the kind,
//! the transform and the segment, in a recording kept between frames too.

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{Layer, LayerTree, PictureLayer, Scene, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{BlendMode, Paint, Path, PathFillType, Shader, StrokeCap, StrokeJoin, TileMode},
    styling::{Color, ColorRamp},
};

use super::path_tiles_readback::{Bench, SIZE, polygon};
use crate::{
    painter::FramePainter,
    record::batches::{FillRoute, MAX_GRADIENT_STOPS},
};

const RAMP: [Color; 4] = [
    Color::rgb(230, 30, 40),
    Color::rgba(20, 210, 90, 160),
    Color::rgb(30, 60, 240),
    Color::rgb(250, 220, 30),
];

/// A gradient of each kind and tile mode around the middle of the target.
fn gradients() -> [(&'static str, Shader); 6] {
    let middle = Offset::new(61.0, 66.0);
    let linear = |tile_mode| {
        Shader::linear_gradient(
            Offset::new(30.0, 41.0),
            Offset::new(75.0, 58.0),
            RAMP,
            tile_mode,
        )
    };
    [
        ("linear", linear(TileMode::Clamp)),
        ("linear, repeated", linear(TileMode::Repeat)),
        ("linear, cut off", linear(TileMode::Decal)),
        (
            "radial, mirrored",
            Shader::radial_gradient(middle, 23.0, RAMP, TileMode::Mirror, None, None),
        ),
        (
            "radial with a focal circle",
            Shader::radial_gradient(
                middle,
                40.0,
                RAMP,
                TileMode::Clamp,
                Some(Offset::new(70.0, 60.0)),
                Some(4.0),
            ),
        ),
        (
            "sweep",
            Shader::sweep_gradient(middle, RAMP, TileMode::Clamp, 0.4, 5.9),
        ),
    ]
}

/// A star whose tips reach 46 from `(cx, cy)`.
pub(super) fn star(cx: f64, cy: f64) -> Path {
    let corners: Vec<(f64, f64)> = (0..14)
        .map(|corner| {
            let angle = f64::from(corner) * std::f64::consts::PI / 7.0;
            let radius = if corner % 2 == 0 { 46.0 } else { 24.0 };
            (cx + radius * angle.cos(), cy + radius * angle.sin())
        })
        .collect();
    polygon(&corners, PathFillType::NonZero)
}

pub(super) fn stroke(width: f64) -> Paint {
    Paint::stroke(Color::WHITE, width)
        .with_stroke_cap(StrokeCap::Round)
        .with_stroke_join(StrokeJoin::Round)
}

/// The most a channel of `drawn` is away from `ink` under the coverage `share`
/// holds, over every pixel, and how many pixels `share` covers. A pixel where
/// the colour jumps may be on either side of the jump: which one is a matter of
/// how the place was rounded.
pub(super) fn worst(drawn: &[[u8; 4]], ink: &[[u8; 4]], share: &[[u8; 4]]) -> (f32, usize) {
    let apart = |one: [u8; 4], other: [u8; 4]| {
        (0..4).any(|channel| one[channel].abs_diff(other[channel]) > JUMP)
    };
    let mut covered = 0;
    let mut worst = 0.0_f32;
    for (at, share) in share.iter().map(|share| f32::from(share[3])).enumerate() {
        covered += usize::from(share > 0.0);
        let away = |ink: [u8; 4]| {
            (0..4)
                .map(|channel| {
                    let expected = f32::from(ink[channel]) * share / 255.0;
                    (f32::from(drawn[at][channel]) - expected).abs()
                })
                .fold(0.0_f32, f32::max)
        };
        let row = SIZE as usize;
        let beside = [
            at.checked_sub(row),
            at.checked_sub(1),
            Some(at + 1),
            Some(at + row),
        ];
        let nearest = beside
            .into_iter()
            .flatten()
            .filter_map(|beside| ink.get(beside))
            .filter(|&&beside| apart(beside, ink[at]))
            .map(|&beside| (away(beside) - STEP).max(0.0))
            .fold(away(ink[at]), f32::min);
        worst = worst.max(nearest);
    }
    (worst, covered)
}

/// Rounding of the two images the expected one is made of, and the dither.
pub(super) const NEAR: f32 = 2.5;

/// More than the gradients here change from a pixel to the next, but where one
/// begins again or is cut off.
const JUMP: u8 = 60;
/// The most they change from a pixel to the next elsewhere.
const STEP: f32 = 25.0;

/// The gradient a path is filled with is the one its rectangle shows, and its
/// edges are those of the same path in white, by tiles and from triangles,
/// under a turn, an uneven scale and a shift.
#[test]
fn a_path_in_a_gradient_is_its_solid_self_in_the_colours_of_the_rectangle() {
    let Some(mut bench) = Bench::new("gradient tiles") else {
        return;
    };
    let star = star(64.0, 64.0);
    let everywhere = Rect::from_ltrb(-400.0, -400.0, 500.0, 500.0);
    let placed = |painter: &mut FramePainter, turned: bool, path: &Path, paint: &Paint| {
        painter.save();
        if turned {
            // Puts the middle of the gradients at a corner of four pixels, not at a centre, where the
            // sweep turns by more than a rounding of the place leaves alone.
            painter.translate(Offset::new(70.8, 59.1));
            painter.rotate(0.7);
            painter.scale(1.2, 0.8);
            painter.translate(Offset::new(-64.0, -64.0));
        }
        painter.draw_path(path, paint);
        painter.restore();
    };
    let mut rectangle = Path::new();
    rectangle.add_rect(everywhere);
    for (name, shader) in gradients() {
        for turned in [false, true] {
            let ink = Paint::fill(Color::WHITE).with_shader(shader.clone());
            let (_, ink) = bench.frame(|painter| placed(painter, turned, &rectangle, &ink));
            for paint in [Paint::fill(Color::WHITE), stroke(7.0)] {
                for route in [FillRoute::Tiles, FillRoute::Triangles] {
                    let what = format!("{name}, {:?}, turned: {turned}, {route:?}", paint.style);
                    bench.painter.follow_fills(Some(route));
                    let (_, share) = bench.frame(|painter| placed(painter, turned, &star, &paint));
                    let shaded = paint.clone().with_shader(shader.clone());
                    bench.painter.follow_fills(Some(route));
                    let (work, drawn) =
                        bench.frame(|painter| placed(painter, turned, &star, &shaded));
                    let passes = u64::from(route == FillRoute::Triangles);
                    assert_eq!(work.multisample_passes, passes, "{what}");
                    let (worst, covered) = worst(&drawn, &ink, &share);
                    assert!(covered > 1500, "{what}: {covered} pixels");
                    assert!(worst <= NEAR, "{what}: {worst} away");
                }
            }
        }
    }
}

/// Copies of a shape in gradients of their own are one draw, of one colour and
/// in a gradient two, and what a gradient lets through shows what is below it.
#[test]
fn copies_in_different_gradients_are_one_draw() {
    let Some(mut bench) = Bench::new("copies in gradients") else {
        return;
    };
    let wedge = polygon(
        &[(2.0, 2.0), (28.0, 6.0), (10.0, 27.0)],
        PathFillType::NonZero,
    );
    let ink = |copy: u8| {
        Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
            Offset::new(2.0, 2.0),
            Offset::new(28.0, 27.0),
            [
                Color::rgb(copy * 15, 250, 10),
                Color::rgb(40, copy * 15, 200),
            ],
            TileMode::Clamp,
        ))
    };
    let frame = |painter: &mut FramePainter, paint: &dyn Fn(u8) -> Paint| {
        for copy in 0..16_u8 {
            painter.save();
            painter.translate(Offset::new(
                f64::from(copy % 4) * 31.3,
                f64::from(copy / 4) * 30.7,
            ));
            painter.draw_path(&wedge, &paint(copy));
            painter.restore();
        }
    };
    for route in [FillRoute::Tiles, FillRoute::Triangles] {
        bench.painter.follow_fills(Some(route));
        let (work, drawn) = bench.frame(|painter| frame(painter, &ink));
        assert_eq!(work.draws, 1, "{route:?}: {work:?}");
        bench.painter.follow_fills(Some(route));
        let (_, share) = bench.frame(|painter| frame(painter, &|_| Paint::fill(Color::WHITE)));
        let (_, inks) = bench.frame(|painter| {
            for copy in 0..16_u8 {
                let at = Offset::new(f64::from(copy % 4) * 31.3, f64::from(copy / 4) * 30.7);
                painter.save();
                painter.translate(at);
                painter.draw_rect(Rect::from_ltrb(1.0, 1.0, 29.0, 28.0), &ink(copy));
                painter.restore();
            }
        });
        let (worst, covered) = worst(&drawn, &inks, &share);
        assert!(covered > 4000, "{route:?}: {covered} pixels");
        assert!(worst <= NEAR, "{route:?}: {worst} away");

        bench.painter.follow_fills(Some(route));
        let (work, _) = bench.frame(|painter| {
            frame(painter, &|copy| {
                if copy < 8 {
                    ink(copy)
                } else {
                    Paint::fill(Color::RED)
                }
            });
        });
        assert_eq!(work.draws, 2, "{route:?}: {work:?}");
    }
}

/// A shader of one colour is that colour, its alpha included, as a paint is.
#[test]
fn a_solid_shader_is_drawn_as_its_colour() {
    let Some(mut bench) = Bench::new("a solid shader over a path") else {
        return;
    };
    let color = Color::rgba(200, 90, 30, 140);
    let star = star(64.0, 64.0);
    let (_, plain) = bench.frame(|painter| painter.draw_path(&star, &Paint::fill(color)));
    let shaded = Paint::fill(Color::BLACK).with_shader(Shader::solid(color));
    let (work, drawn) = bench.frame(|painter| painter.draw_path(&star, &shaded));
    assert_eq!(work.multisample_passes, 0);
    assert_eq!(drawn, plain);
}

/// A gradient in a mode tiles have no pipeline for is drawn from triangles of
/// its own, in the same colours.
#[test]
fn a_gradient_in_another_mode_keeps_its_colours() {
    let Some(mut bench) = Bench::new("a gradient in another mode") else {
        return;
    };
    let star = star(64.0, 64.0);
    let (_, shader) = gradients()[0].clone();
    let over = Paint::fill(Color::WHITE).with_shader(shader);
    let (_, expected) = bench.frame(|painter| painter.draw_path(&star, &over));
    let under = over.with_blend_mode(BlendMode::DstOver);
    let (work, drawn) = bench.frame(|painter| painter.draw_path(&star, &under));
    assert_eq!(work.multisample_passes, 1, "{work:?}");
    let inside = |pixels: &[[u8; 4]]| pixels[(64 * SIZE + 64) as usize];
    for channel in 0..4 {
        assert!(inside(&drawn)[channel].abs_diff(inside(&expected)[channel]) <= 2);
    }
    assert!(inside(&drawn)[3] > 100);
}

/// The stops of the gradients in a segment begin where those of the segments
/// before it end, and a gradient in a recording kept from an earlier frame
/// follows its stops to where they lie in this one.
#[test]
fn a_gradient_finds_its_stops_after_those_drawn_before() {
    let Some(mut bench) = Bench::new("gradients in later segments") else {
        return;
    };
    let shape = polygon(
        &[(40.0, 64.0), (120.0, 40.0), (100.0, 120.0)],
        PathFillType::NonZero,
    );
    let casts = polygon(
        &[(4.0, 14.0), (24.0, 14.0), (4.0, 24.0)],
        PathFillType::NonZero,
    );
    let (_, shader) = gradients()[3].clone();
    let ink = Paint::fill(Color::WHITE).with_shader(shader);
    // `count` gradients of two stops and more, and for an odd count a shadow,
    // which ends the segment.
    let draw_before = |painter: &mut FramePainter, count: u8| {
        for at in 0..count {
            let x = f64::from(at) * 9.0;
            let colors = (0..at + 2).map(|stop| Color::rgb(stop * 20, 90, 7));
            painter.draw_rect(
                Rect::from_ltrb(x, 0.0, x + 8.0, 8.0),
                &Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
                    Offset::new(x, 0.0),
                    Offset::new(x + 8.0, 0.0),
                    ColorRamp::try_even(colors).expect("colours"),
                    TileMode::Clamp,
                )),
            );
        }
        if count % 2 == 1 {
            painter.draw_shadow(&casts, Color::BLACK, 2.0);
        }
    };
    let mut canvas = Canvas::new();
    canvas.draw_path(&shape, &ink);
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
    let scene = Scene::new(tree);
    for route in [FillRoute::Tiles, FillRoute::Triangles] {
        bench.painter.follow_fills(Some(route));
        let (_, alone) = bench.frame(|painter| painter.draw_path(&shape, &ink));
        let mut hits = 0;
        for before in [0, 0, 0, 0, 1, 2, 3, 6, 7, 0] {
            bench.painter.follow_fills(Some(route));
            let (_, pixels) = bench.frame(|painter| {
                draw_before(painter, before);
                let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
                hits += crate::layers::recorder::record_scene(
                    scene.version(),
                    None,
                    crate::record::cache::CachePolicy::Enabled,
                    &mut dispatcher,
                )
                .expect("scene records")
                .recording_cache_hits;
            });
            let below = (38 * SIZE) as usize;
            assert!(
                pixels[below..] == alone[below..],
                "{route:?}: after {before} gradients"
            );
        }
        assert!(hits >= 7, "{route:?}: the recording was kept {hits} times");
    }
}

/// A gradient of more stops than one may have refuses the frame, over a path as
/// over any other shape.
#[test]
fn a_gradient_of_too_many_stops_refuses_the_frame() {
    let Some(mut bench) = Bench::new("a gradient of too many stops") else {
        return;
    };
    let colors = std::iter::repeat_n(Color::RED, MAX_GRADIENT_STOPS + 1);
    let endless = Shader::linear_gradient(
        Offset::ZERO,
        Offset::new(10.0, 0.0),
        ColorRamp::try_even(colors).expect("colours"),
        TileMode::Clamp,
    );
    let paint = Paint::fill(Color::WHITE).with_shader(endless);
    let star = star(64.0, 64.0);
    let refused = bench.try_frame(|painter| painter.draw_path(&star, &paint));
    assert!(refused.is_err());
}
