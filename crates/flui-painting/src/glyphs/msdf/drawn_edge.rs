//! Tests of the edge a field draws against the outline it was made from.

use skrifa::{
    FontRef, MetadataProvider, instance::Size, outline::DrawSettings, prelude::LocationRef,
};
use zeno::Point;

use super::*;

/// Samples looked at along each texel.
const STEPS: usize = 8;

const ROBOTO: &[u8] = include_bytes!("../../../assets/fonts/Roboto-Regular.ttf");
const ICONS: &[u8] = include_bytes!("../../../assets/fonts/MaterialIcons-Regular.ttf");

/// The outline in chords far shorter than the field's own.
fn fine_chords(outline: &OutlineBuf) -> Vec<(Point, Point)> {
    let mut chords = Vec::new();
    for edge in parse_contours(outline).into_iter().flatten() {
        let (steps, at): (u8, &dyn Fn(f32) -> Point) = match edge {
            RawSegment::Line { p0, p1, .. } => (1, &move |t| lerp_pt(p0, p1, t)),
            RawSegment::Quad { p0, p1, p2, .. } => (64, &move |t| eval_quad(p0, p1, p2, t)),
            RawSegment::Cubic { p0, p1, p2, p3, .. } => {
                (64, &move |t| eval_cubic(p0, p1, p2, p3, t))
            }
        };
        let along = |step: u8| at(f32::from(step) / f32::from(steps));
        chords.extend((0..steps).map(|step| (along(step), along(step + 1))));
    }
    chords
}

fn way_to(chords: &[(Point, Point)], at: Point) -> f32 {
    chords.iter().fold(f32::INFINITY, |nearest, &(from, to)| {
        let chord = to - from;
        let along = ((at - from).x * chord.x + (at - from).y * chord.y)
            / (chord.x * chord.x + chord.y * chord.y).max(f32::MIN_POSITIVE);
        nearest.min((at - (from + chord * along.clamp(0.0, 1.0))).length())
    })
}

/// How far from the outline, in texels of the canonical size, the field draws a point on the wrong
/// side of it: 0 for a field that is right everywhere.
fn stray(outline: &OutlineBuf) -> f32 {
    let image =
        generate_msdf(outline, FieldFineness::FourTimes, 0.0).expect("the outline fits a field");
    let texels = image.data().as_chunks::<4>().0;
    let (width, height) = (image.width() as usize, image.height() as usize);
    let finer = fineness_of(&image).texels() as f32;
    let chords: Vec<_> = fine_chords(outline)
        .into_iter()
        .map(|(from, to)| (from * finer, to * finer))
        .collect();
    let mut farthest = 0.0f32;
    for sample_y in 0..height.saturating_sub(1) * STEPS {
        let down = (sample_y as f32 + 0.5) / STEPS as f32;
        let (row, part_y) = (sample_y / STEPS, down.fract());
        let y = image.top() as f32 - down - 0.5;
        let crossings: Vec<(f32, i32)> = chords
            .iter()
            .filter(|(from, to)| (from.y <= y) != (to.y <= y))
            .map(|(from, to)| {
                let x = from.x + (y - from.y) / (to.y - from.y) * (to.x - from.x);
                (x, if to.y > from.y { 1 } else { -1 })
            })
            .collect();
        for sample_x in 0..(width - 1) * STEPS {
            let across = (sample_x as f32 + 0.5) / STEPS as f32;
            let (col, part_x) = (sample_x / STEPS, across.fract());
            let x = image.left() as f32 + across + 0.5;
            // What the shader reads: the channels mixed between the texels,
            // then their median.
            let at = row * width + col;
            let [red, green, blue] = std::array::from_fn(|channel| {
                let [nw, ne, sw, se] = [at, at + 1, at + width, at + width + 1]
                    .map(|at| f32::from(texels[at][channel]));
                let (north, south) = (nw + (ne - nw) * part_x, sw + (se - sw) * part_x);
                north + (south - north) * part_y
            });
            let drawn = red.min(green).max(red.max(green).min(blue)) > 127.5;
            let winding: i32 = crossings
                .iter()
                .filter(|(crossing, _)| *crossing > x)
                .map(|(_, step)| step)
                .sum();
            if drawn != (winding != 0) {
                farthest = farthest.max(way_to(&chords, Point::new(x, y)));
            }
        }
    }
    farthest / finer
}

fn fineness_of(image: &GlyphImage) -> FieldFineness {
    let finenesses = [
        FieldFineness::Once,
        FieldFineness::Twice,
        FieldFineness::FourTimes,
    ];
    let is_of = |fineness: &FieldFineness| image.content() == GlyphContent::Msdf(*fineness);
    let found = finenesses.into_iter().find(is_of);
    found.expect("a field holds distances")
}

/// The strays of every `step`th glyph of a font at the canonical size, the
/// least first.
fn strays(font: &[u8], step: u32) -> Vec<f32> {
    let font = FontRef::new(font).expect("the font parses");
    let mut strays = Vec::new();
    for (id, glyph) in font.outline_glyphs().iter() {
        if id.to_u32() % step != 0 {
            continue;
        }
        let mut outline = OutlineBuf::default();
        let size = Size::new(GlyphContent::MSDF_CANONICAL_SIZE);
        glyph
            .draw(
                DrawSettings::unhinted(size, LocationRef::default()),
                &mut outline,
            )
            .expect("the glyph draws");
        outline.maybe_close();
        if !outline.is_empty() {
            strays.push(stray(&outline));
        }
    }
    strays.sort_by(f32::total_cmp);
    strays
}

/// Corners stay corners and curves stay smooth however large a glyph is
/// drawn: at 480 px a tenth of a texel is a pixel.
#[test]
fn a_glyph_is_drawn_along_its_outline() {
    for (name, font, step) in [("Roboto", ROBOTO, 9), ("Material Icons", ICONS, 31)] {
        let strays = strays(font, step);
        let (median, farthest) = (strays[strays.len() / 2], strays[strays.len() - 1]);

        assert!(
            median < 0.06,
            "{name}: half the glyphs stray {median} texels"
        );
        assert!(farthest < 0.55, "{name}: a glyph strays {farthest} texels");
    }
}

fn bar(outline: &mut OutlineBuf, [left, bottom, right, top]: [f32; 4]) {
    outline.points.extend([
        Point::new(left, bottom),
        Point::new(right, bottom),
        Point::new(right, top),
        Point::new(left, top),
    ]);
    outline.verbs.extend([
        Verb::MoveTo,
        Verb::LineTo,
        Verb::LineTo,
        Verb::LineTo,
        Verb::Close,
    ]);
}

/// Contours of a variable font lie over one another. What of their edges is
/// inside the shape draws no seam, and what is outside stays: each side of
/// these bars is both.
#[test]
fn contours_that_cross_are_one_shape() {
    let mut plus = OutlineBuf::default();
    bar(&mut plus, [2.0, 14.0, 38.0, 26.0]);
    bar(&mut plus, [14.0, 2.0, 26.0, 38.0]);
    let strays = stray(&plus);
    assert!(strays < 0.4, "the plus strays {strays} texels");

    let image = generate_msdf(&plus, FieldFineness::FourTimes, 0.0).expect("the plus fits a field");
    let texels = image.data().as_chunks::<4>().0;
    for (x, y) in [(14, 20), (20, 14), (25, 20), (20, 25)] {
        let row = usize::try_from(image.top() - 1 - y).expect("a row of the field");
        let col = usize::try_from(x - image.left()).expect("a column of the field");
        let [red, green, blue, plain] = texels[row * image.width() as usize + col];
        let median = red.min(green).max(red.max(green).min(blue));
        assert_eq!(
            (median, plain),
            (255, 255),
            "an edge of a bar shows inside the plus at {x}, {y}"
        );
    }
}

/// Contours that meet without crossing: a corner on the other's side, sides
/// that run along each other. The bars fill an L and a T.
#[test]
fn contours_that_touch_are_one_shape() {
    let shapes = [
        [[2.0, 2.0, 12.0, 38.0], [2.0, 2.0, 30.0, 12.0]],
        [[2.0, 28.0, 38.0, 38.0], [15.0, 2.0, 25.0, 28.0]],
        [[2.0, 28.0, 38.0, 38.0], [15.0, 2.0, 25.0, 38.0]],
    ];
    for bars in shapes {
        let mut shape = OutlineBuf::default();
        for sides in bars {
            bar(&mut shape, sides);
        }
        let stray = stray(&shape);
        assert!(stray < 0.4, "{bars:?} stray {stray} texels");
    }
}

/// Corners where curves end, the lone one of a drop among them: a contour with
/// one corner has to be coloured in parts for its two sides to differ there.
#[test]
fn a_corner_between_curves_is_drawn() {
    let mut drop = OutlineBuf::default();
    drop.points
        .extend([(20.0, 38.0), (-8.0, 2.0), (48.0, 2.0), (20.0, 38.0)].map(point));
    drop.verbs
        .extend([Verb::MoveTo, Verb::CurveTo, Verb::Close]);

    let mut drop_in_pieces = OutlineBuf::default();
    let around = [
        (20.0, 38.0),
        (6.0, 22.0),
        (6.0, 14.0),
        (6.0, 2.0),
        (20.0, 2.0),
        (34.0, 2.0),
        (34.0, 14.0),
        (34.0, 22.0),
        (20.0, 38.0),
    ];
    drop_in_pieces.points.extend(around.map(point));
    drop_in_pieces.verbs.extend([
        Verb::MoveTo,
        Verb::QuadTo,
        Verb::QuadTo,
        Verb::QuadTo,
        Verb::QuadTo,
        Verb::Close,
    ]);

    let mut leaf = OutlineBuf::default();
    let around = [
        (2.0, 20.0),
        (20.0, 40.0),
        (38.0, 20.0),
        (20.0, 0.0),
        (2.0, 20.0),
    ];
    leaf.points.extend(around.map(point));
    leaf.verbs
        .extend([Verb::MoveTo, Verb::QuadTo, Verb::QuadTo, Verb::Close]);

    for (name, shape) in [
        ("drop", drop),
        ("drop in pieces", drop_in_pieces),
        ("leaf", leaf),
    ] {
        let stray = stray(&shape);
        assert!(stray < 0.05, "the {name} strays {stray} texels");
    }
}

fn point((x, y): (f32, f32)) -> Point {
    Point::new(x, y)
}

/// An outline of a font nobody vouches for: a tangle whose lines cross half a
/// million times is not cut there, or its field would never be done.
#[test]
fn a_tangle_is_not_cut_at_each_crossing() {
    let mut tangle = OutlineBuf::default();
    for line in 0..500u16 {
        let at = f32::from(line) * 0.08;
        bar(&mut tangle, [at, 0.0, at + 0.04, 40.0]);
        bar(&mut tangle, [0.0, at, 40.0, at + 0.04]);
    }
    let segments = flattened(&tangle, CHORD_ERROR).expect("the tangle fits a field");
    assert!(union::outline_of(&segments).len() <= segments.len());
}

/// Curves whose fine chords pass the limit are drawn from coarse ones, not
/// left out of the text.
#[test]
fn an_outline_of_many_curves_is_still_drawn() {
    let mut outline = OutlineBuf::default();
    for ring in 0..420u16 {
        let (left, bottom) = (f32::from(ring % 21) * 2.0, f32::from(ring / 21) * 2.0);
        let corners = [(0.0, 0.0), (1.6, 0.0), (1.6, 1.6), (0.0, 1.6)];
        let [a, b, c, d] = corners.map(|(x, y)| Point::new(left + x, bottom + y));
        outline.points.extend([a, b, c, d, a]);
        outline
            .verbs
            .extend([Verb::MoveTo, Verb::QuadTo, Verb::QuadTo, Verb::Close]);
    }
    assert!(flattened(&outline, CHORD_ERROR).is_none());
    assert!(
        generate_msdf(&outline, FieldFineness::FourTimes, 0.0)
            .is_some_and(|field| field.width() > 0)
    );
}

/// The segments of an outline, `None` where they are more than a field takes.
fn flattened(outline: &OutlineBuf, chord_error: f32) -> Option<Vec<FlatSegment>> {
    let mut segments = Vec::new();
    let [mut left, mut bottom, mut right, mut top] = [0.0; 4];
    for mut contour in parse_contours(outline) {
        color_contour(&mut contour);
        let kept = flatten_colored_contour(
            &contour,
            chord_error,
            &mut segments,
            &mut left,
            &mut bottom,
            &mut right,
            &mut top,
        );
        if !kept {
            return None;
        }
    }
    Some(segments)
}
/// A ring and a slanted stroke, `thick` texels wide.
fn thin_letters(thick: f32) -> [(&'static str, OutlineBuf); 2] {
    let mut ring = OutlineBuf::default();
    // Four curves about (20, 20), the inner ones the other way round.
    for (radius, way) in [(16.0, 1.0f32), (16.0 - thick, -1.0)] {
        let arm = radius * 0.552_284_8;
        let around = [
            (radius, 0.0),
            (radius, arm),
            (arm, radius),
            (0.0, radius),
            (-arm, radius),
            (-radius, arm),
            (-radius, 0.0),
            (-radius, -arm),
            (-arm, -radius),
            (0.0, -radius),
            (arm, -radius),
            (radius, -arm),
            (radius, 0.0),
        ];
        (ring.points).extend(around.map(|(x, y)| point((20.3 + x, way.mul_add(y, 20.3)))));
        ring.verbs.push(Verb::MoveTo);
        ring.verbs.extend([Verb::CurveTo; 4]);
        ring.verbs.push(Verb::Close);
    }
    let mut stroke = OutlineBuf::default();
    let side = thick * std::f32::consts::FRAC_1_SQRT_2;
    let corners = [
        (4.0, 4.0),
        (4.0 + side, 4.0 - side),
        (34.0 + side, 34.0 - side),
        (34.0, 34.0),
    ];
    stroke.points.extend(corners.map(point));
    stroke.verbs.extend([
        Verb::MoveTo,
        Verb::LineTo,
        Verb::LineTo,
        Verb::LineTo,
        Verb::Close,
    ]);
    [("ring", ring), ("stroke", stroke)]
}

/// Strokes a texel wide and thinner are drawn along their outline: their field is as fine as that takes.
///
/// Red-check: a field is of the canonical size whatever it draws
/// ```diff
/// src/glyphs/msdf/held.rs
/// -            if piece > PIECE {
/// +            if piece > f32::INFINITY {
/// ```
#[test]
fn a_thin_letter_is_drawn_along_its_outline() {
    for (thick, fineness) in [
        (4.0, FieldFineness::Once),
        (0.95, FieldFineness::Twice),
        (0.4, FieldFineness::FourTimes),
    ] {
        for (name, letter) in thin_letters(thick) {
            let image = generate_msdf(&letter, FieldFineness::FourTimes, 0.0)
                .expect("the letter fits a field");
            assert_eq!(
                fineness_of(&image),
                fineness,
                "the {name} of {thick} texels"
            );
            let stray = stray(&letter);
            assert!(stray < 0.1, "the {name} of {thick} texels strays {stray}");
        }
    }
}

/// A hairline is held to its outline in a heavy letter too, whose outline is long without it, and a letter of
/// parts that meet in points takes no finer field for them.
///
/// Red-check: a stray is weighed against the whole outline
/// ```diff
/// src/glyphs/msdf/held.rs
/// -            if piece > PIECE {
/// +            if piece > 0.04 * outline.iter().map(|segment| segment.len).sum::<f32>() {
/// ```
#[test]
fn a_hairline_in_a_heavy_letter_is_held_to_its_outline() {
    let mut heavy = OutlineBuf::default();
    for part in [
        [2.0, 0.0, 14.0, 44.0],
        [30.0, 0.0, 42.0, 44.0],
        [2.0, 48.0, 42.0, 58.0],
        [14.0, 20.7, 20.0, 21.15],
    ] {
        bar(&mut heavy, part);
    }
    let field =
        generate_msdf(&heavy, FieldFineness::FourTimes, 0.0).expect("the letter fits a field");
    assert_ne!(fineness_of(&field), FieldFineness::Once);
    assert!(stray(&heavy) < 0.1, "the hairline strays {}", stray(&heavy));

    let mut squares = OutlineBuf::default();
    for (col, row) in [(0u8, 0u8), (2, 0), (1, 1), (3, 1), (0, 2), (2, 2)] {
        let (left, bottom) = (f32::from(col) * 10.0, f32::from(row) * 10.0);
        bar(&mut squares, [left, bottom, left + 10.0, bottom + 10.0]);
    }
    let field =
        generate_msdf(&squares, FieldFineness::FourTimes, 0.0).expect("the squares fit a field");
    assert_eq!(fineness_of(&field), FieldFineness::Once);
}

/// A font sets its points where it likes. So far out that a coordinate is rounded by several texels, a field
/// is still read inside itself.
///
/// Red-check: the row is taken as the rounded place gives it
/// ```diff
/// src/glyphs/msdf/held.rs
/// -    let row = (down as usize).min(field.height - 2);
/// +    let row = down as usize;
/// ```
#[test]
fn a_letter_far_from_the_origin_is_read_inside_its_field() {
    for side in [264.0, 300.0, 328.0] {
        for past in [8.0, 64.0, 328.0, 1000.0] {
            let mut far = OutlineBuf::default();
            let top = 67_108_864.0 + past;
            bar(&mut far, [0.0, top - side, side, top]);
            assert!(
                generate_msdf(&far, FieldFineness::FourTimes, 0.0).is_some(),
                "{side} texels at {top}"
            );
        }
    }
}
