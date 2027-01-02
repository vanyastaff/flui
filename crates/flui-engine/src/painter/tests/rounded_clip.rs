//! A rounded clip cuts at its own corners on every route a frame takes.

use super::{
    clip_frames::{Rendered, SAMPLED, Stage, contour_of},
    *,
};
use crate::resources::glyph_coverage::CoverageTable;
use flui_foundation::geometry::{Matrix4, Offset, RRect, RSuperellipse, Radius};
use flui_painting::{
    paint::{Clip, Paint, Path},
    styling::Color,
};

/// Three cards in one frame, each under its own rounded clip, are cut at the
/// corners their contours have, at a ratio of 1 and of 2, antialiased and
/// hard. With a fourth rectangle beside them the frame takes the early-Z path
/// (ADR-0427 §3), where a draw under one rounded link is clipped by the slot
/// it names and reads no mask. The slot holds circular and elliptical corners
/// alike; corners that bend to less than half a pixel are nearer a mask, which
/// sends the frame to the ordered path.
///
/// Red-check: with an elliptical corner laid out as a circle of its longer
/// radius, the elliptical rows are cut as that circle.
/// ```diff
/// src/record/clip_slot.rs
/// -            let radii = dvec2(corner.x, corner.y) * pixels;
/// +            let radii = dvec2(corner.x.max(corner.y), corner.x.max(corner.y)) * pixels;
/// ```
#[test]
fn several_rounded_clips_in_a_frame_cut_at_their_own_corners() {
    const CARDS: [Rect<f64>; 3] = [
        Rect::from_ltrb(5.0, 5.0, 95.0, 65.0),
        Rect::from_ltrb(100.0, 5.0, 190.0, 65.0),
        Rect::from_ltrb(5.0, 75.0, 95.0, 135.0),
    ];
    const SIZE: (u32, u32) = (400, 300);
    let all = |corner: Radius<f64>| [corner; 4];
    // The corners, and whether the slot is near them.
    let rows: [(&str, [Radius<f64>; 4], bool); 7] = [
        ("circular corners", all(Radius::circular(14.0)), true),
        (
            "four circular corners up to half the shorter side",
            [
                Radius::circular(4.0),
                Radius::circular(20.0),
                Radius::ZERO,
                Radius::circular(30.0),
            ],
            true,
        ),
        ("radii past the sides", all(Radius::circular(80.0)), true),
        (
            "elliptical corners",
            all(Radius::elliptical(30.0, 10.0)),
            true,
        ),
        (
            "one elliptical corner",
            [
                Radius::circular(14.0),
                Radius::elliptical(20.0, 9.0),
                Radius::circular(14.0),
                Radius::circular(14.0),
            ],
            true,
        ),
        (
            "four corners of 31:1, 8:1, 12:1 and 20:1",
            [
                Radius::elliptical(40.0, 1.3),
                Radius::elliptical(2.0, 16.0),
                Radius::elliptical(30.0, 2.5),
                Radius::elliptical(20.0, 1.0),
            ],
            false,
        ),
        (
            "one corner wider than half the shorter side",
            [
                Radius::circular(40.0),
                Radius::ZERO,
                Radius::ZERO,
                Radius::ZERO,
            ],
            true,
        ),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SIZE);
    for (name, [tl, tr, br, bl], held) in rows {
        let rrect = |card: Rect<f64>| RRect::from_rect_and_corners(card, tl, tr, br, bl);
        for ratio in [1.0_f32, 2.0] {
            let mut cards = |clip: &dyn Fn(&mut FramePainter, Rect<f64>)| {
                stage
                    .frame(|painter| {
                        painter.scale(ratio, ratio);
                        painter.draw_rect(Rect::from_ltrb(195.0, 140.0, 199.0, 144.0), &fill);
                        for card in CARDS {
                            painter.save();
                            clip(painter, card);
                            painter.draw_rect(card, &fill);
                            painter.restore();
                        }
                    })
                    .expect("the frame of cards renders")
            };
            let reference = cards(&|painter, card| {
                painter.clip_path_operation(
                    &contour_of(&Path::from_rrect(rrect(card))),
                    Clip::AntiAlias,
                    crate::record::clip_chain::ClipOp::Intersect,
                );
            });
            let soft = cards(&|painter, card| painter.clip_rrect(rrect(card), Clip::AntiAlias));
            let hard = cards(&|painter, card| painter.clip_rrect(rrect(card), Clip::HardEdge));
            let what = format!("{name} at a ratio of {ratio}");
            let coverage = |frame: &Rendered, at: usize| frame.pixels[at * 4];
            let (mut covered, mut left) = (0, 0);
            for at in 0..(SIZE.0 * SIZE.1) as usize {
                let (x, y) = (at % SIZE.0 as usize, at / SIZE.0 as usize);
                let expected = coverage(&reference, at);
                assert!(
                    coverage(&soft, at).abs_diff(expected) <= SAMPLED,
                    "{what}, pixel ({x}, {y}): antialiased {} for the contour's {expected}",
                    coverage(&soft, at),
                );
                if expected >= 255 - SAMPLED {
                    assert_eq!(coverage(&hard, at), 255, "{what}, pixel ({x}, {y}): hard");
                    covered += 1;
                }
                if expected <= SAMPLED {
                    assert_eq!(coverage(&hard, at), 0, "{what}, pixel ({x}, {y}): hard");
                    left += 1;
                }
                assert!(
                    matches!(coverage(&hard, at), 0 | 255),
                    "{what}, pixel ({x}, {y}): a hard clip covers a pixel whole or not at all"
                );
            }
            assert!(
                covered > 5000 && left > 5000,
                "{what}: the cards cover a part of the target and leave a part: \
                 {covered} covered, {left} left"
            );
            // The route each took: the slot alone where it holds the shape,
            // through the shaders that test depth.
            for (frame, kind) in [(&soft, "antialiased"), (&hard, "hard")] {
                assert_eq!(
                    (frame.work.clip_masks == 0, frame.early_z_passes),
                    (held, usize::from(held)),
                    "{what}, {kind}: {:?}",
                    frame.work
                );
            }
        }
    }
}

/// A draw a rounded clip contains whole keeps every pixel: no mask is
/// resolved for it (`replay::clip::contains_its_draws`), and no slot cuts it
/// at a corner the shape does not have. The draw is cut by a hard rectangle
/// that lies beside a corner, outside the corner's own box and inside the
/// box a circular corner of the longer radius would have, where a slot with
/// one radius a corner would cut it.
///
/// Red-check: with an elliptical corner laid out as a circle of its longer
/// radius, the first row fails at pixel (12, 18).
/// ```diff
/// src/record/clip_slot.rs
/// -            let radii = dvec2(corner.x, corner.y) * pixels;
/// +            let radii = dvec2(corner.x.max(corner.y), corner.x.max(corner.y)) * pixels;
/// ```
#[test]
fn a_draw_a_rounded_clip_contains_keeps_every_pixel() {
    const SIZE: u32 = 96;
    const BOUNDS: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);
    type ClipTo = fn(&mut FramePainter, Clip);
    // The clip, and the hard rectangle beside its top left corner.
    let rows: [(&str, ClipTo, Rect<f64>); 2] = [
        (
            "rounded rectangle with corners of 18 by 7",
            |painter, clip| {
                painter.clip_rrect(RRect::from_rect_elliptical(BOUNDS, 18.0, 7.0), clip);
            },
            Rect::from_ltrb(12.0, 18.0, 16.0, 24.0),
        ),
        (
            "rounded superellipse with corners of 30 by 2",
            |painter, clip| {
                let corner = Radius::elliptical(30.0, 2.0);
                painter.clip_rsuperellipse(
                    RSuperellipse::from_rect_and_corners(BOUNDS, corner, corner, corner, corner),
                    clip,
                );
            },
            Rect::from_ltrb(12.0, 12.0, 14.0, 14.0),
        ),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new((SIZE, SIZE));
    for (name, clip_to, inside) in rows {
        for clip in [Clip::AntiAlias, Clip::HardEdge] {
            let frame = stage
                .frame(|painter| {
                    clip_to(painter, clip);
                    painter.clip_rect(inside, Clip::HardEdge);
                    painter.draw_rect(BOUNDS, &fill);
                })
                .expect("the frame renders");
            let what = format!("{name}, {clip:?}");
            assert_eq!(
                frame.work.clip_masks, 0,
                "{what}: the clip contains its draw: {:?}",
                frame.work
            );
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let within = (inside.left()..inside.right()).contains(&f64::from(x))
                        && (inside.top()..inside.bottom()).contains(&f64::from(y));
                    assert_eq!(
                        pixel_at(&frame.pixels, SIZE, x, y),
                        if within {
                            [255, 0, 0, 255]
                        } else {
                            [0, 0, 0, 255]
                        },
                        "{what}: pixel ({x}, {y})"
                    );
                }
            }
        }
    }
}

/// A rounded clip without area leaves nothing of its draw, alone in its
/// frame and beside two more: a box without area has no slot, so its run
/// reads the chain's mask, which is empty. The clip's scissor still covers
/// the row of pixels its edge lies in, and a slot the shader reads as no clip
/// would leave that row filled.
///
/// Red-check: with a box without area laid out as a slot, the frame of three
/// keeps a row of each draw.
/// ```diff
/// src/record/clip_slot.rs
/// -        if !(size.min_element() as f32 > 0.0 && size.max_element() <= LONGEST) {
/// +        if !(size.min_element() as f32 >= 0.0 && size.max_element() <= LONGEST) {
/// @@
/// -        finite.then_some(slot)
/// +        let _ = finite;
/// +        Some(slot)
/// ```
#[test]
fn a_rounded_clip_without_area_leaves_nothing_of_its_draw() {
    const SIZE: (u32, u32) = (200, 150);
    // Each on the middle of a pixel row, where its scissor is that row.
    const EDGES: [Rect<f64>; 3] = [
        Rect::from_ltrb(5.0, 20.5, 95.0, 20.5),
        Rect::from_ltrb(100.0, 20.5, 190.0, 20.5),
        Rect::from_ltrb(5.0, 90.5, 95.0, 90.5),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SIZE);
    for corner in [Radius::ZERO, Radius::circular(8.0)] {
        for clip in [Clip::AntiAlias, Clip::HardEdge] {
            for count in [1, EDGES.len()] {
                let frame = stage
                    .frame(|painter| {
                        for edge in &EDGES[..count] {
                            painter.save();
                            painter.clip_rrect(
                                RRect::from_rect_and_corners(*edge, corner, corner, corner, corner),
                                clip,
                            );
                            painter.draw_rect(edge.inflate(0.0, 12.0), &fill);
                            painter.restore();
                        }
                    })
                    .expect("the frame renders");
                let lit = frame
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| pixel[0] != 0)
                    .count();
                assert_eq!(
                    lit, 0,
                    "corners of {corner:?}, {clip:?}, {count} in the frame: {:?}",
                    frame.work
                );
            }
        }
    }
}

/// A slot gives a pixel on a straight side of its shape the area the side
/// leaves of that pixel, whatever its angle and scale: the coverage a mask
/// counts by its samples, so a draw cut by a slot and one cut by a mask of the
/// same clip agree. No row is upright, where a clip fits the device grid.
///
/// Red-check: with a ramp along the side's normal in place of the area it
/// leaves, a side turned by 0.4 is 5 levels off.
/// ```diff
/// src/shaders/include/clip.wgsl
/// -            let across = min(cutByLine(-within.x, shape.axes.xz).inside, size.x);
/// -            let down = min(cutByLine(-within.y, shape.axes.yw).inside, size.y);
/// +            let across = min(saturate(0.5 + within.x), size.x);
/// +            let down = min(saturate(0.5 + within.y), size.y);
/// ```
#[test]
fn a_slot_gives_a_pixel_the_area_a_side_leaves_of_it() {
    const SIZE: u32 = 128;
    const HALF: (f64, f64) = (20.0, 15.0);
    const RADIUS: f64 = 5.0;
    const CENTRE: f64 = 64.3;
    /// The area of a pixel inside a side `distance` from its centre, negative
    /// inside, where the distance changes by `along` and `across` over a pixel:
    /// the exact length inside it of each of 256 strips.
    fn area(distance: f64, along: f64, across: f64) -> f64 {
        let (steep, slow) = if along.abs() > across.abs() {
            (along.abs(), across.abs())
        } else {
            (across.abs(), along.abs())
        };
        (0..256)
            .map(|strip| (f64::from(strip) + 0.5) / 256.0 - 0.5)
            .map(|at| (0.5 - (distance + slow * at) / steep).clamp(0.0, 1.0))
            .sum::<f64>()
            / 256.0
    }

    let mut stage = Stage::new((SIZE, SIZE));
    for (what, angle, scale) in [
        ("a hair off the axes", 1e-3_f64, (2.0_f64, 2.0_f64)),
        ("a little off the axes", 0.05, (2.0, 2.0)),
        ("at 0.4 rad", 0.4, (2.0, 2.0)),
        ("at 45 degrees", std::f64::consts::FRAC_PI_4, (2.0, 2.0)),
        ("at 2 rad", 2.0, (2.0, 2.0)),
        ("wider than high", 0.6, (2.5, 1.2)),
        ("higher than wide", -1.1, (0.8, 3.0)),
    ] {
        let rendered = stage
            .frame(|painter| {
                painter.translate(Offset::new(CENTRE, CENTRE));
                painter.rotate(angle as f32);
                painter.scale(scale.0 as f32, scale.1 as f32);
                painter.clip_rrect(
                    RRect::from_rect_circular(
                        Rect::from_ltrb(-HALF.0, -HALF.1, HALF.0, HALF.1),
                        RADIUS,
                    ),
                    Clip::AntiAlias,
                );
                painter.draw_rect(
                    Rect::from_ltrb(-200.0, -200.0, 200.0, 200.0),
                    &Paint::fill(Color::WHITE).with_anti_alias(false),
                );
            })
            .expect("one card fits a frame");
        let (sin, cos) = angle.sin_cos();
        let mut fringe = 0;
        for at in 0..(SIZE * SIZE) as usize {
            let (x, y) = (at % SIZE as usize, at / SIZE as usize);
            let device = (x as f64 + 0.5 - CENTRE, y as f64 + 0.5 - CENTRE);
            // The rows of the inverse: how each local axis changes a pixel
            // along and across the screen.
            let rows = [
                (cos / scale.0, sin / scale.0),
                (-sin / scale.1, cos / scale.1),
            ];
            let local = rows.map(|row| row.0 * device.0 + row.1 * device.1);
            let away = [local[0].abs() - HALF.0, local[1].abs() - HALF.1];
            // Clear of the corners, where one straight side is all there is.
            let side = usize::from(away[1] > away[0]);
            if away[1 - side] > -RADIUS - 2.0 {
                continue;
            }
            let expected = area(away[side], rows[side].0, rows[side].1) * 255.0;
            let drawn = f64::from(rendered.pixels[at * 4]);
            assert!(
                (drawn - expected).abs() <= 1.5,
                "{what}, pixel ({x}, {y}): {drawn} for an area of {expected:.1}"
            );
            fringe += usize::from((8.0..247.0).contains(&expected));
        }
        assert!(fringe >= 60, "{what}: {fringe} pixels on its sides");
    }
}

/// A slot is near the area of its shape at a corner of any radius and kind,
/// turned, stretched or skewed, where a corner is as wide as its box, and
/// where the whole shape is within a pixel: the levels ADR-0489 gives beside a
/// mask's. A shape the slot is not near takes a mask.
///
/// Red-check: without the sliver between the tangent and the curve
/// (`clipShapeCoverage`), radius 1 is 20 levels off.
/// ```diff
/// src/shaders/include/clip.wgsl
/// -            max(cut.inside - bend * cut.chord * cut.chord * cut.chord / 24.0, 0.0)
/// +            max(cut.inside, 0.0)
/// ```
/// Without the opposite sides, a quarter circle is 128.
/// ```diff
/// src/shaders/include/clip.wgsl
///  max(cut.inside - bend * cut.chord * cut.chord * cut.chord / 24.0, 0.0)
/// -                * opposite.x * opposite.y,
/// +                ,
/// ```
/// With every corner drawn by its curve (`Corners::least_bend` of zero), a
/// superellipse of radius 0.5 is 59.
/// ```diff
/// src/record/clip_slot.rs
/// -            Self::Ellipse => 0.57,
/// -            Self::Superellipse => 1.05,
/// +            Self::Ellipse => 0.0,
/// +            Self::Superellipse => 0.0,
/// @@
/// -            if radii.max_element() < least_bend {
/// +            if radii.max_element() <= least_bend {
/// ```
/// With the box as large beside corners drawn square, a circle 1.1 across is 32.
/// ```diff
/// src/record/clip_slot.rs
/// -        let half = 0.5 * size * (1.0 - left_out / size.element_product()).sqrt();
/// +        let half = 0.5 * size;
/// ```
/// With both sides of a box parted at one height, opposite corners that reach
/// past each other are 255.
/// ```diff
/// src/record/clip_slot.rs
/// -                turn(first.y + top_right.y, last.y - bottom_right.y),
/// +                turn(first.y + top_left.y, last.y - bottom_left.y),
/// ```
/// With the first axis always the shape's x, the ones across a tall box are 48.
/// ```diff
/// src/record/clip_slot.rs
/// -        let (axes, size, centre, radii) = if part.x || !part.y {
/// +        let (axes, size, centre, radii) = if true {
/// ```
#[test]
fn a_slot_is_near_the_area_of_its_shape_at_a_corner() {
    const SIZE: u32 = 64;
    const SAMPLES: u32 = 64;
    struct Shape {
        half: (f64, f64),
        /// Clockwise from the top left.
        corners: [(f64, f64); 4],
        superellipse: bool,
        /// What places it before it is turned.
        map: Matrix4,
        /// The masks its frame takes: none where the slot is near.
        masks: u64,
        /// How many levels a pixel may be off, two of them for the samples of
        /// the area compared with.
        within: f64,
    }
    let shape = |half: (f64, f64), radius: f64, within: f64| Shape {
        half,
        corners: [(radius, radius); 4],
        superellipse: false,
        map: Matrix4::identity(),
        masks: 0,
        within,
    };
    let card = |radius: f64, within: f64| shape((12.0, 9.0), radius, within);
    let squircle = |radius: f64, within: f64| Shape {
        superellipse: true,
        ..card(radius, within)
    };
    let mapped = |shape: Shape, map: Matrix4| Shape { map, ..shape };
    // A mask samples a side to within 16 levels, and a shape within a pixel
    // less closely.
    let masked = |shape: Shape| Shape {
        masks: 1,
        within: 18.0,
        ..shape
    };
    let skewed = |by: f64| Matrix4::skew_2d(by.atan(), 0.0);
    let stretched = |by: f64| Matrix4::scaling(by, 1.0, 1.0);
    let rows = [
        ("a square corner", card(0.0, 8.0)),
        ("radius 0.5", card(0.5, 20.0)),
        ("radius 0.6", card(0.6, 15.0)),
        ("radius 1", card(1.0, 10.0)),
        ("radius 2", card(2.0, 5.0)),
        ("radius 4", card(4.0, 4.0)),
        ("radius 9", card(9.0, 3.0)),
        ("a superellipse of radius 0.5", squircle(0.5, 10.0)),
        ("a superellipse of radius 1", squircle(1.0, 22.0)),
        ("a superellipse of radius 2", squircle(2.0, 12.0)),
        ("a superellipse of radius 9", squircle(9.0, 3.0)),
        (
            "an elliptical corner of 8 by 3",
            Shape {
                corners: [(8.0, 3.0); 4],
                ..card(0.0, 9.0)
            },
        ),
        (
            "an elliptical corner of 8 by 2",
            masked(Shape {
                corners: [(8.0, 2.0); 4],
                ..card(0.0, 0.0)
            }),
        ),
        (
            "a quarter circle",
            Shape {
                corners: [(18.0, 18.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
                ..shape((9.0, 9.0), 0.0, 13.0)
            },
        ),
        (
            "two opposite corners past each other both ways",
            masked(Shape {
                corners: [(16.0, 16.0), (0.0, 0.0), (16.0, 16.0), (0.0, 0.0)],
                ..card(0.0, 0.0)
            }),
        ),
        (
            "opposite corners past each other down a wide box",
            Shape {
                corners: [(11.0, 11.0), (2.0, 2.0), (11.0, 11.0), (2.0, 2.0)],
                ..card(0.0, 7.0)
            },
        ),
        (
            "opposite corners past each other across a tall box",
            Shape {
                corners: [(2.0, 2.0), (11.0, 11.0), (4.0, 4.0), (11.0, 11.0)],
                ..shape((9.0, 12.0), 0.0, 7.0)
            },
        ),
        (
            "radius 4 stretched five times",
            mapped(shape((5.0, 9.0), 4.0, 13.0), stretched(5.0)),
        ),
        (
            "radius 2 stretched five times",
            masked(mapped(shape((5.0, 9.0), 2.0, 0.0), stretched(5.0))),
        ),
        (
            "a square corner that leans by a tenth",
            mapped(card(0.0, 9.0), skewed(0.1)),
        ),
        (
            "a skewed square corner",
            masked(mapped(card(0.0, 0.0), skewed(1.0))),
        ),
        (
            "a skewed corner of radius 4",
            mapped(card(4.0, 10.0), skewed(1.0)),
        ),
        (
            "a corner of radius 4 skewed twice",
            masked(mapped(card(4.0, 0.0), skewed(2.0))),
        ),
        (
            "a card squeezed to a pixel",
            masked(mapped(
                shape((24.0, 20.0), 12.0, 0.0),
                Matrix4::scaling(1.0, 0.025, 1.0),
            )),
        ),
        (
            "a circle squeezed to a pixel",
            Shape {
                within: 26.0,
                ..masked(mapped(shape((24.0, 24.0), 24.0, 0.0), stretched(0.02)))
            },
        ),
        ("a circle 0.6 across", shape((0.3, 0.3), 0.3, 14.0)),
        ("a circle 1.1 across", shape((0.55, 0.55), 0.55, 17.0)),
        ("a circle 2 across", shape((1.0, 1.0), 1.0, 12.0)),
        ("a pill 0.8 wide", shape((0.4, 12.0), 0.4, 16.0)),
        ("a band 0.3 wide", shape((0.15, 12.0), 0.0, 18.0)),
    ];
    let mut stage = Stage::new((SIZE, SIZE));
    let mut off = Vec::new();
    for (what, row) in rows {
        let (half, corners) = (row.half, row.corners);
        let widest = corners
            .iter()
            .fold((0.0_f64, 0.0_f64), |a, b| (a.0.max(b.0), a.1.max(b.1)));
        let mut worst = (0.0, String::new());
        for (angle, at) in [
            (-1e-3_f64, (32.25, 31.6)),
            (1e-3, (32.0, 32.0)),
            (1e-3, (32.5, 32.5)),
            (0.2, (32.0, 32.3)),
            (0.45, (31.7, 32.1)),
            (0.785, (32.4, 32.2)),
            (2.2, (32.1, 31.9)),
        ] {
            let place =
                Matrix4::translation(at.0, at.1, 0.0) * Matrix4::rotation_z(angle) * row.map;
            let bounds = Rect::from_ltrb(-half.0, -half.1, half.0, half.1);
            let rendered = stage
                .frame(|painter| {
                    // A moving frame fits nothing to the device grid.
                    painter
                        .state
                        .concat(&place, flui_layer::TransformMotion::Moving);
                    let [tl, tr, br, bl] = corners.map(|(x, y)| Radius::elliptical(x, y));
                    if row.superellipse {
                        painter.clip_rsuperellipse(
                            RSuperellipse::from_rect_and_corners(bounds, tl, tr, br, bl),
                            Clip::AntiAlias,
                        );
                    } else {
                        painter.clip_rrect(
                            RRect::from_rect_and_corners(bounds, tl, tr, br, bl),
                            Clip::AntiAlias,
                        );
                    }
                    painter.draw_rect(
                        Rect::from_ltrb(-200.0, -200.0, 200.0, 200.0),
                        &Paint::fill(Color::WHITE).with_anti_alias(false),
                    );
                })
                .expect("one clip fits a frame");
            if rendered.work.clip_masks != row.masks {
                off.push(format!("{what}: {} masks", rendered.work.clip_masks));
            }
            let back = place.try_inverse().expect("the shape has an area");
            // How far a pixel reaches from its centre along each axis of the
            // shape.
            let origin = back.transform_point(0.0, 0.0);
            let (right, down) = (
                back.transform_point(0.5, 0.0),
                back.transform_point(0.0, 0.5),
            );
            let reach = (
                (right.0 - origin.0).abs() + (down.0 - origin.0).abs(),
                (right.1 - origin.1).abs() + (down.1 - origin.1).abs(),
            );
            let power = if row.superellipse { 4 } else { 2 };
            let inside = |(x, y): (f64, f64)| {
                let (x, y) = back.transform_point(x, y);
                let signs = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
                x.abs() <= half.0
                    && y.abs() <= half.1
                    && std::iter::zip(corners, signs).all(|(corner, sign)| {
                        let into = (
                            sign.0 * x - half.0 + corner.0,
                            sign.1 * y - half.1 + corner.1,
                        );
                        into.0 <= 0.0
                            || into.1 <= 0.0
                            || (into.0 / corner.0).powi(power) + (into.1 / corner.1).powi(power)
                                <= 1.0
                    })
            };
            for index in 0..(SIZE * SIZE) as usize {
                let (x, y) = (
                    (index % SIZE as usize) as f64,
                    (index / SIZE as usize) as f64,
                );
                let centre = back.transform_point(x + 0.5, y + 0.5);
                let past = (centre.0.abs() - half.0, centre.1.abs() - half.1);
                let area = if past.0 >= reach.0 || past.1 >= reach.1 {
                    0.0
                } else if past.0 <= -reach.0
                    && past.1 <= -reach.1
                    && (past.0 <= -reach.0 - widest.0 || past.1 <= -reach.1 - widest.1)
                {
                    255.0
                } else {
                    let step = |sample: u32| (f64::from(sample) + 0.5) / f64::from(SAMPLES);
                    let held = (0..SAMPLES * SAMPLES)
                        .filter(|sample| {
                            inside((x + step(sample % SAMPLES), y + step(sample / SAMPLES)))
                        })
                        .count();
                    held as f64 / f64::from(SAMPLES * SAMPLES) * 255.0
                };
                let drawn = f64::from(rendered.pixels[index * 4]);
                if (drawn - area).abs() > worst.0 {
                    worst = (
                        (drawn - area).abs(),
                        format!("turned {angle}, pixel ({x}, {y}): {drawn} for {area:.1}"),
                    );
                }
            }
        }
        if worst.0 > row.within {
            off.push(format!("{what}, {}", worst.1));
        }
    }
    assert!(off.is_empty(), "{off:#?}");
}

/// A rounded clip in coordinates far from the origin, a chart scrolled along
/// its time axis, cuts where the same clip near it does: the slot holds each
/// side by its own coordinate in root pixels, summed in `f64`.
///
/// Red-check: with the sides summed in `f32`, 441 channels of the frame are off
/// by more than a level at 1.0e7.
/// ```diff
/// src/record/clip_slot.rs
/// -        let centre =
/// -            dvec2(axes[0].dot(shift), axes[1].dot(shift)) + dvec2(centre.x, centre.y) * pixels;
/// +        let centre = (dvec2(axes[0].dot(shift), axes[1].dot(shift)).as_vec2()
/// +            + (dvec2(centre.x, centre.y) * pixels).as_vec2())
/// +        .as_dvec2();
/// ```
#[test]
fn a_rounded_clip_far_from_the_origin_cuts_where_it_stands() {
    const SIZE: u32 = 64;
    let mut stage = Stage::new((SIZE, SIZE));
    let mut card = |from: f64| {
        let rendered = stage
            .frame(|painter| {
                painter.rotate(0.2);
                painter.translate(Offset::new(-from, -from));
                painter.clip_rrect(
                    RRect::from_rect_circular(
                        Rect::from_xywh(from + 20.25, from + 8.5, 30.0, 24.0),
                        6.0,
                    ),
                    Clip::AntiAlias,
                );
                painter.draw_rect(
                    Rect::from_ltrb(from - 100.0, from - 100.0, from + 100.0, from + 100.0),
                    &Paint::fill(Color::WHITE).with_anti_alias(false),
                );
            })
            .expect("a clip far from the origin fits a frame");
        assert_eq!(rendered.work.clip_masks, 0, "cut by its slot");
        rendered.pixels
    };
    let near = card(0.0);
    for from in [1.0e6, 1.0e7, 1.0e9] {
        let far = card(from);
        let off = near
            .iter()
            .zip(&far)
            .filter(|(near, far)| near.abs_diff(**far) > 1)
            .count();
        assert_eq!(off, 0, "at {from}: {off} channels of the frame");
    }
}

/// A rounded clip thinner than a pixel leaves its area of what it cuts,
/// wherever it stands between two pixels. The clip leans by a pixel and a half
/// over its length, so its rows meet every phase.
///
/// Red-check: with the coverage bounded by the nearer side of each axis alone,
/// the thinnest covers 9 pixels for its area of 8.
/// ```diff
/// src/shaders/include/clip.wgsl
/// -            let across = min(cutByLine(-within.x, shape.axes.xz).inside, size.x);
/// -            let down = min(cutByLine(-within.y, shape.axes.yw).inside, size.y);
/// +            let across = cutByLine(-within.x, shape.axes.xz).inside;
/// +            let down = cutByLine(-within.y, shape.axes.yw).inside;
/// ```
#[test]
fn a_rounded_clip_thinner_than_a_pixel_leaves_its_area() {
    const SIZE: u32 = 48;
    const LENGTH: f64 = 32.0;
    let mut stage = Stage::new((SIZE, SIZE));
    for width in [0.25, 0.5, 0.75] {
        for phase in [0.0, 0.3, 0.6] {
            let rendered = stage
                .frame(|painter| {
                    painter.rotate(0.05);
                    painter.clip_rrect(
                        RRect::from_rect_circular(
                            Rect::from_xywh(24.0 + phase, 8.0, width, LENGTH),
                            width / 4.0,
                        ),
                        Clip::AntiAlias,
                    );
                    painter.draw_rect(
                        Rect::from_ltrb(-100.0, -100.0, 100.0, 100.0),
                        &Paint::fill(Color::WHITE).with_anti_alias(false),
                    );
                })
                .expect("one clip fits a frame");
            let covered = rendered
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| f64::from(pixel[0]) / 255.0)
                .sum::<f64>();
            let area = width * LENGTH;
            assert!(
                (covered - area).abs() <= 0.03 * LENGTH,
                "{width} wide at {phase}: {covered:.2} pixels for an area of {area}"
            );
        }
    }
}

/// A rounded clip of any size cuts where its corners are, by its slot: a
/// timeline's card of 1.2 million pixels whose end is in view, a card zoomed
/// to twenty million, and a card that grows from nothing about a point far
/// from its origin.
///
/// Red-check: with the sides summed in `f32`, the zoomed card is 6 levels off.
/// ```diff
/// src/record/clip_slot.rs
/// -        let centre =
/// -            dvec2(axes[0].dot(shift), axes[1].dot(shift)) + dvec2(centre.x, centre.y) * pixels;
/// +        let centre = (dvec2(axes[0].dot(shift), axes[1].dot(shift)).as_vec2()
/// +            + (dvec2(centre.x, centre.y) * pixels).as_vec2())
/// +        .as_dvec2();
/// ```
/// With a shape under two pixels left to a mask, the growing card takes one.
/// ```diff
/// src/record/clip_slot.rs
/// -        let radii = corners.map(|corner| {
/// +        if size.max_element() < 2.0 {
/// +            return None;
/// +        }
/// +        let radii = corners.map(|corner| {
/// ```
#[test]
fn a_rounded_clip_of_any_size_cuts_where_its_corners_are() {
    const SIZE: u32 = 64;
    const RADIUS: f64 = 10.0;
    let mut stage = Stage::new((SIZE, SIZE));
    // A card whose device bounds and radius are `scale` times these, with its
    // `corner` in view, over the whole frame.
    let mut card = |bounds: Rect<f64>, radius: f64, scale: f64, corner: (f64, f64)| {
        // Turned, so nothing fits the device grid.
        let place = Matrix4::translation(30.3, 30.7, 0.0)
            * Matrix4::rotation_z(0.3)
            * Matrix4::scaling(scale, scale, 1.0)
            * Matrix4::translation(-corner.0, -corner.1, 0.0);
        let back = Matrix4::translation(corner.0, corner.1, 0.0)
            * Matrix4::scaling(scale.recip(), scale.recip(), 1.0)
            * Matrix4::rotation_z(-0.3)
            * Matrix4::translation(-30.3, -30.7, 0.0);
        stage
            .frame(|painter| {
                painter
                    .state
                    .concat(&place, flui_layer::TransformMotion::Moving);
                painter.clip_rrect(RRect::from_rect_circular(bounds, radius), Clip::AntiAlias);
                painter
                    .state
                    .concat(&back, flui_layer::TransformMotion::Moving);
                painter.draw_rect(
                    Rect::from_ltrb(-8.0, -8.0, 72.0, 72.0),
                    &Paint::fill(Color::WHITE).with_anti_alias(false),
                );
            })
            .unwrap_or_else(|refused| panic!("{bounds:?} at {scale}: {refused}"))
    };
    let farthest = |one: &Rendered, other: &Rendered| {
        std::iter::zip(&one.pixels, &other.pixels)
            .map(|(one, other)| one.abs_diff(*other))
            .max()
            .expect("the frame has pixels")
    };

    let near = card(
        Rect::from_ltrb(-200.0, -200.0, 0.0, 0.0),
        RADIUS,
        1.0,
        (0.0, 0.0),
    );
    let partly = near.pixels.as_chunks::<4>().0.iter();
    let partly = partly.filter(|pixel| (8..248).contains(&pixel[0])).count();
    assert!(partly > 50, "{partly} pixels on the edge of the card");
    let long = card(
        Rect::from_ltrb(-1.2e6, -200.0, 0.0, 0.0),
        RADIUS,
        1.0,
        (0.0, 0.0),
    );
    assert_eq!(long.work.clip_masks, 0, "cut by its slot");
    assert!(farthest(&near, &long) <= 1, "{}", farthest(&near, &long));
    let zoomed = card(
        Rect::from_ltrb(-1000.0, -1000.0, 0.0, 0.0),
        RADIUS / 2.0e4,
        2.0e4,
        (0.0, 0.0),
    );
    assert_eq!(zoomed.work.clip_masks, 0, "cut by its slot");
    assert!(
        farthest(&near, &zoomed) <= 1,
        "{}",
        farthest(&near, &zoomed)
    );

    for scale in [0.02, 1.0e-5, 1.0e-9] {
        let grown = card(
            Rect::from_ltrb(980.0, 985.0, 1030.0, 1025.0),
            6.0,
            scale,
            (1000.0, 1000.0),
        );
        assert_eq!(grown.work.clip_masks, 0, "cut by its slot at {scale}");
        let covered = grown.pixels.as_chunks::<4>().0.iter();
        let covered = covered
            .map(|pixel| f64::from(pixel[0]) / 255.0)
            .sum::<f64>();
        // The card without what its four corners leave out.
        let area = (50.0 * 40.0 - (4.0 - std::f64::consts::PI) * 6.0 * 6.0) * scale * scale;
        assert!(
            (covered - area).abs() <= 0.02,
            "{covered:.3} pixels for an area of {area:.3} at {scale}"
        );
    }
}

/// A rounded clip squeezed along one axis to nothing, a card or a circle turned
/// to its edge, leaves its area of a draw that is not squeezed with it: no pixel
/// beside the line it has become, nor past its end. An exact quarter turn leaves
/// a cosine of 6e-17 in place of zero.
///
/// Red-check: with a slot for every shape, near or not (`ClipSlot::placed`), the
/// upright card squeezed by 1e-5 leaves 54 levels in a pixel beside it.
/// ```diff
/// src/record/clip_slot.rs
/// -        if !is_near && reading != Reading::Edge {
/// +        if false && !is_near && reading != Reading::Edge {
/// ```
#[test]
fn a_rounded_clip_squeezed_to_a_line_leaves_nothing_beside_it() {
    const SIZE: u32 = 96;
    let mut stage = Stage::new((SIZE, SIZE));
    let card = RRect::from_rect_circular(Rect::from_ltrb(-25.0, -20.0, 25.0, 20.0), 6.0);
    // Its end is in the middle of the frame, where the line is under a sixteenth
    // of a pixel wide.
    let circle = RRect::from_rect_circular(Rect::from_ltrb(-2000.0, 0.0, 2000.0, 4000.0), 2000.0);
    for (name, shape, squeezed) in [
        ("card", card, 1.0e-5),
        ("card", card, 5.0e-7),
        ("card", card, 6.0e-17),
        ("circle", circle, 4.5e-5),
    ] {
        for angle in [0.0, 0.3, std::f64::consts::FRAC_PI_4] {
            let rendered = stage
                .frame(|painter| {
                    let place = Matrix4::translation(48.3, 48.7, 0.0)
                        * Matrix4::rotation_z(angle)
                        * Matrix4::scaling(squeezed, 1.0, 1.0);
                    painter
                        .state
                        .concat(&place, flui_layer::TransformMotion::Moving);
                    painter.clip_rrect(shape, Clip::AntiAlias);
                    let back = Matrix4::scaling(squeezed.recip(), 1.0, 1.0);
                    painter
                        .state
                        .concat(&back, flui_layer::TransformMotion::Moving);
                    painter.draw_rect(
                        Rect::from_ltrb(-96.0, -96.0, 96.0, 96.0),
                        &Paint::fill(Color::WHITE).with_anti_alias(false),
                    );
                })
                .expect("a clip squeezed to a line fits a frame");
            let what = format!("a {name} squeezed by {squeezed}, turned {angle}");
            // How far a pixel is from the line the shape has become.
            let along = glam::dvec2(-angle.sin(), angle.cos());
            let (from, to) = (shape.rect.top(), shape.rect.bottom());
            let beside = |index: usize| {
                let (x, y) = (index as u32 % SIZE, index as u32 / SIZE);
                let pixel = glam::dvec2(f64::from(x) + 0.5 - 48.3, f64::from(y) + 0.5 - 48.7);
                let nearest = pixel.dot(along).clamp(from, to);
                pixel.distance(along * nearest)
            };
            // A line may run through eight of the 64 samples of a pixel.
            for (index, pixel) in rendered.pixels.as_chunks::<4>().0.iter().enumerate() {
                let most = if beside(index) <= 1.0 { 32 } else { 0 };
                assert!(pixel[0] <= most, "{what}: pixel {index} is {}", pixel[0]);
            }
        }
    }
}

/// A rounded clip cuts a draw of each kind the pass that tests depth has a
/// pipeline for, over a page of four opaque quarters that lets the segment take
/// that pass: the page shows in the corner of the card, and the card beside it. A
/// gradient and a shadow have no instance there that names a slot, and the page hides too little
/// for the pass to draw them as the ordered one does (`hides_enough`).
///
/// Red-check: with a gradient admitted under a slot (`has_compact_draws`), its
/// card keeps its corners.
/// ```diff
/// src/replay/flush/early_z.rs
/// -        DrawRun::LinearGradient(_) => clip != ClipForm::Slot && draws_plain_boxes(segment, run),
/// +        DrawRun::LinearGradient(_) => draws_plain_boxes(segment, run),
/// ```
/// With the slot left unread in `rect_rounded_z.wgsl`, so do the first three.
/// ```diff
/// src/shaders/rect_rounded_z.wgsl
/// -    out.clip_place = placeInClip(instance.clip_id, device_pos);
/// +    out.clip_place = vec2<f32>(0.0);
/// ```
#[test]
fn a_rounded_clip_cuts_each_kind_of_draw_over_an_opaque_page() {
    use flui_foundation::geometry::Point;
    use flui_painting::{
        BlurSigma, BoxShadowSide,
        paint::{Shader, TileMode},
    };

    /// Its name, whether the pass that tests depth draws it, and how it is drawn.
    type Kind = (&'static str, bool, fn(&mut FramePainter, Rect<f64>, Paint));

    const SIZE: u32 = 64;
    const KINDS: [Kind; 5] = [
        ("a rectangle", true, |painter, card, red| {
            painter.draw_rect(card, &red);
        }),
        ("a rounded box", true, |painter, card, red| {
            painter.draw_rrect(RRect::from_rect_circular(card, 1.0), &red);
        }),
        ("a circle", true, |painter, _, red| {
            painter.draw_circle(Point::new(32.0, 32.0), 40.0, &red);
        }),
        ("a gradient", false, |painter, card, red| {
            let across = Shader::linear_gradient(
                Offset::new(8.0, 0.0),
                Offset::new(56.0, 0.0),
                [Color::RED, Color::RED],
                TileMode::Clamp,
            );
            painter.draw_rect(card, &red.with_shader(across));
        }),
        ("a shadow", false, |painter, card, _| {
            painter.draw_box_shadow(
                RRect::from_rect_circular(card.inflate(8.0, 8.0), 0.0),
                BoxShadowSide::Outer,
                Offset::ZERO,
                BlurSigma::try_new(0.5).expect("half a pixel"),
                Color::RED,
            );
        }),
    ];
    let mut stage = Stage::new((SIZE, SIZE));
    let card = Rect::from_ltrb(8.0, 8.0, 56.0, 56.0);
    for (kind, tests_depth, draw) in KINDS {
        let rendered = stage
            .frame(|painter| {
                white_quarters(painter);
                painter.save();
                painter.clip_rrect(RRect::from_rect_circular(card, 24.0), Clip::AntiAlias);
                draw(painter, card, Paint::fill(Color::RED));
                painter.restore();
            })
            .expect("a card fits a frame");
        let at = |x: usize, y: usize| rendered.pixels.as_chunks::<4>().0[y * SIZE as usize + x];
        assert_eq!(
            rendered.early_z_passes,
            usize::from(tests_depth),
            "{kind}: the pass"
        );
        assert_eq!(at(10, 10), [255; 4], "{kind} is cut at its corner");
        assert_eq!(at(32, 32), [255, 0, 0, 255], "{kind} is drawn");
    }
}

/// A page of 64 by 64 white pixels in four opaque rectangles: as many as the pass
/// that tests depth asks for.
fn white_quarters(painter: &mut FramePainter) {
    for (left, top) in [(0.0, 0.0), (32.0, 0.0), (0.0, 32.0), (32.0, 32.0)] {
        painter.draw_rect(
            Rect::from_xywh(left, top, 32.0, 32.0),
            &Paint::fill(Color::WHITE),
        );
    }
}

/// A rounded clip cuts letters in the pass that tests depth as it does in the
/// ordered one, which an invisible box with elliptical corners sends the same
/// frame to.
///
/// Red-check: with the slot left unread in `glyph_compact_z.wgsl`, the letters
/// at the corners of the clip differ.
/// ```diff
/// src/shaders/glyph_compact_z.wgsl
/// -    out.clip_place = placeInClip(clip_id, world_pos);
/// +    out.clip_place = vec2<f32>(0.0);
/// ```
#[test]
fn a_rounded_clip_cuts_letters_alike_in_both_passes() {
    use flui_foundation::geometry::Point;
    use flui_painting::{
        FontCollection,
        typography::{TextSpan, TextStyle},
    };

    let line = crate::tests::support::shaped_paragraph(
        &FontCollection::new(),
        TextSpan::styled("HHHHHHHHHH", TextStyle::new().with_font_size(16.0)),
    );
    let mut stage = Stage::new((64, 64));
    let mut lines = |clipped: bool, ordered: bool| {
        stage
            .frame(|painter| {
                white_quarters(painter);
                if ordered {
                    painter.draw_rrect(
                        RRect::from_rect_and_corners(
                            Rect::from_ltrb(20.0, 20.0, 44.0, 44.0),
                            Radius::elliptical(8.0, 4.0),
                            Radius::ZERO,
                            Radius::ZERO,
                            Radius::ZERO,
                        ),
                        &Paint::fill(Color::WHITE),
                    );
                }
                painter.save();
                if clipped {
                    let card = Rect::from_ltrb(4.0, 4.0, 60.0, 60.0);
                    painter.clip_rrect(RRect::from_rect_circular(card, 28.0), Clip::AntiAlias);
                }
                for top in [0.0, 14.0, 28.0, 42.0] {
                    painter.draw_paragraph(&line, Point::new(2.0, top), Color::BLACK);
                }
                painter.restore();
            })
            .expect("four lines fit a frame")
    };
    let [whole, depth, ordered] = [(false, false), (true, false), (true, true)]
        .map(|(clipped, ordered)| lines(clipped, ordered));
    assert_eq!((depth.early_z_passes, ordered.early_z_passes), (1, 0));
    // The sampler weighs texels in steps of 1/256: a texel read at its centre may be a step of coverage off,
    // which the correction for black letters makes several levels of.
    let row = *CoverageTable::skia_default().row(0);
    let step = row
        .windows(2)
        .map(|of| of[1] - of[0])
        .max()
        .expect("a row of 256");
    let mut cut = 0;
    for (at, (&one, &other)) in depth.pixels.iter().zip(&ordered.pixels).enumerate() {
        let pixel = (at / 4 % 64, at / 4 / 64);
        assert!(
            one.abs_diff(other) <= 1 + step,
            "pixel {pixel:?}: {one} in one pass, {other} in the other"
        );
        cut += usize::from(one.abs_diff(whole.pixels[at]) > 128);
    }
    assert!(cut > 300, "the clip cuts letters: {cut}");
}

/// A large fill without a rounded clip takes the pipeline whose shader holds
/// none, beside a clipped card of its segment, in the ordered pass and in the
/// one that tests depth: the code of a clip slows a fill down even where it cuts
/// nothing. A small one is drawn with the clipped card, for a call costs more
/// than its few pixels. The opaque page under them is neither: the depth pass
/// draws it ahead of both, however large it is.
///
/// Red-check: with every rectangle of a run left to the pipeline of its clip, the
/// large card takes the pipeline of the first.
/// ```diff
/// src/replay/flush/clip_stretch.rs
/// -            (rect.clip_id != 0, scaled(width * height, rect.transform))
/// +            (true, scaled(width * height, rect.transform))
/// ```
/// With `MAX_PLAIN_AREA` at zero the small one takes a pipeline of its own.
/// ```diff
/// src/replay/flush/clip_stretch.rs
/// -const MAX_PLAIN_AREA: f32 = 262_144.0;
/// +const MAX_PLAIN_AREA: f32 = 0.0;
/// ```
#[test]
fn a_large_unclipped_fill_beside_a_clipped_one_takes_the_pipeline_without_a_clip() {
    use flui_foundation::geometry::Point;

    let mut stage = Stage::new((512, 400));
    let mut frame = |tests_depth: bool, side: f64, clipped: bool| {
        stage
            .frame(|painter| {
                if tests_depth {
                    painter.draw_rect(
                        Rect::from_xywh(0.0, 0.0, 512.0, 400.0),
                        &Paint::fill(Color::WHITE),
                    );
                } else {
                    // Nothing opaque lies over the path, so the frame has no use for a depth.
                    let mut path = Path::new();
                    path.move_to(Point::new(2.0, 2.0));
                    path.line_to(Point::new(90.0, 40.0));
                    path.line_to(Point::new(20.0, 90.0));
                    path.close();
                    painter.draw_path(&path, &Paint::fill(Color::BLUE));
                }
                for (left, side, clipped) in [
                    (8.0, 30.0, true),
                    (50.0, 30.0, true),
                    (100.0, side, clipped),
                ] {
                    let card =
                        RRect::from_rect_circular(Rect::from_xywh(left, 8.0, side, side), 6.0);
                    painter.save();
                    if clipped {
                        painter.clip_rrect(card, Clip::AntiAlias);
                    }
                    painter.draw_rrect(card, &Paint::fill(Color::rgba(200, 0, 0, 200)));
                    painter.restore();
                }
            })
            .expect("three cards fit a frame")
    };
    let mut binds = |tests_depth: bool, side: f64, clipped: bool| {
        let rendered = frame(tests_depth, side, clipped);
        assert_eq!(rendered.early_z_passes, usize::from(tests_depth));
        rendered.work.pipeline_binds
    };
    for tests_depth in [false, true] {
        for (side, own) in [(40.0, 0), (280.0, 0), (520.0, 1)] {
            assert_eq!(
                binds(tests_depth, side, false),
                binds(tests_depth, side, true) + own,
                "a card of {side} pixels a side, in the depth pass: {tests_depth}"
            );
        }
    }
}

/// A draw of any kind, a group and a backdrop among them, is cut at its clip's
/// contour, at rest, turned and in a zoom, alone in its frame and beside two
/// more clips, and in a viewport that cuts the card by a hard rectangle. A
/// rectangle is cut by its draws' scissor or slot, and a rounded clip by the
/// slot where that is near the shape, so none of them resolves a mask, whatever
/// is drawn. A corner ten times longer than wide is no slot's, a turned
/// viewport is no scissor, and a turned backdrop has a box of its own beside its
/// clip, so each of those takes one mask a card.
///
/// A turned frame fits nothing to the device grid, and at rest the cards lie
/// on it, so the contour stands where the clip does (ADR-0425 §4).
///
/// Red-check: with every rounded clip left to a mask, each slot row counts a
/// mask a card.
/// ```diff
/// src/record/clip_slot.rs
/// -        if !is_near && reading != Reading::Edge {
/// +        if reading != Reading::Edge {
/// ```
/// With an elliptical corner laid out as a circle of its longer radius, the
/// elliptical ones are cut as circles.
/// ```diff
/// src/record/clip_slot.rs
/// -            let radii = dvec2(corner.x, corner.y) * pixels;
/// +            let radii = dvec2(corner.x.max(corner.y), corner.x.max(corner.y)) * pixels;
/// ```
/// With the slot a draw names left unread, its card keeps its corners.
/// ```diff
/// src/shaders/include/clip_table.wgsl
/// -    return placeInShape(clip_table.entries[entry].axes, clip_table.entries[entry].middle, world_pos);
/// +    return vec2<f32>(0.0);
/// ```
#[test]
fn a_draw_of_any_kind_is_cut_at_the_contour_of_a_rounded_clip() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{
        BlendMode, ColorFilter, ColorMatrix, Image, ImageFilter, Shader, TileMode,
    };

    const SIZE: (u32, u32) = (400, 300);
    const CARDS: [Rect<f64>; 3] = [
        Rect::from_ltrb(5.0, 5.0, 95.0, 65.0),
        Rect::from_ltrb(100.0, 5.0, 190.0, 65.0),
        Rect::from_ltrb(5.0, 75.0, 95.0, 135.0),
    ];
    const CORNER: Radius<f64> = Radius::elliptical(30.0, 10.0);
    const ROUND: Radius<f64> = Radius::circular(24.0);
    const BACKDROP: &str = "a backdrop";
    const A_RECTANGLE: &str = "a rectangle";
    const TURNED: &str = "turned and stretched";
    const IN_A_ZOOM: &str = "in a zoom";
    /// Levels a pixel of the edge may be off its contour on average: a chord of
    /// the contour lies inside the curve by two thirds of its tenth of a pixel.
    const DRIFT: i32 = 17;
    let image = Image::from_rgba8(32, 32, [255, 0, 0, 255].repeat(32 * 32));
    let mut stage = Stage::new(SIZE);
    // A word tall enough that a stem of it is solid ink for a corner to cut,
    // and where the first such block lies from the paragraph's origin.
    const SOLID: usize = 12;
    let word = super::glyph_route::paragraph(160.0);
    let alone = stage
        .frame(|painter| painter.draw_paragraph(&word, Point::new(0.0, 0.0), Color::RED))
        .expect("the frame of the word renders");
    let width = SIZE.0 as usize;
    let stem = (0..(SIZE.1 as usize - SOLID) * width)
        .filter(|at| at % width <= width - SOLID)
        .find(|at| {
            (0..SOLID * SOLID)
                .all(|cell| alone.pixels[(at + cell / SOLID * width + cell % SOLID) * 4] == 255)
        })
        .map(|at| ((at % width) as f64, (at / width) as f64))
        .expect("the word has a stem of solid ink");
    type Draw<'a> = Box<dyn Fn(&mut FramePainter, Rect<f64>) + 'a>;
    let redden = ImageFilter::Matrix(ColorMatrix::new([
        0.0, 0.0, 0.0, 0.0, 1.0, // red
        0.0, 0.0, 0.0, 0.0, 0.0, // green
        0.0, 0.0, 0.0, 0.0, 0.0, // blue
        0.0, 0.0, 0.0, 1.0, 0.0, // alpha
    ]));
    let draws: [(&str, Draw<'_>); 11] = [
        (
            A_RECTANGLE,
            Box::new(|painter, card| painter.draw_rect(card, &Paint::fill(Color::RED))),
        ),
        (
            "a filled path",
            Box::new(|painter, card| {
                let mut path = Path::new();
                path.move_to(Point::new(card.left(), card.top()));
                path.line_to(Point::new(card.right(), card.top()));
                path.line_to(Point::new(card.right(), card.bottom()));
                path.line_to(Point::new(card.left(), card.bottom()));
                path.close();
                painter.draw_path(&path, &Paint::fill(Color::RED));
            }),
        ),
        (
            "a gradient",
            Box::new(|painter, card| {
                let across = Shader::linear_gradient(
                    Offset::new(card.left(), card.top()),
                    Offset::new(card.right(), card.top()),
                    [Color::RED, Color::RED],
                    TileMode::Clamp,
                );
                painter.draw_rect(card, &Paint::fill(Color::RED).with_shader(across));
            }),
        ),
        (
            "an image",
            Box::new(|painter, card| painter.draw_image(&image, card, BlendMode::SrcOver)),
        ),
        (
            "an image through a colour filter",
            Box::new(|painter, card| {
                let red = ColorFilter::Mode {
                    color: Color::RED,
                    blend_mode: BlendMode::SrcIn,
                };
                painter.draw_image_filtered(&image, card, red, BlendMode::SrcOver);
            }),
        ),
        (
            "a rectangle blended in its own pass",
            Box::new(|painter, card| {
                painter.draw_rect(
                    card,
                    &Paint::fill(Color::RED).with_blend_mode(BlendMode::Lighten),
                );
            }),
        ),
        (
            "a stroke",
            Box::new(|painter, card| painter.draw_rect(card, &Paint::stroke(Color::RED, 40.0))),
        ),
        (
            "a group",
            Box::new(|painter, card| {
                painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 254)));
                painter.draw_rect(card, &Paint::fill(Color::RED));
                painter.restore_layer();
            }),
        ),
        (
            BACKDROP,
            Box::new(|painter, card| {
                painter
                    .record_backdrop_filter(card, &redden, BlendMode::SrcOver, None, None)
                    .expect("the backdrop records");
            }),
        ),
        (
            "an oval past the clip",
            Box::new(|painter, card| {
                painter.draw_oval(card.inflate(30.0, 30.0), &Paint::fill(Color::RED));
            }),
        ),
        (
            "a word",
            Box::new(|painter, card| {
                painter.draw_paragraph(
                    &word,
                    Point::new(card.left() - stem.0, card.top() - stem.1),
                    Color::RED,
                );
            }),
        ),
    ];
    type Placed = fn(&mut FramePainter);
    let placements: [(&str, Placed); 3] = [
        ("at rest", |_| {}),
        (TURNED, |painter| {
            painter.translate(Offset::new(60.0, 4.0));
            painter.rotate(0.2);
            painter.scale(1.5, 1.2);
        }),
        (IN_A_ZOOM, |painter| {
            painter.state.concat(
                &Matrix4::scaling(1.31, 1.27, 1.0),
                flui_layer::TransformMotion::Moving,
            );
        }),
    ];
    let squircle =
        |card, corner| RSuperellipse::from_rect_and_corners(card, corner, corner, corner, corner);
    let rrect = |card| RRect::from_rect_and_corners(card, CORNER, ROUND, Radius::ZERO, CORNER);
    // The part of a card a viewport leaves. It cuts the bottom: llvmpipe keeps
    // the samples of a four-sample pass up to half a pixel past the left and the
    // top of a scissor.
    let viewport = |card: Rect<f64>| {
        Rect::from_ltrb(
            card.left() - 5.0,
            card.top() - 5.0,
            card.right(),
            card.bottom() - 25.0,
        )
    };
    type ClipTo<'a> = &'a dyn Fn(&mut FramePainter, Rect<f64>);
    let contour: fn(&mut FramePainter, Path) = |painter, path| {
        painter.clip_path_operation(
            &contour_of(&path),
            Clip::AntiAlias,
            crate::record::clip_chain::ClipOp::Intersect,
        );
    };
    let long = |card| RRect::from_rect_elliptical(card, 30.0, 3.0);
    // The clip, whether no mask is read for it in each placement, and its contour.
    let clips: [(&str, [bool; 3], ClipTo<'_>, ClipTo<'_>); 6] = [
        (
            "a rounded rectangle of corners ten times longer than wide",
            [false, false, false],
            &|painter, card| painter.clip_rrect(long(card), Clip::AntiAlias),
            &|painter, card| contour(painter, Path::from_rrect(long(card))),
        ),
        (
            "a rounded superellipse of elliptical corners",
            [true, true, true],
            &|painter, card| painter.clip_rsuperellipse(squircle(card, CORNER), Clip::AntiAlias),
            &|painter, card| contour(painter, Path::from_rsuperellipse(squircle(card, CORNER))),
        ),
        (
            "a rounded superellipse",
            [true, true, true],
            &|painter, card| painter.clip_rsuperellipse(squircle(card, ROUND), Clip::AntiAlias),
            &|painter, card| contour(painter, Path::from_rsuperellipse(squircle(card, ROUND))),
        ),
        (
            "a rounded rectangle",
            [true, true, true],
            &|painter, card| painter.clip_rrect(rrect(card), Clip::AntiAlias),
            &|painter, card| contour(painter, Path::from_rrect(rrect(card))),
        ),
        (
            A_RECTANGLE,
            [true, true, true],
            &|painter, card| painter.clip_rect(card.inset(6.0), Clip::AntiAlias),
            &|painter, card| contour(painter, Path::from_rrect(RRect::from_rect(card.inset(6.0)))),
        ),
        (
            "a rounded rectangle in a viewport",
            [true, false, true],
            &|painter, card| {
                painter.clip_rect(viewport(card), Clip::HardEdge);
                painter.clip_rrect(rrect(card), Clip::AntiAlias);
            },
            &|painter, card| {
                painter.clip_rect(viewport(card), Clip::HardEdge);
                contour(painter, Path::from_rrect(rrect(card)));
            },
        ),
    ];
    for (kind, draw) in &draws {
        for (at, (placement, place)) in placements.into_iter().enumerate() {
            for count in [1, CARDS.len()] {
                let mut cards = |clip: ClipTo<'_>, draw: &Draw<'_>| {
                    stage
                        .frame(|painter| {
                            place(painter);
                            for card in &CARDS[..count] {
                                painter.save();
                                clip(painter, *card);
                                draw(painter, *card);
                                painter.restore();
                            }
                        })
                        .expect("the frame of cards renders")
                };
                let bounds = cards(
                    &|painter, card| painter.clip_rect(card, Clip::AntiAlias),
                    draw,
                );
                for (shape, in_a_slot, clip, at_its_contour) in clips {
                    let what = format!("{kind} under {shape}, {placement}, {count} in the frame");
                    // A backdrop of one colour is a rectangle of it, whose pixels
                    // no plan of a filter's passes cuts. Where their box passes the
                    // clip, the clip is all that ends either.
                    let drawn = if *kind == BACKDROP && shape == A_RECTANGLE {
                        &draws[0].1
                    } else {
                        draw
                    };
                    let reference = cards(at_its_contour, drawn);
                    let clipped = cards(clip, draw);
                    // A backdrop's own box is a clip too, turned with the rest.
                    let slotted = in_a_slot[at] && (*kind, placement) != (BACKDROP, TURNED);
                    assert_eq!(
                        clipped.work.clip_masks == 0,
                        slotted,
                        "{what}: {:?}",
                        clipped.work
                    );
                    // Two masks beside each other: one counts samples of the curve,
                    // and the contour's those of chords a tenth of a pixel inside it.
                    // They tell most apart where the clip stands between pixels.
                    let between = placement == IN_A_ZOOM || *kind == BACKDROP;
                    let apart = SAMPLED + if !slotted && between { 25 } else { 0 };
                    let (mut cut, mut fringe, mut drift) = (0, 0, 0);
                    for pixel in 0..(SIZE.0 * SIZE.1) as usize {
                        let (x, y) = (pixel % SIZE.0 as usize, pixel / SIZE.0 as usize);
                        let expected = reference.pixels[pixel * 4];
                        let drawn = clipped.pixels[pixel * 4];
                        assert!(
                            drawn.abs_diff(expected) <= apart,
                            "{what}, pixel ({x}, {y}): {drawn} for the contour's {expected}",
                        );
                        cut += usize::from(bounds.pixels[pixel * 4].abs_diff(expected) > 128);
                        fringe += i32::from(expected != 0 && expected != 255);
                        drift += i32::from(drawn) - i32::from(expected);
                    }
                    assert!(
                        cut >= 30 * count,
                        "{what}: the corners cut {cut} pixels of the draw its bounds keep"
                    );
                    assert!(
                        drift.abs() <= fringe * DRIFT,
                        "{what}: {drift} levels over the {fringe} pixels of the edge"
                    );
                }
            }
        }
    }
}

/// A group clipped to a part of itself keeps each pixel of its content where
/// the unclipped group has it, whatever its texture spans: its composite is a
/// quad cut to the clip, which reads the same part of the texture.
#[test]
fn a_group_cut_by_a_clip_keeps_its_content_in_place() {
    use crate::record::command_ir::ImageFilterSpec;
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{
        BlendMode, BlurStyle, FilterLength, ImageFilter, MaskFilter, TileMode,
    };

    const SIZE: (u32, u32) = (120, 90);
    const PANEL: Rect<f64> = Rect::from_ltrb(10.0, 10.0, 110.0, 80.0);
    // Off the panel's middle on both axes, so that no edge of the part stands
    // where a mirrored or a stretched one would.
    const PART: Rect<f64> = Rect::from_ltrb(31.0, 19.0, 97.0, 58.0);
    const CORNER: f64 = 8.0;
    // Columns and rows of changing brightness: no pixel is like the one beside it.
    let pattern = |painter: &mut FramePainter| {
        for column in 0..20u8 {
            let left = PANEL.left() + f64::from(column) * 5.0;
            painter.draw_rect(
                Rect::from_xywh(left, PANEL.top(), 5.0, PANEL.height()),
                &Paint::fill(Color::rgb(12 * column, 255 - 12 * column, 0)),
            );
        }
        for row in 0..14u8 {
            let top = PANEL.top() + f64::from(row) * 5.0;
            painter.draw_rect(
                Rect::from_xywh(PANEL.left(), top, PANEL.width(), 5.0),
                &Paint::fill(Color::rgba(0, 0, 18 * row, 100)),
            );
        }
    };
    let blur = ImageFilter::blur(FilterLength::new(2.0));
    type Draw<'a> = &'a dyn Fn(&mut FramePainter);
    let nothing: Draw<'_> = &|_| {};
    // What lies under the clip, and the group drawn in it.
    let groups: [(&str, Draw<'_>, Draw<'_>); 4] = [
        ("a layer of an opacity", nothing, &|painter| {
            painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 200)));
            pattern(painter);
            painter.restore_layer();
        }),
        ("a blurred layer", nothing, &|painter| {
            painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
                sigma_x: 2.0,
                sigma_y: 2.0,
                correlation: 0.0,
                tile_mode: TileMode::Decal,
            });
            pattern(painter);
            painter.restore_layer();
        }),
        ("a backdrop", &pattern, &|painter| {
            painter
                .record_backdrop_filter(PANEL, &blur, BlendMode::SrcOver, None, None)
                .expect("the backdrop records");
        }),
        ("a path's shadow", nothing, &|painter| {
            let mut path = Path::new();
            path.move_to(Point::new(PANEL.left(), PANEL.top()));
            path.line_to(Point::new(PANEL.right(), PANEL.top() + 10.0));
            path.line_to(Point::new(PANEL.left() + 30.0, PANEL.bottom()));
            path.close();
            let soft = MaskFilter::blur(BlurStyle::Normal, 7.0).expect("a positive sigma");
            painter.draw_path(&path, &Paint::fill(Color::RED).with_mask_filter(soft));
        }),
    ];
    let clips: [(&str, Draw<'_>); 2] = [
        ("a rectangle", &|painter| {
            painter.clip_rect(PART, Clip::HardEdge);
        }),
        ("a rounded rectangle", &|painter| {
            let round = RRect::from_rect_circular(PART, CORNER);
            painter.clip_rrect(round, Clip::AntiAlias);
        }),
    ];
    let mut stage = Stage::new(SIZE);
    for (group, below, draw) in groups {
        let mut frame = |clip: Draw<'_>, draw: Draw<'_>| {
            stage
                .frame(|painter| {
                    below(painter);
                    painter.save();
                    clip(painter);
                    draw(painter);
                    painter.restore();
                })
                .expect("the frame of the group renders")
        };
        let ground = frame(nothing, nothing);
        let whole = frame(nothing, draw);
        for (clip, clip_to) in clips {
            let part = frame(clip_to, draw);
            assert_eq!(part.work.clip_masks, 0, "{group} under {clip}");
            let (mut kept, mut shades) = (0, std::collections::BTreeSet::new());
            for (at, drawn) in part.pixels.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (at % SIZE.0 as usize, at / SIZE.0 as usize);
                let centre = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let expected = if PART.inset(CORNER).contains(centre) {
                    kept += 1;
                    &whole.pixels[at * 4..][..4]
                } else if !PART.contains(centre) {
                    &ground.pixels[at * 4..][..4]
                } else {
                    continue;
                };
                shades.insert(expected.to_vec());
                assert!(
                    drawn
                        .iter()
                        .zip(expected)
                        .all(|(drawn, expected)| drawn.abs_diff(*expected) <= 1),
                    "{group} under {clip}, pixel ({x}, {y}): {drawn:?} for {expected:?}"
                );
            }
            assert!(
                kept > 1000 && shades.len() > 40,
                "{group} under {clip}: {kept} pixels of {} shades",
                shades.len()
            );
        }
    }
}

/// A group is cut by the clip it owns where its bounds reach past that clip
/// and no scissor of the recording stands there: the whole of a chain a mask
/// is not read for lies in the quad and the slot of its composite.
#[test]
fn a_group_is_cut_by_the_clip_it_owns() {
    use crate::record::command_ir::GroupClip;

    const PANEL: Rect<f64> = Rect::from_ltrb(4.0, 4.0, 60.0, 44.0);
    const PART: Rect<f64> = Rect::from_ltrb(15.0, 9.0, 41.0, 30.0);
    let mut stage = Stage::new((64, 48));
    for (clip, corner) in [("a rectangle", 0.0), ("a rounded rectangle", 6.0)] {
        let group = stage
            .frame(|painter| {
                painter.save();
                if corner == 0.0 {
                    painter.clip_rect(PART, Clip::HardEdge);
                } else {
                    painter.clip_rrect(RRect::from_rect_circular(PART, corner), Clip::AntiAlias);
                }
                let chain = painter.state.clip_chain();
                painter.restore();
                painter.save_layer_clipped(GroupClip { chain }, PANEL);
                painter.draw_rect(PANEL, &Paint::fill(Color::RED));
                painter.restore_layer();
            })
            .expect("the frame of the group renders");
        assert_eq!(group.work.clip_masks, 0, "{clip}");
        let drawn = |x: usize, y: usize| group.pixels[(y * 64 + x) * 4];
        assert_eq!(
            [drawn(28, 9), drawn(28, 29), drawn(15, 20), drawn(40, 20)],
            [255; 4],
            "{clip}: the group fills its clip to the last pixel of each side"
        );
        assert_eq!(
            [drawn(28, 8), drawn(28, 30), drawn(14, 20), drawn(41, 20)],
            [0; 4],
            "{clip}: the group ends where its clip does"
        );
    }
}

/// Hard clips that share a side share no pixel and leave none out, whatever
/// turns them and however far they lie from the origin: a pixel whose centre is
/// on the side is held by one of the two. Each turn here is scaled so that the
/// sides pass through the centres of pixels, and each strip is drawn with half
/// its colour, so a pixel drawn twice is brighter than one drawn once.
///
/// Red-check: with both sides of a hard slot closed, the strips of every turn
/// that takes a slot draw the pixels of their common sides twice.
/// ```diff
/// src/record/clip_slot.rs
/// -        [up(sides.x), -next_past(-up(sides.y))]
/// +        [up(sides.x), up(sides.y)]
/// @@
/// -        [next_past(down(sides.x)), down(sides.y)]
/// +        [down(sides.x), down(sides.y)]
/// ```
#[test]
fn hard_clips_side_by_side_draw_each_pixel_once() {
    // The strips lie from -3 to 12 across and from -20 to 20 down. The side at 0
    // goes through the origin of the screen in the turn back by an eighth.
    const SIDES: [f64; 4] = [-3.0, 0.0, 5.0, 12.0];
    // Where the strips' first axis points on the screen, in whole pixels.
    const TURNS: [(&str, (f64, f64)); 10] = [
        ("upright, from the middle of a pixel", (1.0, 0.0)),
        ("a quarter turned", (0.0, 1.0)),
        ("a quarter turned back", (0.0, -1.0)),
        ("an eighth turned", (1.0, 1.0)),
        ("an eighth turned back", (1.0, -1.0)),
        ("three eighths turned", (-1.0, 1.0)),
        ("one in two", (2.0, 1.0)),
        ("two in one, back", (1.0, -2.0)),
        ("three in four", (4.0, 3.0)),
        ("one in three, half round", (-3.0, -1.0)),
    ];
    const SEEN: usize = 96;
    let half = Color::rgba(255, 255, 255, 128);
    for width in [SEEN, 4096] {
        let mut stage = Stage::new((width as u32, SEEN as u32));
        let left = width - SEEN;
        let once = drawn_once(&mut stage, half);
        for (what, (across_x, across_y)) in TURNS {
            let length = across_x.hypot(across_y);
            // A step of one whole line of centres, and at least two pixels wide.
            let scale = (2.0 * length).ceil() / length;
            let turn = Matrix4::translation(left as f64 + 48.5, 48.5, 0.0)
                * Matrix4::rotation_z(across_y.atan2(across_x))
                * Matrix4::scaling(scale, scale, 1.0);
            let strips = stage
                .frame(|painter| {
                    painter
                        .state
                        .concat(&turn, flui_layer::TransformMotion::Moving);
                    for sides in SIDES.windows(2) {
                        painter.save();
                        let strip = Rect::from_ltrb(sides[0], -20.0, sides[1], 20.0);
                        painter.clip_rect(strip, Clip::HardEdge);
                        painter.draw_rect(
                            Rect::from_ltrb(-60.0, -60.0, 60.0, 60.0),
                            &Paint::fill(half).with_anti_alias(false),
                        );
                        painter.restore();
                    }
                })
                .expect("the frame of the strips renders");
            assert_eq!(strips.work.clip_masks, 0, "{what}");
            let back = turn.try_inverse().expect("a turn has an inverse");
            let (mut held, mut on_a_side) = (0, 0);
            for (at, drawn) in strips.pixels.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (at % width, at / width);
                if x < left {
                    continue;
                }
                let (across, down) = back.transform_point(x as f64 + 0.5, y as f64 + 0.5);
                let from_a_side = |sides: &[f64], at: f64| {
                    sides
                        .iter()
                        .map(|side| (side - at).abs())
                        .fold(f64::INFINITY, f64::min)
                };
                // One of the two shapes beside an outer side is not drawn here.
                let outer =
                    from_a_side(&[-3.0, 12.0], across).min(from_a_side(&[-20.0, 20.0], down));
                if outer < 1e-3 {
                    continue;
                }
                let inside = (-3.0..12.0).contains(&across) && (-20.0..20.0).contains(&down);
                held += usize::from(inside);
                on_a_side += usize::from(inside && from_a_side(&[0.0, 5.0], across) < 1e-9);
                assert_eq!(
                    drawn[0],
                    if inside { once } else { 0 },
                    "{what} on {width} pixels, ({x}, {y}): {across} across and {down} down"
                );
            }
            assert!(
                held > 300 && on_a_side > 20,
                "{what} on {width} pixels: {held} in the strips, {on_a_side} on their sides"
            );
        }
    }
}

/// What a pixel drawn once in `color` holds of red.
fn drawn_once(stage: &mut Stage, color: Color) -> u8 {
    stage
        .frame(|painter| {
            painter.draw_rect(Rect::from_ltrb(0.0, 0.0, 9.0, 9.0), &Paint::fill(color));
        })
        .expect("the frame of one square renders")
        .pixels[0]
}

/// The straight side of a hard rounded shape is told as the scissor of a hard
/// rectangle is: the two side by side draw each pixel once, wherever in a pixel
/// the side between them stands and whichever way it faces.
///
/// Red-check: with both sides of the slot closed, a side through the centres of
/// pixels draws them twice.
/// ```diff
/// src/record/clip_slot.rs
/// -        [up(sides.x), -next_past(-up(sides.y))]
/// +        [up(sides.x), up(sides.y)]
/// @@
/// -        [next_past(down(sides.x)), down(sides.y)]
/// +        [down(sides.x), down(sides.y)]
/// ```
/// With a side rounded to the nearest `f32`, one a little past a centre far from
/// the origin draws that pixel twice or not at all.
/// ```diff
/// src/record/clip_slot.rs
/// -        [up(sides.x), -next_past(-up(sides.y))]
/// +        [sides.x as f32, -next_past(-(sides.y as f32))]
/// @@
/// -        [next_past(down(sides.x)), down(sides.y)]
/// +        [next_past(sides.x as f32), sides.y as f32]
/// ```
/// The shader asks at the centre of the pixel and not at the interpolated
/// position, which a card may round off; lavapipe leaves the centre there, so
/// only a real card tells the two apart.
#[test]
fn a_hard_rounded_clip_beside_a_hard_rectangle_draws_each_pixel_once() {
    const SEEN: usize = 96;
    /// Under half of what parts two `f32` past 2048.
    const NEAR: f64 = 1.0 / 16384.0;
    let half = Color::rgba(255, 255, 255, 128);
    for width in [SEEN, 4096] {
        let mut stage = Stage::new((width as u32, SEEN as u32));
        let left = width - SEEN;
        let once = drawn_once(&mut stage, half);
        for turns in 0..4 {
            // In motion and scaled, no edge is fitted to whole pixels.
            let turn = Matrix4::translation(left as f64 + 48.0, 48.0, 0.0)
                * Matrix4::rotation_z(std::f64::consts::FRAC_PI_2 * f64::from(turns))
                * Matrix4::scaling(2.0, 2.0, 1.0);
            for (side, superellipse, rectangle_first) in [0.5 - NEAR, 0.5, 0.5 + NEAR]
                .into_iter()
                .flat_map(|side| [(side, false), (side, true)])
                .flat_map(|(side, curve)| [(side, curve, false), (side, curve, true)])
            {
                let before = Rect::from_ltrb(-10.0, -10.0, side / 2.0, 10.0);
                let after = Rect::from_ltrb(side / 2.0, -10.0, 10.0, 10.0);
                let (rectangle, rounded) = if rectangle_first {
                    (before, after)
                } else {
                    (after, before)
                };
                let pair = stage
                    .frame(|painter| {
                        painter
                            .state
                            .concat(&turn, flui_layer::TransformMotion::Moving);
                        for round in [false, true] {
                            painter.save();
                            match (round, superellipse) {
                                (false, _) => painter.clip_rect(rectangle, Clip::HardEdge),
                                (true, false) => painter.clip_rrect(
                                    RRect::from_rect_circular(rounded, 3.0),
                                    Clip::HardEdge,
                                ),
                                (true, true) => painter.clip_rsuperellipse(
                                    RSuperellipse::from_rect_circular(rounded, 3.0),
                                    Clip::HardEdge,
                                ),
                            }
                            painter.draw_rect(
                                Rect::from_ltrb(-60.0, -60.0, 60.0, 60.0),
                                &Paint::fill(half).with_anti_alias(false),
                            );
                            painter.restore();
                        }
                    })
                    .expect("the frame of the pair renders");
                let what = format!(
                    "{turns} quarter turns on {width} pixels, a side at {side}, superellipse: \
                     {superellipse}, the rectangle first: {rectangle_first}"
                );
                assert_eq!(pair.work.clip_masks, 0, "{what}");
                for at in 0..SEEN {
                    // A line through the middle, across the side the two share
                    // and away from the corners.
                    let (x, y) = if turns % 2 == 0 { (at, 46) } else { (46, at) };
                    let expected = if (28..68).contains(&at) { once } else { 0 };
                    assert_eq!(
                        pair.pixels[(y * width + left + x) * 4],
                        expected,
                        "{what}: pixel {at} of the line"
                    );
                }
            }
        }
    }
}

/// A hard rounded shape leaves out the centres that lie on its right and its
/// lower side in the corners too, where the curve leaves the side by less than
/// a shader rounds off: the shape beside it holds them.
///
/// Red-check: with a corner told by its norm alone, the superellipses hold the
/// pixels of the first rows past the tangent.
/// ```diff
/// src/shaders/include/clip.wgsl
/// -            select(0.0, 1.0, holds_centre && norm <= 1.0),
/// +            select(0.0, 1.0, norm <= 1.0),
/// ```
#[test]
fn a_hard_corner_leaves_out_the_centres_on_its_open_sides() {
    const SIZE: usize = 96;
    let mut stage = Stage::new((SIZE as u32, SIZE as u32));
    let turned = |radius: f64, side: f64| {
        [(false, false), (false, true), (true, false), (true, true)]
            .map(|(superellipse, half_round)| (radius, side, superellipse, half_round))
    };
    for (radius, side, superellipse, half_round) in [6.0, 20.0, 32.0]
        .into_iter()
        .flat_map(|radius| [12.5, 20.5, 28.5].map(|side| (radius, side)))
        .flat_map(|(radius, side)| turned(radius, side))
    {
        for lower in [false, true] {
            // Both corners of the side are in view, and most of the shape is not.
            let shape = if lower {
                Rect::from_ltrb(4.0, side / 2.0 - 40.0, 44.0, side / 2.0)
            } else {
                Rect::from_ltrb(side / 2.0 - 40.0, 4.0, side / 2.0, 44.0)
            };
            let drawn = stage
                .frame(|painter| {
                    let far = shape.center();
                    let turn = if half_round {
                        Matrix4::translation(4.0 * far.x, 4.0 * far.y, 0.0)
                            * Matrix4::rotation_z(std::f64::consts::PI)
                    } else {
                        Matrix4::identity()
                    };
                    // In motion and scaled, no edge is fitted to whole pixels.
                    let turn = turn * Matrix4::scaling(2.0, 2.0, 1.0);
                    painter
                        .state
                        .concat(&turn, flui_layer::TransformMotion::Moving);
                    if superellipse {
                        painter.clip_rsuperellipse(
                            RSuperellipse::from_rect_circular(shape, radius / 2.0),
                            Clip::HardEdge,
                        );
                    } else {
                        painter.clip_rrect(
                            RRect::from_rect_circular(shape, radius / 2.0),
                            Clip::HardEdge,
                        );
                    }
                    painter.draw_rect(
                        Rect::from_ltrb(-200.0, -200.0, 200.0, 200.0),
                        &Paint::fill(Color::RED).with_anti_alias(false),
                    );
                })
                .expect("the frame of the corners renders");
            let what = format!(
                "radius {radius}, superellipse: {superellipse}, half round: {half_round}, \
                 the {} side at {side}",
                if lower { "lower" } else { "right" }
            );
            assert_eq!(drawn.work.clip_masks, 0, "{what}");
            let held = |across: usize, along: usize| {
                let (x, y) = if lower {
                    (along, across)
                } else {
                    (across, along)
                };
                drawn.pixels[(y * SIZE + x) * 4] > 0
            };
            let on_the_side = side as usize;
            assert!(held(on_the_side - 1, 48), "{what}: the pixels before it");
            for along in 0..SIZE {
                assert!(!held(on_the_side, along), "{what}: pixel {along} on it");
            }
        }
    }
}

/// A shadow under a rounded clip is cut in its own shader as the coverage mask of the same clip
/// cuts it, whichever kind of shadow it is, and the shadows of cards that each cut their own take
/// one pipeline with the one beside them that nothing cuts, in the pass of what lies below.
///
/// Red-check: leave `with_clip_id` out of `DrawBatcher::push_shadow` and no
/// shadow names the slot of its card.
/// ```diff
/// src/record/batches/shadows.rs
/// -        let instance = instance.with_clip_id(Self::intern_state_clip(target, state));
/// +        let _ = Self::intern_state_clip(target, state);
/// ```
#[test]
fn a_rounded_clip_cuts_a_shadow_as_its_mask_does() {
    use flui_painting::{
        BlurSigma, BoxShadowSide,
        paint::{BlurStyle, MaskFilter},
    };

    const SIZE: u32 = 96;
    const CARDS: [Rect<f64>; 3] = [
        Rect::from_ltrb(2.0, 3.0, 46.0, 45.0),
        Rect::from_ltrb(50.0, 3.0, 94.0, 45.0),
        Rect::from_ltrb(2.0, 50.0, 46.0, 92.0),
    ];
    const BESIDE: Rect<f64> = Rect::from_ltrb(60.0, 60.0, 80.0, 80.0);
    type Shadow = fn(&mut FramePainter, Rect<f64>);
    fn cast(painter: &mut FramePainter, card: Rect<f64>, side: BoxShadowSide) {
        painter.draw_box_shadow(
            RRect::from_rect_circular(card, 6.0),
            side,
            Offset::new(2.0, 3.0),
            BlurSigma::try_new(4.0).expect("a finite sigma"),
            Color::rgba(0, 0, 0, 200),
        );
    }
    fn blurred(painter: &mut FramePainter, card: Rect<f64>, style: BlurStyle) {
        let filter = MaskFilter::blur(style, 3.0).expect("a positive sigma");
        painter.draw_rrect(
            RRect::from_rect_circular(card.inset(6.0), 5.0),
            &Paint::fill(Color::BLUE).with_mask_filter(filter),
        );
    }
    let kinds: [(&str, Shadow); 7] = [
        ("a box's shadow", |painter, card| {
            cast(painter, card.inset(8.0), BoxShadowSide::Outer);
        }),
        ("a shadow inside a box", |painter, card| {
            cast(painter, card, BoxShadowSide::inset(2.0));
        }),
        ("a card's elevation", |painter, card| {
            let card = Path::from_rrect(RRect::from_rect_circular(card.inset(6.0), 5.0));
            painter.draw_shadow(&card, Color::BLACK, 6.0);
        }),
        ("a soft box", |painter, card| {
            blurred(painter, card, BlurStyle::Normal);
        }),
        ("a box with a soft edge", |painter, card| {
            blurred(painter, card, BlurStyle::Solid);
        }),
        ("a glow around a box", |painter, card| {
            blurred(painter, card, BlurStyle::Outer);
        }),
        ("a glow inside a box", |painter, card| {
            blurred(painter, card, BlurStyle::Inner);
        }),
    ];
    let mut stage = Stage::new((SIZE, SIZE));
    let mut off = Vec::new();
    for (what, shadow) in kinds {
        let mut frame = |masked: bool| {
            stage
                .frame(|painter| {
                    painter.draw_rect(
                        Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                        &Paint::fill(Color::WHITE),
                    );
                    for card in CARDS {
                        painter.save();
                        if masked {
                            // A path that cuts nothing: no slot holds it.
                            painter.clip_path(&crate::tests::support::path_around());
                        }
                        painter.clip_rrect(RRect::from_rect_circular(card, 14.0), Clip::AntiAlias);
                        shadow(painter, card);
                        painter.restore();
                    }
                    shadow(painter, BESIDE);
                })
                .expect("the frame of the shadows renders")
        };
        let (slots, masks) = (frame(false), frame(true));
        assert!(
            masks.work.clip_masks > 0,
            "{what}: precondition: a path takes a mask"
        );
        let work = slots.work;
        // One pipeline for the ground and one for the four shadows.
        if (work.clip_masks, work.render_passes, work.pipeline_binds) != (0, 1, 2) {
            off.push(format!("{what}: {work:?}"));
        }
        let differ = std::iter::zip(&slots.pixels, &masks.pixels)
            .filter(|(slot, mask)| slot.abs_diff(**mask) > 3)
            .count();
        if differ > 0 {
            off.push(format!("{what}: {differ} channels are not the mask's"));
        }
        let corner = pixel_at(&slots.pixels, SIZE, 3, 4);
        if corner != [255, 255, 255, 255] {
            off.push(format!("{what}: {corner:?} past the corner of a card"));
        }
    }
    assert!(off.is_empty(), "{off:#?}");
}
