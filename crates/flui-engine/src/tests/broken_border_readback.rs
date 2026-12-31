//! What a border of dashes, of dots or in a gradient inks (ADR-0629).

use flui_foundation::geometry::{DevicePixelRatio, Point, Radius, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    BoxShape, Canvas,
    paint::Paint,
    styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, Color,
        DecorationPaintOptions, Gradient, LinearGradient, TableBorder,
    },
};

use crate::headless::HeadlessRenderer;

const SIZE: u32 = 96;

/// A border whose broken sides take the style it is given.
type OfStyle<'a> = &'a dyn Fn(BorderStyle) -> Border;

/// One pixel's red, green and blue over black.
type Rgb = [u8; 3];

/// Renders `paint` over black, scaled by `scale` and moved by `origin` device pixels on both axes.
fn render(
    renderer: &HeadlessRenderer,
    scale: f64,
    origin: f64,
    paint: impl FnOnce(&mut Canvas, DevicePixelRatio),
) -> Vec<Rgb> {
    let side = f64::from(SIZE);
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, side, side),
        &Paint::fill(Color::BLACK),
    );
    canvas.scale(scale, scale);
    canvas.translate(origin / scale, origin / scale);
    paint(
        &mut canvas,
        DevicePixelRatio::try_new(scale).expect("a ratio in range"),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let bytes = renderer
        .render_scene(&builder.build(), (SIZE, SIZE))
        .expect("the scene renders");
    bytes.chunks(4).map(|of| [of[0], of[1], of[2]]).collect()
}

fn decorated(
    renderer: &HeadlessRenderer,
    (scale, origin): (f64, f64),
    rect: Rect<f64>,
    decoration: &BoxDecoration,
) -> Vec<Rgb> {
    render(renderer, scale, origin, |canvas, ratio| {
        decoration.paint(canvas, rect, ratio, DecorationPaintOptions::default());
    })
}

fn side(width: f64, style: BorderStyle) -> BorderSide {
    BorderSide::new(Color::WHITE, width, style)
}

fn bordered(border: Border, radius: f64) -> BoxDecoration {
    BoxDecoration::new()
        .set_border(Some(border))
        .set_border_radius((radius > 0.0).then(|| BorderRadius::circular(radius)))
}

/// Asserts that `broken` inks a good part of what `solid` does, and no more of any pixel but by
/// `blend`.
fn assert_part_of(case: &str, broken: &[Rgb], solid: &[Rgb], blend: u8) {
    assert_no_more(case, broken, solid, blend);
    assert_a_good_part(case, broken, solid);
}

/// Asserts that `one` inks no pixel more than `whole` does but by `blend`.
fn assert_no_more(case: &str, one: &[Rgb], whole: &[Rgb], blend: u8) {
    for (index, (one, whole)) in one.iter().zip(whole).enumerate() {
        let at = (index as u32 % SIZE, index as u32 / SIZE);
        assert!(
            one[0] <= whole[0].saturating_add(blend),
            "{case}: {at:?} {one:?} {whole:?}"
        );
    }
}

/// Asserts that `broken` has the ink of a line with gaps about as long as its dashes, of the ink of
/// `solid`.
fn assert_a_good_part(case: &str, broken: &[Rgb], solid: &[Rgb]) {
    let sum = |pixels: &[Rgb]| pixels.iter().map(|[red, ..]| u64::from(*red)).sum::<u64>();
    let share = sum(broken) as f64 / sum(solid) as f64;
    assert!(
        (0.3..0.8).contains(&share),
        "{case}: {share} of the solid border"
    );
}

/// The dashes of straight sides cover whole rows and columns of pixels at any place of the box, as
/// the solid sides do, for boxes and the lines between the cells of a table.
///
/// Red-check: draw the line where it is recorded.
/// ```diff
/// src/record/batches/lines.rs
/// -        let placed = state.fit_edges(ink).ok()?.local();
/// +        let placed = ink;
/// ```
#[test]
fn straight_dashes_stand_where_the_solid_side_does() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rect = Rect::from_ltrb(4.1, 4.3, 40.7, 36.9);
    for scale in [1.25, 1.5, 2.0] {
        for origin in [0.0, 0.3, 0.75] {
            for style in [BorderStyle::Dashed, BorderStyle::Dotted] {
                let at = (scale, origin);
                let case = format!("{style:?} at {at:?}");
                let drawn = |style| {
                    let border = Border::all(side(2.0, style));
                    decorated(&renderer, at, rect, &bordered(border, 0.0))
                };
                assert_part_of(&case, &drawn(style), &drawn(BorderStyle::Solid), 2);
                let table = |style| {
                    render(&renderer, scale, origin, |canvas, ratio| {
                        let lines = TableBorder::all(side(2.0, style));
                        lines.paint(canvas, rect, &[15.3], &[17.2], ratio);
                    })
                };
                assert_part_of(&case, &table(style), &table(BorderStyle::Solid), 2);
            }
        }
    }
}

/// Dashes and dots stay in the band of a border whatever its corners are, one rounder than its line,
/// an oval one and one as high as the box among them, and whichever sides it has. A pixel is inked
/// once: the sides are half clear.
#[test]
fn a_broken_border_stays_in_its_band() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let side = |width, style| BorderSide::new(Color::WHITE.with_alpha(128), width, style);
    let rect = Rect::from_ltrb(6.0, 6.0, 86.0, 70.0);
    let round = BorderRadius::circular;
    let oval = BorderRadius {
        top_left: Radius::new(40.0, 10.0),
        top_right: Radius::new(12.0, 30.0),
        bottom_right: Radius::ZERO,
        bottom_left: Radius::new(20.0, 14.0),
    };
    let leaf = BorderRadius {
        top_left: Radius::circular(64.0),
        ..BorderRadius::ZERO
    };
    for style in [BorderStyle::Dashed, BorderStyle::Dotted] {
        let mixed = |style| {
            let solid = side(3.0, BorderStyle::Solid);
            Border::new(
                Some(side(3.0, style)),
                Some(solid),
                Some(side(3.0, style)),
                None,
            )
        };
        let all = |width| move |style| Border::all(side(width, style));
        let borders: [(&str, BorderRadius, OfStyle<'_>); 9] = [
            ("round", round(20.0), &all(3.0)),
            ("thick", round(12.0), &all(8.0)),
            ("rounder than its line", round(5.0), &all(12.0)),
            ("oval", oval, &all(4.0)),
            ("a leaf", leaf, &all(4.0)),
            (
                "four oval",
                BorderRadius::all(Radius::new(40.0, 10.0)),
                &all(8.0),
            ),
            ("outside", round(8.0), &|style| {
                Border::all(side(4.0, style).with_stroke_align(1.0))
            }),
            ("three square sides", BorderRadius::ZERO, &mixed),
            ("three round sides", round(14.0), &mixed),
        ];
        for (case, radius, border) in borders {
            let drawn = |border| {
                let decoration = BoxDecoration::new()
                    .set_border(Some(border))
                    .set_border_radius(Some(radius));
                decorated(&renderer, (1.0, 0.0), rect, &decoration)
            };
            let case = format!("{style:?} {case}");
            let broken = drawn(border(style));
            let solid = drawn(border(BorderStyle::Solid));
            // In an oval corner, and beside a side that is not there, a stroke is as wide as along its
            // side where the solid band is narrower: there the edge of the box alone bounds it.
            if case.contains("oval") || case.contains("three round") {
                let fill = BoxDecoration::with_color(Color::WHITE.with_alpha(128));
                let fill = fill.set_border_radius(Some(radius));
                let fill = decorated(&renderer, (1.0, 0.0), rect, &fill);
                assert_no_more(&case, &broken, &fill, 24);
            } else {
                assert_no_more(&case, &broken, &solid, 24);
            }
            assert_a_good_part(&case, &broken, &solid);
        }
    }
}

/// Where the round corner is as high as the box, the vertical side begins in the horizontal one's
/// corner, and the gap beside that corner's dash shows as whole as the others.
///
/// Red-check: the hidden end is counted in the pattern.
/// ```diff
/// /crates/flui-painting/src/styling/broken_border.rs
/// -            let hidden = cut.map_or(0.0, |(_, past)| past);
/// +            let hidden = cut.map_or(0.0, |(_, past)| past * 0.0);
/// ```
#[test]
fn the_gap_beside_a_corner_a_curve_goes_past_is_whole() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rect = Rect::from_ltrb(4.0, 4.0, 88.0, 88.0);
    let round = Radius::circular(84.0);
    let left = BorderRadius {
        top_left: round,
        ..BorderRadius::ZERO
    };
    let right = BorderRadius {
        top_right: round,
        ..BorderRadius::ZERO
    };
    for (case, radius, centre, turn) in [("left", left, 88.0, -1.0), ("right", right, 4.0, 1.0)] {
        let leaf = bordered(Border::all(side(4.0, BorderStyle::Dashed)), 0.0)
            .set_border_radius(Some(radius));
        let pixels = decorated(&renderer, (1.0, 0.0), rect, &leaf);
        // From within the horizontal side up along the middle of the band.
        let mut gaps: Vec<f64> = Vec::new();
        let mut was_inked = false;
        let step = 0.25;
        for index in 0..400 {
            let angle: f64 = (2.0 + f64::from(index) * step) / 82.0;
            let at = Point::new(
                centre + turn * 82.0 * angle.cos(),
                88.0 - 82.0 * angle.sin(),
            );
            let is_inked = pixels[at.y as usize * SIZE as usize + at.x as usize][0] > 127;
            if was_inked && !is_inked {
                gaps.push(0.0);
            }
            if !is_inked && let Some(gap) = gaps.last_mut() {
                *gap += step;
            }
            was_inked = is_inked;
        }
        assert!(
            gaps.len() > 4 && (gaps[0] - gaps[1]).abs() < 1.5,
            "{case}: {gaps:?}"
        );
    }
}

/// A round border of dashes stands where the solid one does at any place of the box: its straight
/// parts cover whole rows and columns, and no more than its corners blend.
///
/// Red-check: draw the contour where it is recorded.
/// ```diff
/// src/record/batches/shapes.rs
/// -                    rect: centre,
/// +                    rect: rrect.rect,
/// ```
#[test]
fn round_dashes_stand_where_the_solid_ring_does() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rect = Rect::from_ltrb(4.1, 4.3, 44.7, 38.9);
    for scale in [1.25, 1.5, 2.0] {
        for origin in [0.0, 0.3, 0.75] {
            for style in [BorderStyle::Dashed, BorderStyle::Dotted] {
                let at = (scale, origin);
                let drawn = |style| {
                    let border = Border::all(side(2.0, style));
                    decorated(&renderer, at, rect, &bordered(border, 8.0))
                };
                let solid = drawn(BorderStyle::Solid);
                assert_part_of(&format!("{style:?} at {at:?}"), &drawn(style), &solid, 48);
            }
        }
    }
}

/// A gradient on a circle whose sides differ stands about its fill, which is on no grid, and a
/// solid side in a gradient on the grid beside its dashed neighbours.
///
/// Red-check: the hole is an oval in the box of the inner edge.
/// ```diff
/// /crates/flui-painting/src/styling/box_decoration_paint.rs
/// -                outer.op(&Path::from_rrect(hole), PathOp::Difference)
/// +                outer.op(&Path::oval(hole.rect), PathOp::Difference)
/// ```
#[test]
fn a_gradient_stands_where_the_colours_do() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let white = || Gradient::Linear(LinearGradient::horizontal([Color::WHITE; 2]));
    let of = |style| {
        let sides = [side(2.0, style), side(4.0, BorderStyle::Solid)].map(Some);
        Border::new(sides[0], sides[1], sides[0], sides[1])
    };
    let circle = bordered(of(BorderStyle::Solid), 0.0)
        .set_color(Some(Color::rgb(0, 0, 90)))
        .set_shape(BoxShape::Circle);
    // The hole of a circle bordered on one side alone is no oval.
    let right = Some(side(10.0, BorderStyle::Solid));
    let crescent = circle
        .clone()
        .set_border(Some(Border::new(None, right, None, None)));
    let square = bordered(of(BorderStyle::Dashed), 0.0);
    let rect = Rect::from_ltrb(4.1, 4.3, 44.7, 38.9);
    for scale in [1.25, 1.5] {
        for origin in [0.0, 0.3, 0.75] {
            for (case, plain) in [
                ("circle", &circle),
                ("crescent", &crescent),
                ("square", &square),
            ] {
                let shaded = plain.clone().set_border_gradient(Some(white()));
                let plain = decorated(&renderer, (scale, origin), rect, plain);
                let shaded = decorated(&renderer, (scale, origin), rect, &shaded);
                for (index, (one, other)) in shaded.iter().zip(&plain).enumerate() {
                    // The two measure the ink of a curved edge apart, most where the band runs out.
                    let at = (index as u32 % SIZE, index as u32 / SIZE);
                    assert!(
                        one[0].abs_diff(other[0]) <= 60,
                        "{case} {scale} {origin}: {at:?} {one:?} {other:?}"
                    );
                }
            }
        }
    }
}

/// The dashes of a ring are alike, and so are its gaps, where it closes too.
#[test]
fn a_ring_of_dashes_has_no_seam() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rect = Rect::from_ltrb(4.0, 4.0, 91.0, 91.0);
    let ring =
        bordered(Border::all(side(5.0, BorderStyle::Dashed)), 0.0).set_shape(BoxShape::Circle);
    let pixels = decorated(&renderer, (1.0, 0.0), rect, &ring);
    let is_inked = |index: usize| {
        let angle = index as f64 * std::f64::consts::TAU / 720.0;
        let at = Point::new(47.5 + 41.0 * angle.cos(), 47.5 + 41.0 * angle.sin());
        pixels[at.y as usize * SIZE as usize + at.x as usize][0] > 127
    };
    let start = (1..720)
        .find(|&at| is_inked(at) && !is_inked(at - 1))
        .expect("a dash");
    let mut runs: Vec<(bool, u32)> = Vec::new();
    for index in start..start + 720 {
        let inked = is_inked(index % 720);
        match runs.last_mut() {
            Some((last, length)) if *last == inked => *length += 1,
            _ => runs.push((inked, 1)),
        }
    }
    for kind in [true, false] {
        let lengths = || {
            runs.iter()
                .filter(|(inked, _)| *inked == kind)
                .map(|(_, length)| *length)
        };
        let (least, most) = (lengths().min(), lengths().max());
        let spread = most.zip(least).map(|(most, least)| most - least);
        assert!(
            spread.is_some_and(|spread| spread <= 12),
            "inked {kind}: {runs:?}"
        );
    }
}

/// A gradient covers what the solid border does, goes from one side of the box to the other and is
/// drawn in every style.
#[test]
fn a_gradient_goes_across_the_whole_border() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rect = Rect::from_ltrb(8.0, 8.0, 88.0, 72.0);
    let gradient = || Gradient::Linear(LinearGradient::horizontal([Color::RED, Color::BLUE]));
    let open = |style| {
        Border::new(
            Some(side(4.0, style)),
            None,
            Some(side(6.0, style)),
            Some(side(5.0, style)),
        )
    };
    for style in [BorderStyle::Solid, BorderStyle::Dashed, BorderStyle::Dotted] {
        let all = |radius| bordered(Border::all(side(4.0, style)), radius);
        for (case, plain) in [
            ("square", all(0.0)),
            ("round", all(16.0)),
            ("circle", all(0.0).set_shape(BoxShape::Circle)),
            ("open", bordered(open(style), 0.0)),
            ("open and round", bordered(open(style), 12.0)),
        ] {
            let case = format!("{style:?} {case}");
            let white = decorated(&renderer, (1.0, 0.0), rect, &plain);
            let shaded = plain.set_border_gradient(Some(gradient()));
            let shaded = decorated(&renderer, (1.0, 0.0), rect, &shaded);
            let mut ends = [(f64::MAX, [0; 3]), (f64::MIN, [0; 3])];
            for (index, (color, white)) in shaded.iter().zip(&white).enumerate() {
                let at = (index as u32 % SIZE, index as u32 / SIZE);
                let ink = color.iter().copied().max().unwrap_or(0);
                let is_covered = match white[0] {
                    0 => ink <= 16,
                    255 => ink > 120,
                    _ => true,
                };
                assert!(is_covered, "{case}: {at:?} {color:?} {white:?}");
                if white[0] == 255 {
                    let x = f64::from(at.0);
                    if x < ends[0].0 {
                        ends[0] = (x, *color);
                    }
                    if x > ends[1].0 {
                        ends[1] = (x, *color);
                    }
                }
            }
            let [(_, first), (_, last)] = ends;
            let is_red = first[0] > 150 && first[0] > first[2] + 60;
            let is_blue = last[2] > 150 && last[2] > last[0] + 60;
            assert!(is_red && is_blue, "{case}: {ends:?}");
        }
    }
}
