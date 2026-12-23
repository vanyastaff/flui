//! Runs of draws joined past the runs they do not meet (ADR-0488): the pixels
//! of the recorded order, in fewer draw calls.

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{Image, Paint, Path, Shader, TileMode},
    styling::Color,
};

const SIDE: u32 = 128;

/// One opaque draw of whole pixels, so that a pixel holds the colour of the
/// last draw over it and nothing else.
#[derive(Clone, Copy, Debug)]
struct Draw {
    kind: Kind,
    x: u32,
    y: u32,
    /// The side of the square the draw fills, an even number.
    side: u32,
    color: [u8; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Rect,
    Image,
    /// The square without its top right quarter, which no analytic pipeline
    /// draws.
    Corner,
    /// A gradient between two equal colours.
    Gradient,
}

impl Draw {
    fn covers(self, x: u32, y: u32) -> bool {
        let (Some(x), Some(y)) = (x.checked_sub(self.x), y.checked_sub(self.y)) else {
            return false;
        };
        let cut = self.kind == Kind::Corner && x >= self.side / 2 && y < self.side / 2;
        x < self.side && y < self.side && !cut
    }

    fn paint(self, canvas: &mut Canvas) {
        let [red, green, blue] = self.color;
        let color = Color::rgb(red, green, blue);
        let (x, y, side) = (f64::from(self.x), f64::from(self.y), f64::from(self.side));
        let area = Rect::from_xywh(x, y, side, side);
        match self.kind {
            Kind::Rect => canvas.draw_rect(area, &Paint::fill(color)),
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
                    vec![color, color],
                    None,
                    TileMode::Clamp,
                );
                canvas.draw_rect(area, &Paint::fill(color).with_shader(shader));
            }
        }
    }
}

/// `count` draws of random kinds, places and colours, from `seed`.
fn random_draws(seed: u64, count: usize) -> Vec<Draw> {
    // xorshift64: the same scene on every run.
    let mut state = seed;
    let mut below = |bound: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % u64::from(bound)) as u32
    };
    (0..count)
        .map(|_| {
            let side = 2 * (2 + below(9));
            Draw {
                kind: match below(4) {
                    0 => Kind::Rect,
                    1 => Kind::Image,
                    2 => Kind::Corner,
                    _ => Kind::Gradient,
                },
                x: below(SIDE - side),
                y: below(SIDE - side),
                side,
                color: [below(256) as u8, below(256) as u8, below(256) as u8],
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

/// Rects, images, paths and gradients laid over each other at random read
/// back as the recorded order paints them, whichever of them were joined.
#[test]
fn overlapping_draws_of_every_kind_keep_paint_order() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    const DRAWS: usize = 80;
    let mut calls = 0;
    for seed in 1..=8_u64 {
        let draws = random_draws(seed, DRAWS);
        let scene = scene(|canvas| draws.iter().for_each(|draw| draw.paint(canvas)));
        let (pixels, took) = drawn(&renderer, &scene);
        calls += took;
        for y in 0..SIDE {
            for x in 0..SIDE {
                let Some(top) = draws.iter().rposition(|draw| draw.covers(x, y)) else {
                    continue;
                };
                let at = ((y * SIDE + x) * 4) as usize;
                assert_eq!(
                    pixels[at..at + 3],
                    draws[top].color,
                    "seed {seed}, pixel ({x}, {y}): draw {top}, {:?}, is on top",
                    draws[top],
                );
            }
        }
    }
    assert!(
        calls < 8 * DRAWS as u64 / 2,
        "{calls} calls for {} draws: few were joined, so the scenes tell little",
        8 * DRAWS
    );
}

/// A list whose rows each hold a card, a picture, an icon and a divider draws
/// each kind once, however many rows it has.
#[test]
fn rows_of_mixed_content_draw_each_kind_once() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let calls = [2_u32, 6].map(|rows| {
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
    assert_eq!(calls[0], calls[1], "two rows and six take the same calls");
}
