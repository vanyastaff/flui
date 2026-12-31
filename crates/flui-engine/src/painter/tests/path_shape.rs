//! A path made as one shape is drawn and clipped as that shape.

use super::{
    clip_frames::{
        FOUR_SAMPLES, RAMP, Rendered, SAMPLED, Stage, contour_of, past_the_work_of_a_frame,
    },
    *,
};
use crate::record::clip_chain::ClipOp;
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius};
use flui_painting::{
    paint::{BlendMode, BlurStyle, Clip, MaskFilter, Paint, Path, Shader, TileMode},
    styling::Color,
};

const SIZE: u32 = 96;
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// Bounds on whole device pixels: a shape drawn or clipped through the grid
/// (ADR-0425 §4) and its contour end at one edge only there.
const BOUNDS: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);

/// Four circular corners the direct fill draws, one of them square.
fn circular_corners() -> [Radius<f64>; 4] {
    [
        Radius::circular(4.0),
        Radius::circular(12.0),
        Radius::ZERO,
        Radius::circular(14.0),
    ]
}

/// Four corners, one of them elliptical: drawn by `EllipticalRectInstance`.
fn elliptical_corners() -> [Radius<f64>; 4] {
    [
        Radius::circular(4.0),
        Radius::elliptical(20.0, 9.0),
        Radius::ZERO,
        Radius::circular(14.0),
    ]
}

/// Four independent elliptical corners whose sums fit `BOUNDS` (60 by 44):
/// drawn by `EllipticalRectInstance`.
fn four_elliptical_corners() -> [Radius<f64>; 4] {
    [
        Radius::elliptical(18.0, 6.0),
        Radius::elliptical(10.0, 16.0),
        Radius::elliptical(22.0, 8.0),
        Radius::elliptical(6.0, 14.0),
    ]
}

/// Four independent elliptical corners whose top radii sum to 70 over `BOUNDS`
/// (width 60), so a path made with them scales all four corners to fit.
fn four_elliptical_corners_past_sides() -> [Radius<f64>; 4] {
    [
        Radius::elliptical(40.0, 12.0),
        Radius::elliptical(30.0, 10.0),
        Radius::elliptical(14.0, 32.0),
        Radius::elliptical(18.0, 24.0),
    ]
}

fn rrect_of(bounds: Rect<f64>, [tl, tr, br, bl]: [Radius<f64>; 4]) -> RRect {
    RRect::from_rect_and_corners(bounds, tl, tr, br, bl)
}

fn rsuperellipse_of(bounds: Rect<f64>, [tl, tr, br, bl]: [Radius<f64>; 4]) -> RSuperellipse {
    RSuperellipse::from_rect_and_corners(bounds, tl, tr, br, bl)
}

fn turned(painter: &mut FramePainter) {
    let centre = Offset::new(f64::from(SIZE) / 2.0, f64::from(SIZE) / 2.0);
    painter.translate(centre);
    painter.rotate(0.35);
    painter.translate(Offset::new(-centre.dx, -centre.dy));
}

/// What a clip to a path made as one shape leaves in the clip chain.
enum Recorded {
    /// What this clip of the shape leaves: the same links, bounds fitted to
    /// the grid included, the same scissor and the same per-draw slot.
    As(fn(&mut FramePainter, Clip, ClipOp)),
    /// A link of this rounded rectangle with its bounds as recorded.
    Standing(RRect),
    /// The path's own link.
    Path,
}

/// A clip to a path made as a rectangle, or as a rounded rectangle or
/// rounded superellipse the direct fill draws, leaves what the clip of that
/// shape leaves, hard or antialiased, intersected or cut out, on the grid,
/// off it, scaled and turned; a rounded rectangle whose radii exceed its
/// sides, what the clip of the pill it draws leaves. An oval leaves a rounded
/// link at its bounds as recorded, and a rounded superellipse with an
/// elliptical corner its path.
#[test]
fn a_path_made_as_one_shape_records_the_clip_of_its_shape() {
    type Transform = fn(&mut FramePainter);
    let circle = Rect::from_ltrb(20.0, 10.0, 64.0, 54.0);
    let shapes: [(&str, Path, Recorded); 9] = [
        (
            "rectangle",
            Path::rectangle(BOUNDS),
            Recorded::As(|painter, clip, op| painter.clip_rect_operation(BOUNDS, clip, op)),
        ),
        (
            "rounded rectangle with no rounding",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 0.0)),
            Recorded::As(|painter, clip, op| painter.clip_rect_operation(BOUNDS, clip, op)),
        ),
        (
            "rounded rectangle",
            Path::from_rrect(rrect_of(BOUNDS, circular_corners())),
            Recorded::As(|painter, clip, op| {
                painter.clip_rrect_operation(rrect_of(BOUNDS, circular_corners()), clip, op);
            }),
        ),
        (
            "rounded superellipse",
            Path::from_rsuperellipse(rsuperellipse_of(BOUNDS, circular_corners())),
            Recorded::As(|painter, clip, op| {
                painter.clip_rsuperellipse_operation(
                    rsuperellipse_of(BOUNDS, circular_corners()),
                    clip,
                    op,
                );
            }),
        ),
        (
            "rounded rectangle with an elliptical corner",
            Path::from_rrect(rrect_of(BOUNDS, elliptical_corners())),
            Recorded::As(|painter, clip, op| {
                painter.clip_rrect_operation(rrect_of(BOUNDS, elliptical_corners()), clip, op);
            }),
        ),
        (
            "rounded rectangle whose radii pass its sides",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 80.0)),
            Recorded::As(|painter, clip, op| {
                painter.clip_rrect_operation(RRect::from_rect_circular(BOUNDS, 22.0), clip, op);
            }),
        ),
        (
            "oval",
            Path::oval(BOUNDS),
            Recorded::Standing(RRect::from_rect_elliptical(BOUNDS, 30.0, 22.0)),
        ),
        (
            "circle",
            Path::circle(Point::new(42.0, 32.0), 22.0),
            Recorded::Standing(RRect::from_rect_circular(circle, 22.0)),
        ),
        (
            "rounded superellipse with an elliptical corner",
            Path::from_rsuperellipse(rsuperellipse_of(BOUNDS, elliptical_corners())),
            Recorded::Path,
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
    for (shape, path, expected) in &shapes {
        for (place, transform) in transforms {
            for clip in [Clip::HardEdge, Clip::AntiAlias] {
                for op in [ClipOp::Intersect, ClipOp::Difference] {
                    let what = format!("{shape}, {place}, {clip:?}, {op:?}");
                    let of_path = recorded(transform, &mut |painter| {
                        painter.clip_path_operation(path, clip, op);
                    });
                    match expected {
                        Recorded::As(direct) => {
                            let of_shape =
                                recorded(transform, &mut |painter| direct(painter, clip, op));
                            assert_eq!(of_path, of_shape, "{what}");
                            assert!(!of_path.contains("Path("), "{what}: {of_path}");
                        }
                        Recorded::Standing(rrect) => {
                            assert!(
                                of_path.starts_with(&format!("[RRect({rrect:?})")),
                                "{what}: {of_path}"
                            );
                        }
                        Recorded::Path => {
                            assert!(of_path.starts_with("[Path("), "{what}: {of_path}");
                        }
                    }
                }
            }
        }
    }
    let contour = contour_of(&shapes[2].1);
    let of_contour = recorded(transforms[0].1, &mut |painter| {
        painter.clip_path_operation(&contour, Clip::AntiAlias, ClipOp::Intersect);
    });
    assert!(
        of_contour.starts_with("[Path("),
        "a path that is no shape keeps the path's link: {of_contour}"
    );
    painter.finish_frame();
}

/// A path made as a shape clips as the shape however large or small it is: a
/// box far wider than an `f32` tells pixels apart in, a corner below the
/// smallest `f32`, and a box recorded 2^20 units away, which leaves what the
/// same box beside the origin does, its corners included. The frame draws what
/// the shape leaves of it, under a hard clip and a soft one.
#[test]
fn a_path_made_as_a_shape_clips_as_it_at_any_size() {
    const AWAY: f64 = 1_048_060.0;
    let wide = Rect::from_ltrb(-60_000_000.0, 10.0, 60_000_000.0, 54.0);
    let card = |away: f64| Rect::from_ltrb(-515.95 - away, 10.0, 60.0 - away, 54.0);
    let rrect = |rect, radius| Path::from_rrect(RRect::from_rect_circular(rect, radius));
    let superellipse =
        |rect, radius| Path::from_rsuperellipse(RSuperellipse::from_rect_circular(rect, radius));
    // Each with the same box beside the origin, where there is one.
    let rows: [(&str, Path, Option<Path>); 9] = [
        ("a wide rectangle", Path::rectangle(wide), None),
        ("a wide oval", Path::oval(wide), None),
        ("a wide rounded rectangle", rrect(wide, 9.5), None),
        ("a wide superellipse", superellipse(wide, 9.5), None),
        ("a corner below an f32", rrect(BOUNDS, 1e-46), None),
        (
            "a superellipse corner below an f32",
            superellipse(BOUNDS, 1e-46),
            None,
        ),
        (
            "a far rectangle",
            Path::rectangle(card(AWAY)),
            Some(Path::rectangle(card(0.0))),
        ),
        (
            "a far rounded rectangle",
            rrect(card(AWAY), 9.5),
            Some(rrect(card(0.0), 9.5)),
        ),
        (
            "a far superellipse",
            superellipse(card(AWAY), 9.5),
            Some(superellipse(card(0.0), 9.5)),
        ),
    ];
    let mut stage = Stage::new((SIZE, SIZE));
    let mut frame = |name: &str, path: &Path, away: Option<f64>, clip: Clip| {
        assert!(
            crate::record::path_shape::PathShape::of(path).is_some(),
            "{name}: the path is one shape"
        );
        let mut links = String::new();
        let frame = stage
            .frame(|painter| {
                painter.save();
                let upright = painter.ctm();
                if let Some(away) = away {
                    painter.scale(1.1, 1.0);
                    painter.translate(Offset::new(away, 0.0));
                }
                painter.clip_path_operation(path, clip, ClipOp::Intersect);
                links = painter.captured_group_clip().chain.describe();
                painter.set_ctm(upright);
                let window = Rect::from_ltrb(0.0, 0.0, 96.0, 96.0);
                painter.draw_rect(window, &Paint::fill(Color::RED));
                painter.restore();
            })
            .unwrap_or_else(|error| panic!("{name}, {clip:?}: {error}"));
        assert!(!links.contains("Path("), "{name}, {clip:?}: {links}");
        frame.pixels
    };
    for (name, path, beside) in &rows {
        let away = beside.as_ref().map(|_| AWAY);
        for clip in [Clip::HardEdge, Clip::AntiAlias] {
            let pixels = frame(name, path, away, clip);
            for (y, expected) in [(8, BLACK), (11, RED), (32, RED), (52, RED), (56, BLACK)] {
                assert_eq!(
                    pixel_at(&pixels, SIZE, 40, y),
                    expected,
                    "{name}, {clip:?}: row {y}"
                );
            }
            let Some(beside) = beside else { continue };
            let near = frame(name, beside, Some(0.0), clip);
            assert_eq!(
                pixel_at(&near, SIZE, 67, 32),
                BLACK,
                "{name}: past its side"
            );
            // A sample of 64 may fall the other way.
            let off = pixels
                .iter()
                .zip(&near)
                .map(|(far, near)| far.abs_diff(*near))
                .max();
            assert!(off <= Some(4), "{name}, {clip:?}: {off:?} levels");
        }
    }
}

/// A path clip whose curves are more edges than the masks of a frame may take
/// is refused as they are laid out, with the memory they took given back, and
/// the next frame draws under a clip that needs a mask.
///
/// Red-check: hand `ClipChain::contours_into` a `usize::MAX` in place of what
/// `GpuResources::clip_work_left` leaves, and the refusal comes only once all of
/// them are laid out, millions past the limit.
/// ```diff
/// src/replay/clip.rs
/// -            .contours_into(first, extent, most, &mut self.contours)
/// +            .contours_into(first, extent, usize::MAX, &mut self.contours)
/// ```
/// Return the refusal from `ClipReplayState::work_out` and keep the contours, and
/// the edges are not given back.
/// ```diff
/// src/replay/clip.rs
///                  // What was asked for on the way to the limit is no measure of a frame.
/// -                self.contours = ClipContours::default();
/// ```
#[test]
fn a_path_clip_past_the_work_of_a_frame_is_refused_and_the_next_draws() {
    let window = Rect::from_ltrb(0.0, 0.0, 96.0, 96.0);
    let scribble = past_the_work_of_a_frame();
    let mut triangle = Path::new();
    triangle.move_to(Point::new(0.0, 0.0));
    triangle.line_to(Point::new(96.0, 0.0));
    triangle.line_to(Point::new(0.0, 96.0));
    triangle.close();

    let frame = |stage: &mut Stage, path: &Path| {
        stage.frame(|painter| {
            painter.save();
            painter.clip_path_operation(path, Clip::AntiAlias, ClipOp::Intersect);
            painter.draw_rect(window, &Paint::fill(Color::RED));
            painter.restore();
        })
    };
    let mut stage = Stage::new((SIZE, SIZE));
    let refused = frame(&mut stage, &scribble).map(|frame| frame.clip_work);
    // An edge past the limit at most: it was refused as it was laid out.
    assert!(
        matches!(
            refused,
            Err(crate::Error::PreparedResourceLimit { requested, limit, .. })
                if requested - limit < 1000
        ),
        "{refused:?}"
    );
    assert!(stage.replay_scratch() < 1000, "the edges are given back");
    let drawn = frame(&mut stage, &triangle).expect("a triangle is admitted");
    assert_eq!(drawn.work.clip_masks, 1);
    assert_eq!(pixel_at(&drawn.pixels, SIZE, 20, 20), RED);
    assert_eq!(pixel_at(&drawn.pixels, SIZE, 80, 80), BLACK);
}

/// A clip to a path made as one shape covers the pixels the contour of that
/// path covers: every antialiased pixel within what flattening moves, and a
/// hard clip keeps each pixel the contour covers and none it leaves. Four
/// independent circular corners, one of them square; one elliptical corner;
/// four independent elliptical corners whose radii fit and whose radii exceed
/// a side (so the path scales them); circular radii past the sides, on the
/// grid and off it; an oval, whose clip keeps its bounds as its fill does, on
/// the grid and off it; a circle; and a superellipse; intersected and cut
/// out; on the axes, non-uniformly scaled off the grid, and turned.
///
/// Red-check: with the clip of an oval fitted to the grid, as the clip of a
/// rounded rectangle the direct fill draws is, pixel (34, 10) of the oval off
/// the grid reads 80 where its contour leaves 0.
/// ```diff
/// src/painter/transform_clip.rs
/// -            PathShape::Oval(bounds) => PathShape::oval_link(bounds),
/// +            PathShape::Oval(bounds) => self.state.fit_rrect_bounds(PathShape::oval_link(bounds)),
/// ```
#[test]
fn a_path_made_as_one_shape_clips_the_pixels_its_contour_covers() {
    #[derive(Clone, Copy)]
    enum Placement {
        OnAxes,
        ScaledOffGrid,
        Turned,
    }
    let off_the_grid = BOUNDS.translate_offset(Offset::new(0.3, 0.3));
    let shapes: [(&str, Path); 11] = [
        ("rectangle", Path::rectangle(BOUNDS)),
        (
            "rounded rectangle, four circular corners",
            Path::from_rrect(rrect_of(BOUNDS, circular_corners())),
        ),
        (
            "rounded rectangle with an elliptical corner",
            Path::from_rrect(rrect_of(BOUNDS, elliptical_corners())),
        ),
        (
            "rounded rectangle, four elliptical corners",
            Path::from_rrect(rrect_of(BOUNDS, four_elliptical_corners())),
        ),
        (
            "rounded rectangle, four elliptical corners past its sides",
            Path::from_rrect(rrect_of(BOUNDS, four_elliptical_corners_past_sides())),
        ),
        (
            "rounded rectangle, four elliptical corners past its sides, off the grid",
            Path::from_rrect(rrect_of(off_the_grid, four_elliptical_corners_past_sides())),
        ),
        (
            "rounded rectangle whose radii pass its sides",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 80.0)),
        ),
        ("oval", Path::oval(BOUNDS)),
        ("oval off the grid", Path::oval(off_the_grid)),
        ("circle", Path::circle(Point::new(42.0, 40.0), 22.0)),
        (
            "rounded superellipse, four circular corners",
            Path::from_rsuperellipse(rsuperellipse_of(BOUNDS, circular_corners())),
        ),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new((SIZE, SIZE));
    for (name, path) in shapes {
        for (place, op, placement) in [
            ("on the axes", ClipOp::Intersect, Placement::OnAxes),
            (
                "scaled, off the grid",
                ClipOp::Intersect,
                Placement::ScaledOffGrid,
            ),
            ("turned", ClipOp::Intersect, Placement::Turned),
            ("cut out", ClipOp::Difference, Placement::OnAxes),
        ] {
            let apply_placement = |painter: &mut FramePainter| match placement {
                Placement::OnAxes => {}
                Placement::ScaledOffGrid => {
                    painter.scale(1.25, 0.75);
                    painter.translate(Offset::new(0.3, 0.4));
                }
                Placement::Turned => turned(painter),
            };
            let mut clipped = |use_contour: bool, clip: Clip| {
                stage
                    .frame(|painter| {
                        apply_placement(painter);
                        let target = if use_contour {
                            use crate::record::path_shape::PathShape;
                            match PathShape::of(&path) {
                                Some(PathShape::Rect(rect)) => contour_of(&Path::rectangle(
                                    painter.state.fit_rect_bounds(rect),
                                )),
                                Some(PathShape::RRect(rrect)) => contour_of(&Path::from_rrect(
                                    painter.state.fit_rrect_bounds(rrect),
                                )),
                                Some(PathShape::RSuperellipse(rse)) => {
                                    contour_of(&Path::from_rsuperellipse(
                                        painter.state.fit_rsuperellipse_bounds(rse),
                                    ))
                                }
                                Some(PathShape::Oval(_)) | None => contour_of(&path),
                            }
                        } else {
                            path.clone()
                        };
                        painter.clip_path_operation(&target, clip, op);
                        painter.draw_rect(Rect::from_ltrb(-100.0, -100.0, 200.0, 200.0), &fill);
                    })
                    .expect("the clipped frame renders")
            };
            let reference = clipped(true, Clip::AntiAlias);
            let soft = clipped(false, Clip::AntiAlias);
            let hard = clipped(false, Clip::HardEdge);
            let coverage = |frame: &Rendered, at: usize| frame.pixels[at * 4];
            let (mut covered, mut left) = (0, 0);
            for at in 0..(SIZE * SIZE) as usize {
                let (x, y) = (at % SIZE as usize, at / SIZE as usize);
                let what = format!("{name}, {place}, pixel ({x}, {y})");
                let expected = coverage(&reference, at);
                assert!(
                    coverage(&soft, at).abs_diff(expected) <= SAMPLED,
                    "{what}: antialiased {} for the contour's {expected}",
                    coverage(&soft, at),
                );
                if expected >= 255 - SAMPLED {
                    assert_eq!(coverage(&hard, at), 255, "{what}: hard, covered");
                    covered += 1;
                }
                if expected <= SAMPLED {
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

/// What of a shape's own draw goes through the device grid (ADR-0425 §4).
#[derive(Clone, Copy, PartialEq)]
enum Fits {
    /// Every edge: on the axes each pixel is covered or left whole.
    Edges,
    /// The bounds, around corners that curve between pixels.
    Bounds,
    /// Nothing: the shape stands where it was recorded.
    Nothing,
}

/// The per-frame GPU work, without one-time cache creations (`texture_creations`,
/// `bind_group_creations`) that the first frame populates and the second reuses.
fn steady_work(mut work: crate::device::encoder::GpuWork) -> crate::device::encoder::GpuWork {
    work.texture_creations = 0;
    work.bind_group_creations = 0;
    work
}

/// A path made as one shape, by its name, the draw of that shape, and what of the draw fits the
/// grid.
type ShapeRow = (&'static str, Path, fn(&mut FramePainter, &Paint), Fits);

fn shapes_of_paths() -> [ShapeRow; 8] {
    const CIRCLE: Rect<f64> = Rect::from_ltrb(20.0, 10.0, 64.0, 54.0);
    [
        (
            "rectangle",
            Path::rectangle(BOUNDS),
            |painter, paint| painter.draw_rect(BOUNDS, paint),
            Fits::Edges,
        ),
        (
            "rounded rectangle",
            Path::from_rrect(rrect_of(BOUNDS, circular_corners())),
            |painter, paint| painter.draw_rrect(rrect_of(BOUNDS, circular_corners()), paint),
            Fits::Bounds,
        ),
        (
            "rounded rectangle with an elliptical corner",
            Path::from_rrect(rrect_of(BOUNDS, elliptical_corners())),
            |painter, paint| painter.draw_rrect(rrect_of(BOUNDS, elliptical_corners()), paint),
            Fits::Bounds,
        ),
        (
            "rounded rectangle, four elliptical corners past its sides",
            Path::from_rrect(rrect_of(BOUNDS, four_elliptical_corners_past_sides())),
            |painter, paint| {
                painter.draw_rrect(
                    rrect_of(BOUNDS, four_elliptical_corners_past_sides()),
                    paint,
                );
            },
            Fits::Bounds,
        ),
        (
            "rounded rectangle whose radii pass its sides",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9999.0)),
            |painter, paint| painter.draw_rrect(RRect::from_rect_circular(BOUNDS, 22.0), paint),
            Fits::Bounds,
        ),
        (
            "rounded superellipse",
            Path::from_rsuperellipse(rsuperellipse_of(BOUNDS, circular_corners())),
            |painter, paint| {
                painter.draw_rsuperellipse(rsuperellipse_of(BOUNDS, circular_corners()), paint);
            },
            Fits::Bounds,
        ),
        (
            "oval",
            Path::oval(BOUNDS),
            |painter, paint| painter.draw_oval(BOUNDS, paint),
            Fits::Nothing,
        ),
        (
            "circle",
            Path::circle(Point::new(42.0, 32.0), 22.0),
            |painter, paint| painter.draw_oval(CIRCLE, paint),
            Fits::Nothing,
        ),
    ]
}

/// A plain fill of a path made as one shape is the draw of that shape: the
/// same pixels for the same work, one draw in the frame's single-sample
/// content pass, on the grid, off it, stretched and turned. The contour of
/// the path, which no route reads a shape from, opens a four-sample pass
/// (`multisample_passes == 1`). Wherever the shape's draw stands where the
/// contour does, it covers the area each pixel has inside the contour: all of
/// it for a rectangle on the axes, and within the ramp of its antialiasing
/// for a curve or a turned edge.
///
/// Red-check: with a path's fill left on the path route, the rectangle on
/// the grid opens a four-sample pass (`multisample_passes == 1`) where this
/// expects none.
/// ```diff
/// src/painter/draw.rs
/// -        if !shares_edges {
/// +        if !shares_edges && paint.style != flui_painting::paint::PaintStyle::Fill {
/// ```
#[test]
fn a_plain_fill_of_a_path_made_as_one_shape_is_the_draw_of_its_shape() {
    type Transform = fn(&mut FramePainter);
    let shapes = shapes_of_paths();
    // The transform, whether a draw that fits the grid stays where its
    // contour is under it, and whether it keeps the axes.
    let transforms: [(&str, Transform, bool, bool); 4] = [
        ("on the grid", |_| {}, true, true),
        (
            "off the grid",
            |painter| painter.translate(Offset::new(0.4, 0.6)),
            false,
            true,
        ),
        (
            "stretched",
            |painter| painter.scale(1.25, 0.75),
            false,
            true,
        ),
        ("turned", turned, true, false),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new((SIZE, SIZE));
    for (name, path, draw, fits) in &shapes {
        let contour = contour_of(path);
        for (place, transform, keeps_its_place, upright) in transforms {
            let what = format!("{name}, {place}");
            let mut frame = |draw: &dyn Fn(&mut FramePainter)| {
                stage
                    .frame(|painter| {
                        transform(painter);
                        draw(painter);
                    })
                    .expect("the frame renders")
            };
            let of_path = frame(&|painter| painter.draw_path(path, &fill));
            let of_shape = frame(&|painter| draw(painter, &fill));
            // The contour is no shape, and its paint keeps it off the tiles of
            // ADR-0512: what the path's own draw is told apart from.
            let of_contour = frame(&|painter| {
                painter.draw_path(&contour, &fill.clone().with_shared_edges(true));
            });
            assert_eq!(
                steady_work(of_path.work),
                steady_work(of_shape.work),
                "{what}"
            );
            assert_eq!(
                of_path.work.render_passes, 1,
                "{what}: one single-sample pass"
            );
            assert_eq!(
                of_path.work.multisample_passes, 0,
                "{what}: no four-sample pass"
            );
            assert_eq!(of_path.work.draws, 1, "{what}");
            assert_eq!(
                of_contour.work.render_passes, 1,
                "{what}: one pass for the contour"
            );
            assert_eq!(
                of_contour.work.multisample_passes, 1,
                "{what}: a four-sample pass for the contour"
            );
            assert!(
                of_path.pixels == of_shape.pixels,
                "{what}: the shape's pixels"
            );
            if *fits != Fits::Nothing && !keeps_its_place {
                continue;
            }
            // The area each pixel has inside the contour, from the 64
            // samples of a clip to it.
            let area = frame(&|painter| {
                painter.clip_path_operation(&contour, Clip::AntiAlias, ClipOp::Intersect);
                painter.draw_rect(Rect::from_ltrb(-200.0, -200.0, 400.0, 400.0), &fill);
            });
            let near = if *fits == Fits::Edges && upright {
                0
            } else {
                SAMPLED + RAMP
            };
            let (mut covered, mut left) = (0, 0);
            for at in 0..(SIZE * SIZE) as usize {
                let (x, y) = (at % SIZE as usize, at / SIZE as usize);
                let (shape, expected) = (of_path.pixels[at * 4], area.pixels[at * 4]);
                assert!(
                    shape.abs_diff(expected) <= near,
                    "{what}, pixel ({x}, {y}): {shape} for the contour's {expected}"
                );
                covered += usize::from(expected == 255);
                left += usize::from(expected == 0);
            }
            assert!(
                covered > 1000 && left > 1000,
                "{what}: the fill covers a part of the target and leaves a part: \
                 {covered} covered, {left} left"
            );
        }
    }
}

/// Any other paint of a path made as one shape is the draw of its shape too: the same pixels for
/// the same work, off the grid and turned, for a stroke with each join and dashed, an aliased
/// fill, a blend in place and one that reads what is under it, a gradient, an image and a blurred
/// mask. Only a smooth fill that shares its edges is drawn from the contour.
///
/// Red-check: with a stroke left on the path route, the rectangle's stands off the grid.
/// ```diff
/// src/painter/draw.rs
/// -        if !shares_edges {
/// +        if !shares_edges && paint.style != flui_painting::paint::PaintStyle::Stroke {
/// ```
#[test]
fn every_paint_of_a_path_made_as_one_shape_is_the_draw_of_its_shape() {
    use flui_painting::paint::{Image, ImageShader, StrokeJoin};

    type Transform = fn(&mut FramePainter);

    let image = Shader::Image(ImageShader::from_image(
        Image::from_rgba8(1, 1, vec![255, 0, 0, 255]),
        TileMode::Clamp,
        TileMode::Clamp,
    ));
    let across = Shader::linear_gradient(
        Offset::new(BOUNDS.left(), BOUNDS.top()),
        Offset::new(BOUNDS.right(), BOUNDS.top()),
        [Color::RED, Color::rgb(128, 64, 0)],
        TileMode::Clamp,
    );
    let (fill, stroke) = (Paint::fill(Color::RED), Paint::stroke(Color::RED, 3.0));
    let blur = MaskFilter::blur(BlurStyle::Normal, 2.0).expect("a finite sigma");
    let paints: [(&str, Paint); 12] = [
        ("a stroke", stroke.clone()),
        (
            "a stroke that asks to share its edges",
            stroke.clone().with_shared_edges(true),
        ),
        (
            "a stroke with a round join",
            stroke.clone().with_stroke_join(StrokeJoin::Round),
        ),
        (
            "a stroke with a bevel join",
            stroke.clone().with_stroke_join(StrokeJoin::Bevel),
        ),
        (
            "a dashed stroke",
            stroke.clone().with_dash(vec![6.0, 4.0], 0.0),
        ),
        ("a stroke in a gradient", stroke.with_shader(across.clone())),
        ("an aliased fill", fill.clone().with_anti_alias(false)),
        (
            "a blend in place",
            fill.clone().with_blend_mode(BlendMode::Plus),
        ),
        (
            "a blend that reads what is under it",
            fill.clone().with_blend_mode(BlendMode::Difference),
        ),
        ("a gradient", fill.clone().with_shader(across)),
        ("an image", fill.clone().with_shader(image)),
        ("a blurred mask", fill.clone().with_mask_filter(blur)),
    ];
    let places: [(&str, Transform); 2] = [
        ("off the grid", |painter| {
            painter.translate(Offset::new(0.4, 0.6));
        }),
        ("turned", turned),
    ];
    let mut stage = Stage::new((SIZE, SIZE));
    for (shape, path, draw, _) in &shapes_of_paths() {
        for (name, paint) in &paints {
            for (place, transform) in places {
                let what = format!("{shape}, {name}, {place}");
                let mut frame = |draw: &dyn Fn(&mut FramePainter)| {
                    stage
                        .frame(|painter| {
                            transform(painter);
                            draw(painter);
                        })
                        .expect("the frame renders")
                };
                // The first frame leaves the tiles of a contour to the next.
                frame(&|painter| draw(painter, paint));
                let of_shape = frame(&|painter| draw(painter, paint));
                let of_path = frame(&|painter| painter.draw_path(path, paint));
                assert_eq!(
                    steady_work(of_path.work),
                    steady_work(of_shape.work),
                    "{what}"
                );
                assert!(
                    of_path.pixels == of_shape.pixels,
                    "{what}: the shape's pixels"
                );
                let inked = of_path.pixels.as_chunks::<4>().0.iter();
                assert!(inked.clone().any(|pixel| pixel[0] > 0), "{what}: it draws");
            }
        }
        let sharing = fill.clone().with_shared_edges(true);
        let shared = stage
            .frame(|painter| painter.draw_path(path, &sharing))
            .expect("the frame renders");
        assert_eq!(
            shared.work.multisample_passes, 1,
            "{shape}: a fill that shares its edges is drawn from its contour"
        );
    }
}

/// A rectangle without a width is drawn as its contour is by the paints that ink one, and by none
/// that fills: a stroke of it is a line, in a colour and in a gradient.
#[test]
fn a_rectangle_without_a_width_is_drawn_as_its_contour() {
    let line = Path::rectangle(Rect::from_ltrb(40.0, 10.0, 40.0, 54.0));
    let down = Shader::linear_gradient(
        Offset::new(40.0, 10.0),
        Offset::new(40.0, 54.0),
        [Color::RED, Color::rgb(128, 64, 0)],
        TileMode::Clamp,
    );
    let mut stage = Stage::new((SIZE, SIZE));
    for (name, paint, inks) in [
        ("a stroke", Paint::stroke(Color::RED, 4.0), true),
        (
            "a stroke in a gradient",
            Paint::stroke(Color::RED, 4.0).with_shader(down.clone()),
            true,
        ),
        (
            "an aliased fill",
            Paint::fill(Color::RED).with_anti_alias(false),
            false,
        ),
        (
            "a gradient",
            Paint::fill(Color::RED).with_shader(down),
            false,
        ),
    ] {
        let [of_path, of_contour] = [&line, &contour_of(&line)].map(|path| {
            stage
                .frame(|painter| painter.draw_path(path, &paint))
                .expect("the frame renders")
                .pixels
        });
        assert_eq!(
            of_path.iter().step_by(4).any(|&red| red > 0),
            inks,
            "{name}"
        );
        let apart = of_path
            .iter()
            .zip(&of_contour)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(
            apart <= Some(2),
            "{name}: {apart:?} levels from its contour"
        );
    }
}

/// A `Material` fills its surface with the path of its shape and clips its
/// child to the same path. Whatever the shape and wherever it stands, the
/// clip covers what the fill covers: both on the device grid for a rectangle
/// and a rounded shape the direct fill draws, both where the path stands
/// for the others (ADR-0425 §4). A rectangle's two coverages are equal on
/// the axes. A curve's, and a turned edge's, differ by what the fill and the
/// clip each resolve of one pixel: the ramp of a shape's antialiasing, and
/// the four samples of a tessellated pass.
///
/// Red-check: with the fill of a rectangle left on the path route, pixel
/// (12, 10) off the grid reads a clip of 0 over a fill of 64.
/// ```diff
/// src/painter/draw.rs
/// -                Some(PathShape::Rect(rect)) => return self.draw_rect(rect, paint),
/// +                Some(PathShape::Rect(_)) => {}
/// ```
#[test]
fn a_path_made_as_one_shape_is_clipped_where_its_fill_ends() {
    type Transform = fn(&mut FramePainter);
    /// A fill by the shape's own draw against its clip, where either has a
    /// curve or a turned edge.
    const DRAWN: u8 = SAMPLED + RAMP;
    /// A fill by a four-sample tessellated pass against the clip of its shape.
    const TESSELLATED: u8 = FOUR_SAMPLES + SAMPLED;
    // The path, and how far the coverage of its clip may stand from the
    // coverage of its fill: on the axes, and turned.
    let shapes: [(&str, Path, u8, u8); 10] = [
        ("rectangle", Path::rectangle(BOUNDS), 0, DRAWN),
        (
            "rounded rectangle",
            Path::from_rrect(rrect_of(BOUNDS, circular_corners())),
            DRAWN,
            DRAWN,
        ),
        (
            "rounded superellipse",
            Path::from_rsuperellipse(rsuperellipse_of(BOUNDS, circular_corners())),
            DRAWN,
            DRAWN,
        ),
        (
            "rounded rectangle with an elliptical corner",
            Path::from_rrect(rrect_of(BOUNDS, elliptical_corners())),
            DRAWN,
            DRAWN,
        ),
        (
            "rounded rectangle, four elliptical corners",
            Path::from_rrect(rrect_of(BOUNDS, four_elliptical_corners())),
            DRAWN,
            DRAWN,
        ),
        (
            "rounded rectangle, four elliptical corners past its sides",
            Path::from_rrect(rrect_of(BOUNDS, four_elliptical_corners_past_sides())),
            DRAWN,
            DRAWN,
        ),
        (
            "rounded rectangle whose radii pass its sides",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 80.0)),
            DRAWN,
            DRAWN,
        ),
        (
            "rounded superellipse with an elliptical corner",
            Path::from_rsuperellipse(rsuperellipse_of(BOUNDS, elliptical_corners())),
            TESSELLATED,
            TESSELLATED,
        ),
        ("oval", Path::oval(BOUNDS), DRAWN, DRAWN),
        (
            "circle",
            Path::circle(Point::new(42.0, 32.0), 22.0),
            DRAWN,
            DRAWN,
        ),
    ];
    // The transform, and whether it keeps the axes.
    let transforms: [(&str, Transform, bool); 4] = [
        ("on the grid", |_| {}, true),
        (
            "off the grid",
            |painter| painter.translate(Offset::new(0.4, 0.6)),
            true,
        ),
        (
            "scaled, off the grid",
            |painter| {
                painter.scale(1.25, 1.5);
                painter.translate(Offset::new(0.3, 0.2));
            },
            true,
        ),
        ("turned", turned, false),
    ];
    let everywhere = Rect::from_ltrb(-200.0, -200.0, 400.0, 400.0);
    let mut stage = Stage::new((SIZE * 2, SIZE * 2));
    for (name, path, on_the_axes, when_turned) in &shapes {
        for (place, transform, upright) in transforms {
            let what = format!("{name}, {place}");
            let near = if upright { *on_the_axes } else { *when_turned };
            let filled = stage
                .frame(|painter| {
                    transform(painter);
                    painter.draw_path(path, &Paint::fill(Color::RED));
                })
                .expect("the fill renders");
            let clipped = stage
                .frame(|painter| {
                    transform(painter);
                    painter.clip_path_operation(path, Clip::AntiAlias, ClipOp::Intersect);
                    painter.draw_rect(everywhere, &Paint::fill(Color::RED));
                })
                .expect("the clipped child renders");
            let (mut covered, mut left) = (0, 0);
            for at in 0..(SIZE * SIZE * 4) as usize {
                let (x, y) = (at % (SIZE * 2) as usize, at / (SIZE * 2) as usize);
                let (fill, clip) = (filled.pixels[at * 4], clipped.pixels[at * 4]);
                assert!(
                    clip.abs_diff(fill) <= near,
                    "{what}, pixel ({x}, {y}): a clip of {clip} over a fill of {fill}"
                );
                covered += usize::from(fill == 255);
                left += usize::from(fill == 0);
            }
            assert!(
                covered > 1000 && left > 1000,
                "{what}: the fill covers a part of the target and leaves a part: \
                 {covered} covered, {left} left"
            );
        }
    }
}

/// The clip of a `Material` cuts where its fill ends when the two stand off
/// the grid, for a rectangle and for a rounded rectangle the direct fill
/// draws: both fit their bounds to it (ADR-0425 §4), so the child covers the
/// surface to its last column and nothing of the surface's colour is left
/// beside it. The fill runs from 12.3 to 72.3 by 10.6 to 54.6 and fits to
/// 12, 72, 11 and 55.
///
/// Red-check: a clip left at the contour covers six of the eight sample
/// columns of column 12 and keeps 64 of the fill's red there: row 25 reads
/// (64, 191, 0) for the content's green.
/// ```diff
/// src/painter/transform_clip.rs
/// -        if let Some(shape) = crate::record::path_shape::PathShape::of(path) {
/// +        if let Some(shape) = crate::record::path_shape::PathShape::of(path).filter(|_| false) {
/// ```
/// A rectangle's fill left on the path route runs three tenths into column 72,
/// past its clip, which reads (128, 0, 0) for black.
/// ```diff
/// src/painter/draw.rs
/// -                Some(PathShape::Rect(rect)) => return self.draw_rect(rect, paint),
/// +                Some(PathShape::Rect(_)) => {}
/// ```
#[test]
fn a_material_clips_where_its_fill_ends_off_the_grid() {
    let shapes = [
        ("rectangle", Path::rectangle(BOUNDS)),
        (
            "rounded rectangle",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9.5)),
        ),
        (
            "rounded rectangle with an elliptical corner",
            Path::from_rrect(rrect_of(BOUNDS, elliptical_corners())),
        ),
    ];
    let mut stage = Stage::new((SIZE, SIZE));
    for (name, path) in shapes {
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
        let at = |x: u32, y: u32| pixel_at(&frame.pixels, SIZE, x, y);
        // Clear of the corners: their curves end within 20 horizontally and 14 vertically.
        for y in 25..40 {
            assert_eq!(at(11, y), BLACK, "{name}: left of the fill, row {y}");
            assert_eq!(at(12, y), GREEN, "{name}: first column, row {y}");
            assert_eq!(at(71, y), GREEN, "{name}: last column, row {y}");
            assert_eq!(at(72, y), BLACK, "{name}: right of the fill, row {y}");
        }
        for x in 30..50 {
            assert_eq!(at(x, 10), BLACK, "{name}: above the fill, column {x}");
            assert_eq!(at(x, 11), GREEN, "{name}: first row, column {x}");
            assert_eq!(at(x, 54), GREEN, "{name}: last row, column {x}");
            assert_eq!(at(x, 55), BLACK, "{name}: below the fill, column {x}");
        }
    }
}

/// The clip of a pill-shaped `Material` cuts where its fill ends wherever the
/// widget stands. The fill is drawn in the widget's own coordinates and the
/// clip is its path moved to where the widget is painted, a move that may
/// round the pill's height an ulp below its two radii: the pill is fitted
/// again, and both stand on the grid (ADR-0425 §4).
///
/// Red-check: with the radii of a moved path left as they were, and a
/// rounded rectangle they exceed drawn from its curves, the clip of the first
/// pill covers a part of the row above its fill: pixel (38, 10) reads 96 of
/// green where this expects 0.
/// ```diff
/// /crates/flui-painting/src/paint/path/shape.rs
/// +            Self::RRect(rrect) if 2.0 * rrect.top_left.y > rrect.translate_offset(offset).height() => Self::None,
///              Self::RRect(rrect) => Self::RRect(rrect.translate_offset(offset)).fitted(),
/// ```
#[test]
fn a_moved_pill_clips_where_its_fill_ends() {
    let mut stage = Stage::new((SIZE, SIZE));
    let mut shown = 0;
    for step in 0..400 {
        let height = 30.0 + f64::from(step % 41) * 0.337;
        let pill = Rect::from_ltrb(0.0, 0.0, 60.0, height);
        let origin = Offset::new(12.3, 10.0 + f64::from(step) * 0.0137);
        // The moves that round the height down are the ones that differ.
        if pill.translate_offset(origin).height() >= height || shown == 12 {
            continue;
        }
        shown += 1;
        let shape = Path::from_rrect(RRect::from_rect_circular(pill, height / 2.0));
        let frame = stage
            .frame(|painter| {
                painter.save();
                painter.translate(origin);
                painter.draw_path(&shape, &Paint::fill(Color::RED));
                painter.restore();
                painter.clip_path_operation(
                    &shape.translate(origin),
                    Clip::AntiAlias,
                    ClipOp::Intersect,
                );
                painter.draw_rect(
                    Rect::from_ltrb(-100.0, -100.0, 200.0, 200.0),
                    &Paint::fill(Color::GREEN),
                );
            })
            .expect("the frame renders");
        assert_eq!(
            frame.work.multisample_passes, 0,
            "a pill of {height} at {origin:?}: no four-sample pass"
        );
        let (first, last) = (
            origin.dy.round() as u32,
            (origin.dy + height).round() as u32,
        );
        // Clear of the corners, whose curves end within 23 of either end.
        for x in 38..46 {
            for y in 0..SIZE {
                let expected = if (first..last).contains(&y) {
                    GREEN
                } else {
                    BLACK
                };
                assert_eq!(
                    pixel_at(&frame.pixels, SIZE, x, y),
                    expected,
                    "a pill of {height} at {origin:?}, pixel ({x}, {y})"
                );
            }
        }
    }
    assert_eq!(shown, 12, "moves that round the height down");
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

/// The path of a `Material`'s shape, by which it fills its surface and clips
/// its child: a rounded rectangle with corners of 28, which is 56 device
/// pixels.
fn material_shape(card: Rect<f64>) -> Path {
    Path::from_rrect(RRect::from_rect_circular(card, 28.0))
}

/// What a `Material` paints: its surface, then its child clipped,
/// antialiased, to the path of its shape. The child covers the surface.
fn paint_material(painter: &mut FramePainter, shape: &Path, child: Rect<f64>) {
    painter.draw_path(shape, &Paint::fill(Color::RED));
    painter.save();
    painter.clip_path_operation(shape, Clip::AntiAlias, ClipOp::Intersect);
    painter.draw_rect(child, &Paint::fill(Color::GREEN));
    painter.restore();
}

/// The device pixels of a card of the screen: left, top, right, bottom.
fn device_edges(card: &Rect<f64>) -> [u32; 4] {
    [card.left(), card.top(), card.right(), card.bottom()].map(|logical| (logical * 2.0) as u32)
}

/// A phone screen of twelve cards, each a `Material` with a rounded shape,
/// is drawn in the frame's one content pass, reads no clip mask and admits
/// no work for one: the path is a rounded rectangle with circular
/// corners, which each surface is an instance of and each child's draw
/// carries in its own slot.
///
/// Red-check: with the clip's path left a contour, a mask a card is drawn.
/// ```diff
/// src/painter/transform_clip.rs
/// -        if let Some(shape) = crate::record::path_shape::PathShape::of(path) {
/// +        if let Some(shape) = crate::record::path_shape::PathShape::of(path).filter(|_| false) {
/// ```
#[test]
fn a_screen_of_material_cards_reads_no_clip_mask() {
    let mut stage = Stage::new(SCREEN);
    let frame = stage
        .frame(|painter| {
            painter.scale(2.0, 2.0);
            for card in &cards() {
                paint_material(painter, &material_shape(*card), *card);
            }
        })
        .expect("a screen of cards renders");
    assert_eq!(frame.work.clip_masks, 0, "{:?}", frame.work);
    assert_eq!(frame.clip_work, 0, "no mask, no work");
    assert_eq!(
        frame.work.render_passes, 1,
        "one single-sample pass: {:?}",
        frame.work
    );
    assert_eq!(
        frame.work.multisample_passes, 0,
        "no four-sample pass: {:?}",
        frame.work
    );
    let at = |x: u32, y: u32| pixel_at(&frame.pixels, SCREEN.0, x, y);
    for (index, card) in cards().iter().enumerate() {
        let [left, top, right, bottom] = device_edges(card);
        assert_eq!(at(left + 170, top + 120), GREEN, "card {index}: its centre");
        assert_eq!(at(left, top + 120), GREEN, "card {index}: its first column");
        assert_eq!(
            at(right - 1, top + 120),
            GREEN,
            "card {index}: its last column"
        );
        assert_eq!(at(left + 170, top), GREEN, "card {index}: its first row");
        assert_eq!(
            at(left + 170, bottom - 1),
            GREEN,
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
                GREEN,
                "card {index}: inside the curve by ({x}, {y})"
            );
        }
    }
}

/// The same screen of rectangular surfaces, the shape a `Material` has
/// unless it is given another, a fifth of a logical pixel off the grid as a
/// scrolled list stands: one single-sample content pass and no mask, and
/// every surface ends on a pixel boundary under its child.
///
/// Red-check: with a path's fill left on the path route, the surfaces are
/// tessellated into a four-sample pass (`multisample_passes == 1`) where this
/// expects none.
/// ```diff
/// src/painter/draw.rs
/// -        if !shares_edges {
/// +        if !shares_edges && paint.style != flui_painting::paint::PaintStyle::Fill {
/// ```
#[test]
fn a_screen_of_rectangular_materials_is_one_pass() {
    let mut stage = Stage::new(SCREEN);
    let frame = stage
        .frame(|painter| {
            painter.scale(2.0, 2.0);
            painter.translate(Offset::new(0.0, 0.2));
            for card in &cards() {
                paint_material(
                    painter,
                    &Path::from_rrect(RRect::from_rect_circular(*card, 0.0)),
                    *card,
                );
            }
        })
        .expect("a screen of rectangular surfaces renders");
    assert_eq!(
        frame.work.render_passes, 1,
        "one single-sample pass: {:?}",
        frame.work
    );
    assert_eq!(
        frame.work.multisample_passes, 0,
        "no four-sample pass: {:?}",
        frame.work
    );
    assert_eq!(frame.work.clip_masks, 0, "{:?}", frame.work);
    assert_eq!(frame.clip_work, 0, "no mask, no work");
    let at = |x: u32, y: u32| pixel_at(&frame.pixels, SCREEN.0, x, y);
    for (index, card) in cards().iter().enumerate() {
        // 0.2 logical pixels down is 0.4 device pixels: every row fits back.
        let [left, top, right, bottom] = device_edges(card);
        for (x, y, expected, place) in [
            (left, top, GREEN, "its first pixel"),
            (right - 1, bottom - 1, GREEN, "its last pixel"),
            (left - 1, top + 120, BLACK, "left of it"),
            (right, top + 120, BLACK, "right of it"),
            (left + 170, top - 1, BLACK, "above it"),
            (left + 170, bottom, BLACK, "below it"),
        ] {
            assert_eq!(at(x, y), expected, "card {index}: {place}, ({x}, {y})");
        }
    }
}

/// The same screen of pills, each given the radius of 9999 an application
/// asks for a pill with: one single-sample content pass and no mask.
///
/// Red-check: with the radii left as the path was given them, and a rounded
/// rectangle they exceed drawn from its curves, the twelve surfaces are
/// tessellated into a four-sample pass (`multisample_passes == 1`) where
/// this expects none.
/// ```diff
/// /crates/flui-painting/src/paint/path/shape.rs
/// -        Self::of_shape(ShapeHint::RRect(rrect).fitted())
/// +        let mut path = Self::of_shape(ShapeHint::RRect(rrect).fitted());
/// +        if 2.0 * rrect.top_left.y > rrect.height() {
/// +            let _ = path.geometry();
/// +            path.hint = ShapeHint::None;
/// +        }
/// +        path
/// ```
#[test]
fn a_screen_of_pill_materials_is_one_pass() {
    let mut stage = Stage::new(SCREEN);
    let frame = stage
        .frame(|painter| {
            painter.scale(2.0, 2.0);
            painter.translate(Offset::new(0.0, 0.2));
            for card in &cards() {
                paint_material(
                    painter,
                    &Path::from_rrect(RRect::from_rect_circular(*card, 9999.0)),
                    *card,
                );
            }
        })
        .expect("a screen of pill surfaces renders");
    assert_eq!(
        frame.work.render_passes, 1,
        "one single-sample pass: {:?}",
        frame.work
    );
    assert_eq!(
        frame.work.multisample_passes, 0,
        "no four-sample pass: {:?}",
        frame.work
    );
    assert_eq!(frame.work.clip_masks, 0, "{:?}", frame.work);
    let at = |x: u32, y: u32| pixel_at(&frame.pixels, SCREEN.0, x, y);
    for (index, card) in cards().iter().enumerate() {
        let [left, top, right, bottom] = device_edges(card);
        let middle = top.midpoint(bottom);
        for (x, y, expected, place) in [
            (left, middle, GREEN, "the tip of its left end"),
            (right - 1, middle, GREEN, "the tip of its right end"),
            (left + 170, top, GREEN, "its first row"),
            (left + 170, bottom - 1, GREEN, "its last row"),
            (left + 30, top + 30, BLACK, "past the arc of its left end"),
            (left + 170, top - 1, BLACK, "above it"),
        ] {
            assert_eq!(at(x, y), expected, "card {index}: {place}, ({x}, {y})");
        }
    }
}

/// The same screen with each card's clip between two others, as a scrolling
/// list nests them: a hard clip to the viewport above each `Material`, and a
/// clip to the content inside it, 4 in from the card. Where the content's
/// clip is a rectangle, hard or antialiased, the scissor and the slot hold
/// all three and no mask is resolved. Where it is rounded, one mask a card
/// is, worked out along the edges and the corners of the card: a screen of
/// them takes under a five hundredth of what a frame may
/// (`GpuResources::clip_work_left`).
#[test]
fn a_screen_of_nested_material_clips_fits_the_clip_work_of_a_frame() {
    /// The work of the mask of a card.
    const WORK: usize = 11_000;
    let fill = Paint::fill(Color::RED);
    for (content, radius, masks) in [
        (Clip::HardEdge, 0.0, 0),
        (Clip::AntiAlias, 0.0, 0),
        (Clip::AntiAlias, 2.0, CARDS),
    ] {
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
                        &material_shape(*card),
                        Clip::AntiAlias,
                        ClipOp::Intersect,
                    );
                    let within = card.inset(4.0);
                    if radius > 0.0 {
                        painter.clip_rrect_operation(
                            RRect::from_rect_circular(within, radius),
                            content,
                            ClipOp::Intersect,
                        );
                    } else {
                        painter.clip_rect_operation(within, content, ClipOp::Intersect);
                    }
                    painter.draw_rect(*card, &fill);
                    painter.restore();
                }
            })
            .expect("a screen of nested clips fits the frame's clip work");
        assert_eq!(
            frame.work.clip_masks,
            u64::from(masks > 0),
            "{content:?} of radius {radius}: {:?}",
            frame.work
        );
        assert_eq!(stage.kept_masks(), masks, "{content:?} of radius {radius}");
        assert!(
            frame.clip_work <= masks * WORK,
            "{content:?} of radius {radius}: a work of {} for {masks} masks",
            frame.clip_work
        );
        let at = |x: u32, y: u32| pixel_at(&frame.pixels, SCREEN.0, x, y);
        for (index, card) in cards().iter().enumerate() {
            let [left, top, right, bottom] = device_edges(card);
            assert_eq!(
                at(left + 170, top + 120),
                RED,
                "{content:?} of radius {radius}, card {index}: its centre"
            );
            assert_eq!(
                at(left + 8, top + 120),
                RED,
                "{content:?} of radius {radius}, card {index}: the content's first column"
            );
            assert_eq!(
                at(left + 7, top + 120),
                BLACK,
                "{content:?} of radius {radius}, card {index}: left of the content"
            );
            assert_eq!(
                at(right - 9, top + 120),
                RED,
                "{content:?} of radius {radius}, card {index}: the content's last column"
            );
            assert_eq!(
                at(right - 8, top + 120),
                BLACK,
                "{content:?} of radius {radius}, card {index}: right of the content"
            );
            assert_eq!(
                at(left + 170, bottom - 9),
                RED,
                "{content:?} of radius {radius}, card {index}: the content's last row"
            );
            assert_eq!(
                at(left + 170, bottom - 8),
                BLACK,
                "{content:?} of radius {radius}, card {index}: below the content"
            );
            // Inside the content and past the card's curve.
            for (x, y) in [
                (left + 15, top + 15),
                (right - 16, top + 15),
                (left + 15, bottom - 16),
                (right - 16, bottom - 16),
            ] {
                assert_eq!(
                    at(x, y),
                    BLACK,
                    "{content:?} of radius {radius}, card {index}: past the curve, ({x}, {y})"
                );
            }
        }
    }
}

/// Three clips in one frame, each to the path of a circle or of an oval, cut
/// at the contours of those paths, antialiased and hard, on the grid, off
/// it, stretched and turned. A circle and an oval are carried in each draw's
/// clip slot (`ClipSlot`) and read no mask, whether the frame takes the early-Z path
/// (ADR-0427 §3), which a fourth rectangle beside them lets it, or, turned, the
/// ordered one.
///
/// Red-check: with a clip to a path left at its contour, both circles and
/// ovals resolve three masks where this expects none.
/// ```diff
/// src/painter/transform_clip.rs
/// -        if let Some(shape) = crate::record::path_shape::PathShape::of(path) {
/// +        if let Some(shape) = crate::record::path_shape::PathShape::of(path).filter(|_| false) {
/// ```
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
    let shapes: [(&str, Shape); 2] = [
        ("circle", |within| Path::circle(within.center(), 52.0)),
        ("oval", Path::oval),
    ];
    let transforms: [(&str, Transform); 4] = [
        ("on the grid", |_| {}),
        ("off the grid", |painter| {
            painter.translate(Offset::new(0.3, 0.6));
        }),
        ("stretched", |painter| painter.scale(1.25, 0.75)),
        ("turned", |painter| {
            painter.translate(Offset::new(60.0, -20.0));
            painter.rotate(0.2);
        }),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SIZE);
    for (name, shape) in shapes {
        for (place, transform) in transforms {
            let mut clipped = |contour: bool, clip: Clip| {
                stage
                    .frame(|painter| {
                        // Black on black: it counts, and shows nowhere.
                        painter.draw_rect(
                            Rect::from_ltrb(0.0, 0.0, 4.0, 4.0),
                            &Paint::fill(Color::BLACK),
                        );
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
            for frame in [&soft, &hard] {
                assert_eq!(frame.work.clip_masks, 0, "{what}: {:?}", frame.work);
                assert_eq!(frame.clip_work, 0, "{what}: no work");
                assert_eq!(
                    frame.early_z_passes,
                    usize::from(place != "turned"),
                    "{what}: the pass"
                );
            }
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
            }
            assert!(
                covered > 5000 && left > 5000,
                "{what}: the clips cover a part of the target and leave a part: \
                 {covered} covered, {left} left"
            );
        }
    }
}

/// Filled `Path::rectangle` and `Path::from_rrect` with linear, radial,
/// sweep, solid, or sRGB-blended gradient shaders dispatch through
/// `draw_rect` / `draw_rrect`'s analytic `ShaderGeometry::RoundedBox` path
/// without invoking lyon.
#[test]
fn gradient_rect_and_rrect_paths_use_analytic_shader_route() {
    use flui_foundation::geometry::Offset;
    use flui_painting::paint::{Shader, TileMode};
    use flui_painting::styling::{ColorRamp, GradientColorSpace};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, (256, 256));
    let colors = [Color::RED, Color::BLUE];
    let linear = Shader::linear_gradient(
        Offset::new(0.0, 0.0),
        Offset::new(100.0, 100.0),
        colors,
        TileMode::Clamp,
    );
    let shaders = [
        linear,
        Shader::linear_gradient(
            Offset::new(0.0, 0.0),
            Offset::new(100.0, 100.0),
            ColorRamp::from(colors).in_color_space(GradientColorSpace::Srgb),
            TileMode::Clamp,
        ),
        Shader::radial_gradient(
            Offset::new(50.0, 50.0),
            50.0,
            colors,
            TileMode::Clamp,
            None,
            None,
        ),
        Shader::sweep_gradient(
            Offset::new(50.0, 50.0),
            colors,
            TileMode::Clamp,
            0.0,
            std::f64::consts::TAU,
        ),
        Shader::solid(Color::GREEN),
    ];
    let shapes = [
        Path::rectangle(BOUNDS),
        Path::from_rrect(RRect::from_rect_circular(BOUNDS, 12.0)),
    ];

    painter.begin_frame().expect("the frame begins");
    for shader in &shaders {
        let paint = Paint::fill(Color::WHITE).with_shader(shader.clone());
        for path in &shapes {
            painter.draw_path(path, &paint);
        }
    }
    let lyon_calls = painter.batcher.tessellator.lyon_calls();
    let has_recorded_draws = !painter.current_segment.is_empty();
    painter.finish_frame();

    assert_eq!(
        lyon_calls, 0,
        "gradient-filled rect and rrect paths must take the analytic shader route without lyon"
    );
    assert!(
        has_recorded_draws,
        "gradient draws must be recorded in the analytic segment"
    );
}
