//! A clip to a path made as one shape is the clip of that shape.

use super::{
    clip_frames::{FLATTENED, RAMP, Rendered, Stage, contour_of},
    *,
};
use crate::record::clip_chain::ClipOp;
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius};
use flui_painting::{
    paint::{Clip, Paint, Path},
    styling::Color,
};

const SIZE: u32 = 96;
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// Bounds on whole device pixels: a rectangle's clip, rounded or not, fits
/// its bounds to the grid (ADR-0425 §4) and a contour's does not, so only
/// there do the two cut at one edge.
const BOUNDS: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);

fn four_corners() -> [Radius<f64>; 4] {
    [
        Radius::circular(4.0),
        Radius::elliptical(20.0, 9.0),
        Radius::ZERO,
        Radius::circular(14.0),
    ]
}

fn turned(painter: &mut FramePainter) {
    let centre = Offset::new(f64::from(SIZE) / 2.0, f64::from(SIZE) / 2.0);
    painter.translate(centre);
    painter.rotate(0.35);
    painter.translate(Offset::new(-centre.dx, -centre.dy));
}

/// A clip to a path made as a rectangle, a rounded rectangle or a rounded
/// superellipse leaves what the clip of that shape leaves: the same links in
/// the chain, bounds fitted to the grid included, the same scissor and the
/// same per-draw slot, hard or antialiased, intersected or cut out, on the
/// grid, off it, scaled and turned.
#[test]
fn a_path_made_as_one_shape_records_the_clip_of_its_shape() {
    type Direct = fn(&mut FramePainter, Clip, ClipOp);
    type Transform = fn(&mut FramePainter);
    let [tl, tr, br, bl] = four_corners();
    let shapes: [(&str, Path, Direct); 4] = [
        ("rectangle", Path::rectangle(BOUNDS), |painter, clip, op| {
            painter.clip_rect_operation(BOUNDS, clip, op);
        }),
        (
            "rounded rectangle with no rounding",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 0.0)),
            |painter, clip, op| painter.clip_rect_operation(BOUNDS, clip, op),
        ),
        (
            "rounded rectangle",
            Path::from_rrect(RRect::from_rect_and_corners(BOUNDS, tl, tr, br, bl)),
            |painter, clip, op| {
                let [tl, tr, br, bl] = four_corners();
                painter.clip_rrect_operation(
                    RRect::from_rect_and_corners(BOUNDS, tl, tr, br, bl),
                    clip,
                    op,
                );
            },
        ),
        (
            "rounded superellipse",
            Path::from_rsuperellipse(RSuperellipse::from_rect_and_corners(BOUNDS, tl, tr, br, bl)),
            |painter, clip, op| {
                let [tl, tr, br, bl] = four_corners();
                painter.clip_rsuperellipse_operation(
                    RSuperellipse::from_rect_and_corners(BOUNDS, tl, tr, br, bl),
                    clip,
                    op,
                );
            },
        ),
    ];
    let transforms: [(&str, Transform); 4] = [
        ("on the grid", |_| {}),
        ("off the grid", |painter| {
            painter.translate(Offset::new(0.3, 0.6));
        }),
        ("scaled, off the grid", |painter| {
            painter.scale(2.0, 1.5);
            painter.translate(Offset::new(0.2, 0.4));
        }),
        ("turned", turned),
    ];
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, (256, 256));
    painter.begin_frame().expect("the frame begins");
    let mut recorded = |transform: Transform, clip: &mut dyn FnMut(&mut FramePainter)| {
        painter.save();
        transform(&mut painter);
        clip(&mut painter);
        let left = format!(
            "{} scissor {:?} slot {:?}",
            painter.captured_group_clip().chain.describe(),
            painter.state.current_scissor(),
            painter.state.active_clip(),
        );
        painter.restore();
        left
    };
    for (shape, path, direct) in &shapes {
        for (place, transform) in transforms {
            for clip in [Clip::HardEdge, Clip::AntiAlias] {
                for op in [ClipOp::Intersect, ClipOp::Difference] {
                    let what = format!("{shape}, {place}, {clip:?}, {op:?}");
                    let of_path = recorded(transform, &mut |painter| {
                        painter.clip_path_operation(path, clip, op);
                    });
                    let of_shape = recorded(transform, &mut |painter| direct(painter, clip, op));
                    assert_eq!(of_path, of_shape, "{what}");
                    assert!(!of_path.contains("Path("), "{what}: {of_path}");
                }
            }
        }
    }
    let contour = contour_of(&shapes[2].1);
    let of_contour = recorded(transforms[0].1, &mut |painter| {
        painter.clip_path_operation(&contour, Clip::AntiAlias, ClipOp::Intersect);
    });
    assert!(
        of_contour.contains("Path("),
        "a path that is no shape keeps the path's link: {of_contour}"
    );
    painter.finish_frame();
}

/// A clip to a path made as one shape covers the pixels the contour of that
/// path covers: every antialiased pixel within what flattening moves, and a
/// hard clip keeps each pixel the contour covers and none it leaves. Four
/// independent corners, one of them square and one elliptical, radii past
/// the sides, an oval, an oval off the grid (its clip keeps its bounds,
/// ADR-0425 §4), and a superellipse; intersected and cut out; on the axes
/// and turned.
///
/// Red-check: with an oval's clip fitted to the grid as a rounded
/// rectangle's is, pixel (34, 10) of the oval off the grid reads 80 where
/// its contour leaves 0.
#[test]
fn a_path_made_as_one_shape_clips_the_pixels_its_contour_covers() {
    let [tl, tr, br, bl] = four_corners();
    let off_the_grid = BOUNDS.translate_offset(Offset::new(0.3, 0.3));
    let shapes: [(&str, Path); 7] = [
        ("rectangle", Path::rectangle(BOUNDS)),
        (
            "rounded rectangle, four corners",
            Path::from_rrect(RRect::from_rect_and_corners(BOUNDS, tl, tr, br, bl)),
        ),
        (
            "rounded rectangle whose radii pass its sides",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 80.0)),
        ),
        ("oval", Path::oval(BOUNDS)),
        ("oval off the grid", Path::oval(off_the_grid)),
        ("circle", Path::circle(Point::new(42.0, 40.0), 22.0)),
        (
            "rounded superellipse, four corners",
            Path::from_rsuperellipse(RSuperellipse::from_rect_and_corners(BOUNDS, tl, tr, br, bl)),
        ),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new((SIZE, SIZE));
    for (name, path) in shapes {
        let contour = contour_of(&path);
        for (place, op, is_turned) in [
            ("on the axes", ClipOp::Intersect, false),
            ("turned", ClipOp::Intersect, true),
            ("cut out", ClipOp::Difference, false),
        ] {
            let mut clipped = |path: &Path, clip: Clip| {
                stage
                    .frame(|painter| {
                        if is_turned {
                            turned(painter);
                        }
                        painter.clip_path_operation(path, clip, op);
                        painter.draw_rect(Rect::from_ltrb(-100.0, -100.0, 200.0, 200.0), &fill);
                    })
                    .expect("the clipped frame renders")
            };
            let reference = clipped(&contour, Clip::AntiAlias);
            let soft = clipped(&path, Clip::AntiAlias);
            let hard = clipped(&path, Clip::HardEdge);
            let coverage = |frame: &Rendered, at: usize| frame.pixels[at * 4];
            let (mut covered, mut left) = (0, 0);
            for at in 0..(SIZE * SIZE) as usize {
                let (x, y) = (at % SIZE as usize, at / SIZE as usize);
                let what = format!("{name}, {place}, pixel ({x}, {y})");
                let expected = coverage(&reference, at);
                assert!(
                    coverage(&soft, at).abs_diff(expected) <= FLATTENED,
                    "{what}: antialiased {} for the contour's {expected}",
                    coverage(&soft, at),
                );
                if expected >= 255 - FLATTENED {
                    assert_eq!(coverage(&hard, at), 255, "{what}: hard, covered");
                    covered += 1;
                }
                if expected <= FLATTENED {
                    assert_eq!(coverage(&hard, at), 0, "{what}: hard, left");
                    left += 1;
                }
            }
            assert!(
                covered > 1000 && left > 1000,
                "{name}, {place}: the clip covers a part of the target and leaves a part: \
                 {covered} covered, {left} left"
            );
        }
    }
}

/// The clip of a `Material`, a path made from its rounded rectangle, cuts
/// where the fill of that path ends when the two stand off the grid: both
/// fit their bounds to it (ADR-0425 §4). The fill runs from 12.3 to 72.3 by
/// 10.6 to 54.6 and fits to 12, 72, 11 and 55.
///
/// Red-check: a clip left at the contour covers six of the eight sample
/// columns of column 12 and keeps 64 of the fill's red there: row 25 reads
/// (64, 191, 0) for the content's green.
#[test]
fn a_shape_path_clips_where_its_fill_ends_off_the_grid() {
    let path = Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9.5));
    let mut stage = Stage::new((SIZE, SIZE));
    let frame = stage
        .frame(|painter| {
            painter.translate(Offset::new(0.3, 0.6));
            painter.draw_path(&path, &Paint::fill(Color::RED));
            painter.clip_path_operation(&path, Clip::AntiAlias, ClipOp::Intersect);
            painter.draw_rect(
                Rect::from_ltrb(-100.0, -100.0, 200.0, 200.0),
                &Paint::fill(Color::GREEN),
            );
        })
        .expect("the frame renders");
    // Clear of the corners: their curves end 9.5 from each side.
    for y in 25..40 {
        assert_eq!(
            pixel_at(&frame.pixels, SIZE, 11, y),
            BLACK,
            "left of the fill, row {y}"
        );
        assert_eq!(
            pixel_at(&frame.pixels, SIZE, 12, y),
            GREEN,
            "first column, row {y}"
        );
        assert_eq!(
            pixel_at(&frame.pixels, SIZE, 71, y),
            GREEN,
            "last column, row {y}"
        );
        assert_eq!(
            pixel_at(&frame.pixels, SIZE, 72, y),
            BLACK,
            "right of the fill, row {y}"
        );
    }
    for x in 30..55 {
        assert_eq!(
            pixel_at(&frame.pixels, SIZE, x, 10),
            BLACK,
            "above the fill, column {x}"
        );
        assert_eq!(
            pixel_at(&frame.pixels, SIZE, x, 11),
            GREEN,
            "first row, column {x}"
        );
        assert_eq!(
            pixel_at(&frame.pixels, SIZE, x, 54),
            GREEN,
            "last row, column {x}"
        );
        assert_eq!(
            pixel_at(&frame.pixels, SIZE, x, 55),
            BLACK,
            "below the fill, column {x}"
        );
    }
}

/// A phone screen at a ratio of 2.
const SCREEN: (u32, u32) = (780, 1600);
const CARDS: usize = 12;

/// The cards of the screen in logical pixels, two a row: 170 by 120, which
/// is 340 by 240 device pixels.
fn cards() -> [Rect<f64>; CARDS] {
    std::array::from_fn(|card| {
        let (column, row) = ((card % 2) as f64, (card / 2) as f64);
        Rect::from_xywh(15.0 + column * 190.0, 10.0 + row * 130.0, 170.0, 120.0)
    })
}

/// The path a `Material` clips its child to: its rounded rectangle, with
/// corners of 28, which is 56 device pixels.
fn material_clip(card: Rect<f64>) -> Path {
    Path::from_rrect(RRect::from_rect_circular(card, 28.0))
}

/// The device pixels of a card of the screen: left, top, right, bottom.
fn device_edges(card: &Rect<f64>) -> [u32; 4] {
    [card.left(), card.top(), card.right(), card.bottom()].map(|logical| (logical * 2.0) as u32)
}

/// A phone screen of twelve cards, each clipped as a `Material` clips,
/// antialiased to the path of its rounded rectangle, reads no clip mask and
/// admits no clip membership work: the path is a rounded rectangle with
/// circular corners, which each card's draw carries in its own slot.
///
/// Red-check: with the path left a contour, a mask walks 64 samples of each
/// of its edges for every pixel of a card, and the frame is refused at its
/// third card (`PreparedResourceLimit`, cumulative clip membership work).
#[test]
fn a_screen_of_material_cards_reads_no_clip_mask() {
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SCREEN);
    let frame = stage
        .frame(|painter| {
            painter.scale(2.0, 2.0);
            for card in &cards() {
                painter.save();
                painter.clip_path_operation(
                    &material_clip(*card),
                    Clip::AntiAlias,
                    ClipOp::Intersect,
                );
                painter.draw_rect(*card, &fill);
                painter.restore();
            }
        })
        .expect("a screen of clipped cards renders");
    assert_eq!(frame.work.clip_masks, 0, "{:?}", frame.work);
    assert_eq!(frame.clip_work, 0, "no mask, no membership work");
    let at = |x: u32, y: u32| pixel_at(&frame.pixels, SCREEN.0, x, y);
    for (index, card) in cards().iter().enumerate() {
        let [left, top, right, bottom] = device_edges(card);
        assert_eq!(at(left + 170, top + 120), RED, "card {index}: its centre");
        assert_eq!(at(left, top + 120), RED, "card {index}: its first column");
        assert_eq!(
            at(right - 1, top + 120),
            RED,
            "card {index}: its last column"
        );
        assert_eq!(at(left + 170, top), RED, "card {index}: its first row");
        assert_eq!(
            at(left + 170, bottom - 1),
            RED,
            "card {index}: its last row"
        );
        assert_eq!(at(left - 1, top + 120), BLACK, "card {index}: left of it");
        assert_eq!(at(right, top + 120), BLACK, "card {index}: right of it");
        // 16 from the corner on each axis is 40 from the centre of its curve
        // on each, 56.6 from the centre: past a radius of 56. 20 is inside.
        for (x, y, inside) in [
            (left + 15, top + 15, left + 20),
            (right - 16, top + 15, right - 21),
            (left + 15, bottom - 16, left + 20),
            (right - 16, bottom - 16, right - 21),
        ] {
            assert_eq!(at(x, y), BLACK, "card {index}: past the curve, ({x}, {y})");
            assert_eq!(
                at(inside, if y < top + 120 { top + 20 } else { bottom - 21 }),
                RED,
                "card {index}: inside the curve by ({x}, {y})"
            );
        }
    }
}

/// The same screen with each card's clip between two others, as a scrolling
/// list nests them (a hard clip to the viewport above each `Material`, and a
/// hard clip to the content inside it, 4 in from the card), resolves one mask
/// a card within a fortieth of the clip membership work a frame admits
/// (`GpuResources::admit_clip_work`, 1 000 000 000).
///
/// A mask that reads the shape samples only what the content's clip leaves
/// of the four corner boxes, 48 by 48 device pixels each: 64 samples of each
/// of the three clips there, and one for each other pixel of the content's
/// 324 by 224.
///
/// Red-check: with the path left a contour the mask has no pixel it answers
/// without sampling, and the frame is refused at its fourth card.
#[test]
fn a_screen_of_nested_material_clips_fits_the_clip_work_of_a_frame() {
    /// A fortieth of what a frame admits.
    const WORK: usize = 25_000_000;
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SCREEN);
    let frame = stage
        .frame(|painter| {
            painter.scale(2.0, 2.0);
            painter.clip_rect_operation(
                Rect::from_ltrb(0.0, 0.0, 390.0, 800.0),
                Clip::HardEdge,
                ClipOp::Intersect,
            );
            for card in &cards() {
                painter.save();
                painter.clip_path_operation(
                    &material_clip(*card),
                    Clip::AntiAlias,
                    ClipOp::Intersect,
                );
                painter.clip_rect_operation(card.inset(4.0), Clip::HardEdge, ClipOp::Intersect);
                painter.draw_rect(*card, &fill);
                painter.restore();
            }
        })
        .expect("a screen of nested clips fits the frame's clip work");
    assert_eq!(
        frame.work.clip_masks, CARDS as u64,
        "one mask a card: {:?}",
        frame.work
    );
    assert_eq!(
        frame.clip_work,
        CARDS * (4 * 48 * 48 * 64 * 3 + (324 * 224 - 4 * 48 * 48)),
        "64 samples of three clips in the corner boxes and one for each other pixel"
    );
    assert!(frame.clip_work <= WORK, "{} of {WORK}", frame.clip_work);
    let at = |x: u32, y: u32| pixel_at(&frame.pixels, SCREEN.0, x, y);
    for (index, card) in cards().iter().enumerate() {
        let [left, top, right, bottom] = device_edges(card);
        assert_eq!(at(left + 170, top + 120), RED, "card {index}: its centre");
        assert_eq!(
            at(left + 8, top + 120),
            RED,
            "card {index}: the content's first column"
        );
        assert_eq!(
            at(left + 7, top + 120),
            BLACK,
            "card {index}: left of the content"
        );
        assert_eq!(
            at(right - 9, top + 120),
            RED,
            "card {index}: the content's last column"
        );
        assert_eq!(
            at(right - 8, top + 120),
            BLACK,
            "card {index}: right of the content"
        );
        assert_eq!(
            at(left + 170, bottom - 9),
            RED,
            "card {index}: the content's last row"
        );
        assert_eq!(
            at(left + 170, bottom - 8),
            BLACK,
            "card {index}: below the content"
        );
        // Inside the content and past the card's curve.
        for (x, y) in [
            (left + 15, top + 15),
            (right - 16, top + 15),
            (left + 15, bottom - 16),
            (right - 16, bottom - 16),
        ] {
            assert_eq!(at(x, y), BLACK, "card {index}: past the curve, ({x}, {y})");
        }
    }
}

/// Three clips in one frame, each to the path of a circle or of an oval, cut
/// at the contours of those paths, antialiased and hard, on the grid, off
/// it, stretched and turned. Their runs do not overlap, so a frame on the
/// axes takes the early-Z path (ADR-0427 §3): a circle is a rounded rectangle
/// whose corners are circular and half its side, which a draw carries in its
/// slot, and reads no mask. An oval that is no circle reads its mask, and so
/// does a circle in a turned frame, each resolved from the shape for a
/// sixtieth or less of the clip work its contour takes edge by edge.
///
/// Red-check: with a clip to a path left at its contour, a circle on the
/// axes resolves three masks where this expects none.
#[test]
fn several_circle_and_oval_path_clips_in_a_frame_cut_at_their_contours() {
    const SIZE: (u32, u32) = (400, 300);
    const BOXES: [Rect<f64>; 3] = [
        Rect::from_ltrb(15.0, 10.0, 185.0, 130.0),
        Rect::from_ltrb(205.0, 10.0, 375.0, 130.0),
        Rect::from_ltrb(15.0, 140.0, 185.0, 260.0),
    ];
    type Shape = fn(Rect<f64>) -> Path;
    type Transform = fn(&mut FramePainter);
    let shapes: [(&str, Shape, bool); 2] = [
        ("circle", |within| Path::circle(within.center(), 52.0), true),
        ("oval", |within| Path::oval(within), false),
    ];
    // The transform, and whether its runs stay on the axes, where early-Z
    // takes them.
    let transforms: [(&str, Transform, bool); 4] = [
        ("on the grid", |_| {}, true),
        (
            "off the grid",
            |painter| painter.translate(Offset::new(0.3, 0.6)),
            true,
        ),
        ("stretched", |painter| painter.scale(1.25, 0.75), true),
        (
            "turned",
            |painter| {
                painter.translate(Offset::new(60.0, -20.0));
                painter.rotate(0.2);
            },
            false,
        ),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SIZE);
    for (name, shape, is_circle) in shapes {
        for (place, transform, upright) in transforms {
            let mut clipped = |contour: bool, clip: Clip| {
                stage
                    .frame(|painter| {
                        transform(painter);
                        for within in BOXES {
                            let path = shape(within);
                            let path = if contour { contour_of(&path) } else { path };
                            painter.save();
                            painter.clip_path_operation(&path, clip, ClipOp::Intersect);
                            // Past the shape on every side: where a turned draw
                            // feathers its own edge, the clip has cut it away.
                            painter.draw_rect(within.inflate(4.0, 4.0), &fill);
                            painter.restore();
                        }
                    })
                    .expect("the clipped frame renders")
            };
            let reference = clipped(true, Clip::AntiAlias);
            let soft = clipped(false, Clip::AntiAlias);
            let hard = clipped(false, Clip::HardEdge);
            let what = format!("{name}, {place}");
            let in_slot = is_circle && upright;
            let masks = if in_slot { 0 } else { BOXES.len() as u64 };
            // A mask reads the area a pixel has inside the shape; a slot adds its ramp.
            let near = if in_slot { FLATTENED + RAMP } else { FLATTENED };
            assert_eq!(soft.work.clip_masks, masks, "{what}: {:?}", soft.work);
            assert_eq!(hard.work.clip_masks, masks, "{what}, hard: {:?}", hard.work);
            // A mask of the shape tests a sample against one curve, a mask
            // of its contour against every edge: sixty or more here.
            assert!(
                soft.clip_work * 60 <= reference.clip_work,
                "{what}: {} of clip work for the contour's {}",
                soft.clip_work,
                reference.clip_work
            );
            assert_eq!(soft.clip_work == 0, in_slot, "{what}: {}", soft.clip_work);
            let coverage = |frame: &Rendered, at: usize| frame.pixels[at * 4];
            let (mut covered, mut left) = (0, 0);
            for at in 0..(SIZE.0 * SIZE.1) as usize {
                let (x, y) = (at % SIZE.0 as usize, at / SIZE.0 as usize);
                let expected = coverage(&reference, at);
                assert!(
                    coverage(&soft, at).abs_diff(expected) <= near,
                    "{what}, pixel ({x}, {y}): antialiased {} for the contour's {expected}",
                    coverage(&soft, at),
                );
                if expected >= 255 - FLATTENED {
                    assert_eq!(coverage(&hard, at), 255, "{what}, pixel ({x}, {y}): hard");
                    covered += 1;
                }
                if expected <= FLATTENED {
                    assert_eq!(coverage(&hard, at), 0, "{what}, pixel ({x}, {y}): hard");
                    left += 1;
                }
            }
            assert!(
                covered > 5000 && left > 5000,
                "{what}: the clips cover a part of the target and leave a part: \
                 {covered} covered, {left} left"
            );
        }
    }
}
