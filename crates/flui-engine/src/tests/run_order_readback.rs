//! Runs of draws joined past the runs they do not meet (ADR-0488): the pixels
//! of the recorded order, in fewer draw calls, by the pass that tests depth and
//! by the one that does not (ADR-0427 §3).

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
use flui_painting::{
    BlurSigma, BoxShadowSide, Canvas,
    paint::{Image, Paint, Path, Shader, TileMode},
    styling::Color,
};

const SIDE: u32 = 128;

/// The corner radius of a rounded draw and of a rounded clip.
const RADIUS: u32 = 2;

/// One opaque draw on whole pixels, so that a pixel inside it holds the colour
/// of the last draw over it and nothing else.
#[derive(Clone, Copy, Debug)]
struct Draw {
    kind: Kind,
    x: u32,
    y: u32,
    /// The side of the square the draw fills, an even number.
    side: u32,
    color: [u8; 3],
    clip: Option<ClipTo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Rect,
    /// The square with corners of [`RADIUS`].
    Rounded,
    /// The largest circle in the square.
    Circle,
    /// The outer shadow of the square, blurred by half a pixel.
    Shadow,
    /// A gradient between two equal colours.
    Gradient,
    Image,
    /// The square without its top right quarter, which no analytic pipeline
    /// draws.
    Corner,
}

/// What cuts a draw: a square on whole pixels.
#[derive(Clone, Copy, Debug)]
struct ClipTo {
    x: u32,
    y: u32,
    side: u32,
    /// Whether its corners have [`RADIUS`].
    rounded: bool,
}

/// Whether the square at `(x, y)` with corners of [`RADIUS`] holds a pixel,
/// `None` in the square of a corner.
fn rounded_holds((x, y, side): (u32, u32, u32), at: (u32, u32)) -> Option<bool> {
    let (Some(x), Some(y)) = (at.0.checked_sub(x), at.1.checked_sub(y)) else {
        return Some(false);
    };
    if x >= side || y >= side {
        return Some(false);
    }
    let in_a_corner = |along: u32| along < RADIUS || along >= side - RADIUS;
    (!in_a_corner(x) || !in_a_corner(y)).then_some(true)
}

impl Draw {
    /// Whether the draw fills the pixel at `(x, y)`, `None` where an edge may
    /// cover a part of it.
    fn covers(self, x: u32, y: u32) -> Option<bool> {
        let clipped = self.clip.map_or(Some(true), |clip| {
            let square = (clip.x, clip.y, clip.side);
            if clip.rounded {
                return rounded_holds(square, (x, y));
            }
            Some(square_holds(square, (x, y)))
        });
        let square = (self.x, self.y, self.side);
        let filled = match self.kind {
            Kind::Rect | Kind::Gradient | Kind::Image => Some(square_holds(square, (x, y))),
            Kind::Rounded => rounded_holds(square, (x, y)),
            Kind::Corner => {
                let half = self.side / 2;
                let cut = square_holds((self.x + half, self.y, half), (x, y));
                Some(square_holds(square, (x, y)) && !cut)
            }
            Kind::Circle => {
                let half = f64::from(self.side) / 2.0;
                let from = |origin: u32, at: u32| f64::from(at) + 0.5 - f64::from(origin) - half;
                let from_edge = from(self.x, x).hypot(from(self.y, y)) - half;
                (from_edge.abs() > 1.5).then_some(from_edge < 0.0)
            }
            Kind::Shadow => {
                // Four deviations on either side of the edge.
                let inside = |origin: u32, at: u32| {
                    let (at, origin) = (f64::from(at) + 0.5, f64::from(origin));
                    (at - origin).min(origin + f64::from(self.side) - at)
                };
                let inside = inside(self.x, x).min(inside(self.y, y));
                (inside.abs() > 2.0).then_some(inside > 0.0)
            }
        };
        match (clipped, filled) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        }
    }

    fn paint(self, canvas: &mut Canvas) {
        canvas.save();
        if let Some(clip) = self.clip {
            let [x, y, side] = [clip.x, clip.y, clip.side].map(f64::from);
            let area = Rect::from_xywh(x, y, side, side);
            if clip.rounded {
                canvas.clip_rrect(RRect::from_rect_circular(area, f64::from(RADIUS)));
            } else {
                canvas.clip_rect(area);
            }
        }
        self.fill(canvas);
        canvas.restore();
    }

    fn fill(self, canvas: &mut Canvas) {
        let [red, green, blue] = self.color;
        let color = Color::rgb(red, green, blue);
        let (x, y, side) = (f64::from(self.x), f64::from(self.y), f64::from(self.side));
        let area = Rect::from_xywh(x, y, side, side);
        match self.kind {
            Kind::Rect => canvas.draw_rect(area, &Paint::fill(color)),
            Kind::Rounded => canvas.draw_rrect(
                RRect::from_rect_circular(area, f64::from(RADIUS)),
                &Paint::fill(color),
            ),
            Kind::Circle => canvas.draw_circle(area.center(), side / 2.0, &Paint::fill(color)),
            Kind::Shadow => canvas.draw_box_shadow(
                RRect::from_rect_circular(area, 0.0),
                BoxShadowSide::Outer,
                Offset::ZERO,
                BlurSigma::try_new(0.5).expect("half a pixel"),
                color,
            ),
            Kind::Image => {
                let texels = [red, green, blue, 255].repeat(4);
                canvas.draw_image(Image::from_rgba8(2, 2, texels), area, None);
            }
            Kind::Corner => {
                let mut path = Path::new();
                path.move_to(Point::new(x, y));
                path.line_to(Point::new(x + side / 2.0, y));
                path.line_to(Point::new(x + side / 2.0, y + side / 2.0));
                path.line_to(Point::new(x + side, y + side / 2.0));
                path.line_to(Point::new(x + side, y + side));
                path.line_to(Point::new(x, y + side));
                path.close();
                canvas.draw_path(&path, &Paint::fill(color));
            }
            Kind::Gradient => {
                let shader = Shader::linear_gradient(
                    Offset::new(x, y),
                    Offset::new(x + side, y),
                    [color, color],
                    TileMode::Clamp,
                );
                canvas.draw_rect(area, &Paint::fill(color).with_shader(shader));
            }
        }
    }
}

fn square_holds((x, y, side): (u32, u32, u32), at: (u32, u32)) -> bool {
    (x..x + side).contains(&at.0) && (y..y + side).contains(&at.1)
}

/// `count` draws of random `kinds`, places, colours and clips, from `seed`. A
/// draw has no clip, or one of four rectangles, or, where its kind has a slot
/// in every pass, a rounded clip of its own.
fn random_draws(seed: u64, count: usize, kinds: &[Kind]) -> Vec<Draw> {
    let mut numbers = crate::tests::support::Numbers::new(seed);
    let mut below = |bound| numbers.below(bound);
    (0..count)
        .map(|_| {
            let side = 2 * (3 + below(4));
            let kind = kinds[below(kinds.len() as u32) as usize];
            let (x, y) = (below(SIDE - side), below(SIDE - side));
            let clip = match below(4) {
                0 => None,
                1 if matches!(kind, Kind::Rect | Kind::Rounded) => Some(ClipTo {
                    x: x.saturating_sub(below(4)),
                    y: y + below(4),
                    side: side - 2,
                    rounded: true,
                }),
                _ => Some(ClipTo {
                    x: 8 + 32 * below(2),
                    y: 8 + 16 * below(2),
                    side: 80,
                    rounded: false,
                }),
            };
            Draw {
                kind,
                x,
                y,
                side,
                color: [below(256) as u8, below(256) as u8, below(256) as u8],
                clip,
            }
        })
        .collect()
}

fn scene(paint: impl FnOnce(&mut Canvas)) -> Scene {
    let mut canvas = Canvas::new();
    paint(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The pixels of `scene` and the draw calls it took.
fn drawn(renderer: &crate::headless::HeadlessRenderer, scene: &Scene) -> (Vec<u8>, u64) {
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("a capture is allocated");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture.render_scene(scene).expect("the scene renders");
    let pixels = capture.read_rgba().expect("the surface reads back");
    (pixels, capture.counters().gpu.draws)
}

/// Draws laid over each other at random, under no clip, a rectangle or a
/// rounded one, read back as the recorded order paints them, whichever of them
/// were joined: those every kind of which has a compact pipeline, drawn against
/// the depth of the opaque rectangles, and those with a path or a picture among them, whose boxes
/// are too small to send them there (`among_occluders.rs` draws the same with large ones).
///
/// Red-check: with an opaque rectangle left whole by its scissor (`lay_out`),
/// some pixel is another draw's.
/// ```diff
/// src/replay/flush/early_z/layout.rs
/// -                    if let Some(bounds) = cut_by_scissor(rect.bounds, scissor, origin) {
/// -                        self.add_opaque(bounds, rect, depth_z);
/// -                    }
/// +                    self.add_opaque(rect.bounds, rect, depth_z);
/// ```
/// Red-check: with a run moved past one it meets (`apart_since`), some pixel is
/// another draw's.
/// ```diff
/// src/record/run_order.rs
/// -                    || (self.ordered_runs[at * BLOCK..end].iter()).all(|ordered_run| {
/// -                        ordered_run.place <= place || !ordered_run.ink.meets(ink)
/// -                    })
/// +                .all(|_| true)
/// ```
/// Red-check: with the scissor of a circle left out, some pixel is another draw's.
/// ```diff
/// src/record/batches/shapes.rs
///              &mut target.segment.rect_scissors,
/// -            state.current_scissor(),
/// +            None,
/// ```
#[test]
fn overlapping_draws_of_every_kind_keep_paint_order() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    const DRAWS: usize = 60;
    const SEEDS: u64 = 8;
    let every = [
        Kind::Rect,
        Kind::Rounded,
        Kind::Circle,
        Kind::Shadow,
        Kind::Gradient,
        Kind::Image,
        Kind::Corner,
    ];
    let compact = &every[..5];
    let opaque = &every[..2];
    for (kinds, most) in [(&every[..], 430), (compact, 300), (opaque, 2 * SEEDS)] {
        let mut calls = 0;
        // A path takes four samples, and Mesa's software device draws half a
        // pixel past the left and the top of a scissor then.
        let four_samples = kinds.contains(&Kind::Corner);
        for seed in 1..=SEEDS {
            let draws = random_draws(seed, DRAWS, kinds);
            let scene = scene(|canvas| draws.iter().for_each(|draw| draw.paint(canvas)));
            let (pixels, took) = drawn(&renderer, &scene);
            calls += took;
            let mut told = 0;
            for y in 0..SIDE {
                for x in 0..SIDE {
                    if four_samples && ([7, 39].contains(&x) || [7, 23].contains(&y)) {
                        continue;
                    }
                    let top = draws
                        .iter()
                        .rev()
                        .find(|draw| draw.covers(x, y) != Some(false));
                    let Some(top) = top.filter(|top| top.covers(x, y) == Some(true)) else {
                        continue;
                    };
                    told += 1;
                    let at = ((y * SIDE + x) * 4) as usize;
                    let pixel = &pixels[at..at + 3];
                    // A shadow falls a level short of its colour.
                    assert!(
                        pixel
                            .iter()
                            .zip(top.color)
                            .all(|(is, want)| is.abs_diff(want) <= 1),
                        "{kinds:?}, seed {seed}, pixel ({x}, {y}) is {pixel:?}, on top is {top:?}",
                    );
                }
            }
            assert!(
                told > SIDE * SIDE / 16,
                "{told} pixels of seed {seed} tell a draw"
            );
        }
        assert!(
            calls <= most,
            "{calls} calls for {} draws of {kinds:?}: few were joined",
            SEEDS as usize * DRAWS
        );
    }
}

/// A list whose rows each hold a card, a picture, an icon and a divider draws
/// each kind once, however many rows it has: from four on their cards hide enough for a pass with
/// occluders, whose rectangles are one more call.
#[test]
fn rows_of_mixed_content_draw_each_kind_once() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let calls = [4_u32, 6].map(|rows| {
        let picture = Image::from_rgba8(2, 2, vec![200; 16]);
        let scene = scene(|canvas| {
            for row in 0..rows {
                let y = 2.0 + f64::from(row) * 20.0;
                canvas.draw_rrect(
                    RRect::from_rect_circular(Rect::from_xywh(2.0, y, 120.0, 16.0), 4.0),
                    &Paint::fill(Color::rgb(230, 230, 240)),
                );
                canvas.draw_image(
                    picture.clone(),
                    Rect::from_xywh(6.0, y + 2.0, 12.0, 12.0),
                    None,
                );
                let mut icon = Path::new();
                icon.move_to(Point::new(100.0, y + 2.0));
                icon.line_to(Point::new(112.0, y + 8.0));
                icon.line_to(Point::new(100.0, y + 14.0));
                icon.close();
                canvas.draw_path(&icon, &Paint::fill(Color::rgb(90, 90, 90)));
                canvas.draw_rect(
                    Rect::from_xywh(2.0, y + 17.0, 120.0, 1.0),
                    &Paint::fill(Color::rgb(200, 200, 200)),
                );
            }
        });
        drawn(&renderer, &scene).1
    });
    assert_eq!(calls[0], calls[1], "four rows and six take the same calls");
}

/// Rows of a shadow, a card with a circle, which is a rounded box as it is, and a gradient on a page draw each kind
/// once, in no clip and in the viewport of a list, which cuts every one of them:
/// the scissor is the draws' own and keeps no run of them apart. Where each row
/// has a clip of its own, a shadow that reaches past it takes a call a row, and the other kinds
/// and the page still one.
///
/// Red-check: with runs joined under one clip chain alone (`cut_alike`), the
/// clipped rows take a call a kind and row.
/// ```diff
/// src/record/run_order.rs
/// -        [false, false] => true,
/// +        [false, false] => last.clip == next.clip,
/// ```
#[test]
fn rows_under_a_viewport_clip_draw_each_kind_once() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    #[derive(Clone, Copy, Debug)]
    enum Clipped {
        Nothing,
        List,
        EachRow,
    }
    let calls = |clipped: Clipped, rows: u32| {
        let scene = scene(|canvas| {
            let page = f64::from(SIDE);
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, page, page),
                &Paint::fill(Color::rgb(238, 240, 244)),
            );
            canvas.save();
            if matches!(clipped, Clipped::List) {
                canvas.clip_rect(Rect::from_xywh(4.0, 4.0, 120.0, 120.0));
            }
            for row in 0..rows {
                let y = f64::from(row) * 20.0;
                canvas.save();
                if matches!(clipped, Clipped::EachRow) {
                    canvas.clip_rect(Rect::from_xywh(4.0, y, 120.0, 19.0));
                }
                for kind in [Kind::Shadow, Kind::Rounded, Kind::Circle, Kind::Gradient] {
                    let place = match kind {
                        Kind::Circle => 40,
                        Kind::Gradient => 60,
                        _ => 8,
                    };
                    let draw = Draw {
                        kind,
                        x: place,
                        y: row * 20 + 2,
                        side: 14,
                        color: [200, 90, 90],
                        clip: None,
                    };
                    draw.paint(canvas);
                }
                canvas.restore();
            }
            canvas.restore();
        });
        drawn(&renderer, &scene).1
    };
    for (clipped, rows, want) in [
        (Clipped::Nothing, 2, 4),
        (Clipped::Nothing, 6, 4),
        (Clipped::List, 2, 4),
        (Clipped::List, 6, 4),
        (Clipped::EachRow, 6, 3 + 6),
    ] {
        assert_eq!(
            calls(clipped, rows),
            want,
            "{rows} rows, clipped: {clipped:?}"
        );
    }
}
