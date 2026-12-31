//! What a border of dashes, of dots or in a gradient inks (ADR-0628).

use flui_foundation::geometry::{DevicePixelRatio, Point, Rect};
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

/// Asserts that `broken` inks a good part of what `solid` does, no pixel past it, and at no pixel
/// more of it but by `blend`.
fn assert_part_of(case: &str, broken: &[Rgb], solid: &[Rgb], blend: u8) {
    let sum = |pixels: &[Rgb]| pixels.iter().map(|[red, ..]| u64::from(*red)).sum::<u64>();
    for (index, (one, whole)) in broken.iter().zip(solid).enumerate() {
        let at = (index as u32 % SIZE, index as u32 / SIZE);
        assert!(
            one[0] <= whole[0].saturating_add(blend),
            "{case}: {at:?} {one:?} {whole:?}"
        );
    }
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

/// Dashes and dots stay in the band of a border whatever its corners are, one rounder than its line
/// among them, and whichever sides it has.
///
/// Red-check: let the square corner of a line past the round one of its box.
/// ```diff
/// ../flui-painting/src/styling/broken_border.rs
/// -    let is_cut = lines.leave_the_outer_edge();
/// +    let is_cut = false;
/// ```
#[test]
fn a_broken_border_stays_in_its_band() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rect = Rect::from_ltrb(6.0, 6.0, 86.0, 70.0);
    for style in [BorderStyle::Dashed, BorderStyle::Dotted] {
        let mixed = |style| {
            Border::new(
                Some(side(3.0, style)),
                Some(side(3.0, BorderStyle::Solid)),
                Some(side(3.0, style)),
                None,
            )
        };
        let all = |width| move |style| Border::all(side(width, style));
        let borders: [(&str, f64, OfStyle<'_>); 6] = [
            ("round", 20.0, &all(3.0)),
            ("thick", 12.0, &all(8.0)),
            ("rounder than its line", 5.0, &all(12.0)),
            ("outside", 8.0, &|style| {
                Border::all(side(4.0, style).with_stroke_align(1.0))
            }),
            ("three square sides", 0.0, &mixed),
            ("three round sides", 14.0, &mixed),
        ];
        for (case, radius, border) in borders {
            let at = (1.0, 0.0);
            let broken = decorated(&renderer, at, rect, &bordered(border(style), radius));
            // A side with no neighbour is as wide as elsewhere up to the middle of its corner, where
            // the solid one tapers.
            let whole = if case == "three round sides" {
                all(3.0)(BorderStyle::Solid)
            } else {
                border(BorderStyle::Solid)
            };
            let solid = decorated(&renderer, at, rect, &bordered(whole, radius));
            assert_part_of(&format!("{style:?} {case}"), &broken, &solid, 40);
        }
    }
}

/// The dashes of a ring are alike, and so are its gaps, where it closes too.
///
/// Red-check: leave the gaps as long as the dashes.
/// ```diff
/// ../flui-painting/src/styling/broken_border.rs
/// -    let cycle = dash + gap;
/// +    let cycle = dash * 2.0;
/// ```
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
