//! A box is drawn as the ring its edge lies in and the middle inside it, and shows the pixels of
//! one whose every pixel is asked for its edge.

use super::{clip_frames::Stage, *};
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Radius};
use flui_painting::{
    paint::{BlendMode, Clip, Paint, Shader, TileMode},
    styling::Color,
};

const SIDE: u32 = 128;

/// How a box is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Sharp,
    Round,
    /// Four corners of their own, one of them sharp.
    Uneven,
    Squircle,
    /// Corners that are ellipses.
    Oval,
    /// A frame three pixels wide, whose middle nothing covers.
    Frame,
    OvalFrame,
    /// A frame between two boxes, wider at one side.
    Between,
    /// A gradient across the first pixels of the left side, and none past them.
    Linear,
    /// The same out of the top left corner, in a box whose corners are ellipses.
    Radial,
    /// One colour around the middle.
    Sweep,
    /// Corners that fill the shorter sides.
    Pill,
    /// The same under a gradient.
    LinearPill,
}

const FORMS: [Form; 13] = [
    Form::Sharp,
    Form::Round,
    Form::Uneven,
    Form::Squircle,
    Form::Oval,
    Form::Frame,
    Form::OvalFrame,
    Form::Between,
    Form::Linear,
    Form::Radial,
    Form::Sweep,
    Form::Pill,
    Form::LinearPill,
];

fn draw(painter: &mut FramePainter, form: Form, area: Rect<f64>, is_aliased: bool) {
    let mut fill = Paint::fill(Color::rgba(200, 120, 60, 160));
    let mut line = Paint::stroke(Color::rgba(200, 120, 60, 160), 3.0);
    fill.anti_alias = !is_aliased;
    line.anti_alias = !is_aliased;
    let inner = area.inflate(-1.5, -1.5);
    let ramp = [Color::rgba(200, 40, 20, 250), Color::rgba(30, 60, 200, 120)];
    let start = Offset::new(area.left(), area.top());
    let shaded = |shader| fill.clone().with_shader(shader);
    match form {
        Form::Sharp => painter.draw_rect(area, &fill),
        Form::Round => painter.draw_rrect(RRect::from_rect_circular(area, 24.0), &fill),
        Form::Uneven => {
            let [tl, tr, br, bl] = [2.0, 9.0, 0.0, 5.0].map(Radius::circular);
            painter.draw_rrect(RRect::from_rect_and_corners(area, tl, tr, br, bl), &fill);
        }
        Form::Squircle => {
            painter.draw_rsuperellipse(RSuperellipse::from_rect_circular(area, 10.0), &fill);
        }
        Form::Oval => painter.draw_rrect(RRect::from_rect_elliptical(area, 10.0, 5.0), &fill),
        Form::Frame => painter.draw_rrect(RRect::from_rect_circular(inner, 8.0), &line),
        Form::OvalFrame => painter.draw_rrect(RRect::from_rect_elliptical(inner, 8.0, 5.0), &line),
        Form::Pill => painter.draw_rrect(RRect::from_rect_circular(area, 36.0), &fill),
        Form::Linear | Form::LinearPill => {
            let radius = if form == Form::Linear { 9.0 } else { 36.0 };
            let end = Offset::new(area.left() + 12.0, area.top());
            let shader = Shader::linear_gradient(start, end, ramp, TileMode::Clamp);
            painter.draw_rrect(RRect::from_rect_circular(area, radius), &shaded(shader));
        }
        Form::Radial => {
            let shader = Shader::radial_gradient(start, 14.0, ramp, TileMode::Clamp, None, None);
            painter.draw_rrect(
                RRect::from_rect_elliptical(area, 10.0, 5.0),
                &shaded(shader),
            );
        }
        Form::Sweep => {
            let turn = std::f64::consts::TAU;
            let shader = Shader::sweep_gradient(start, [ramp[1]; 2], TileMode::Clamp, 0.0, turn);
            painter.draw_rrect(RRect::from_rect_circular(area, 9.0), &shaded(shader));
        }
        Form::Between => {
            let hole = Rect::from_ltrb(
                area.left() + 5.0,
                area.top() + 2.0,
                area.right() - 2.0,
                area.bottom() - 2.0,
            );
            painter.draw_drrect(
                RRect::from_rect_circular(area, 9.0),
                RRect::from_rect_elliptical(hole, 6.0, 4.0),
                &fill,
            );
        }
    }
}

/// How a box lies on the pixels.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// On the grid, by whole pixels or by a part of one.
    Upright(f64),
    /// On the grid, which makes the box 0.8 of a pixel shorter than its height: the corners of a
    /// pill then reach past each other, over the centres of a row of pixels.
    Shrunk,
    /// Turned, with no pixel's centre on a side of the box ([`turn_off_the_grid`]).
    Turned(f32),
    Skewed,
    /// On the grid, and cut by a scissor through three of its corners.
    Cut,
    /// On the grid, and cut to the first pixels of the arcs at its left.
    Sliver,
    /// Turned, and cut by the scissor of `Cut`.
    TurnedAndCut,
}

/// The turn whose tangent is a fifth.
const FIFTH: f32 = 0.197_395_56;

/// Turns the box, and moves it by parts of a pixel that keep every pixel's centre at least 0.02
/// from its sides at the turns of [`PLACES`]: which side of an aliased edge a centre on it falls on is
/// a tie, and each GPU settles it its own way. Both turns have a rational tangent, so the centres
/// come only so near.
fn turn_off_the_grid(painter: &mut FramePainter, turn: f32) {
    painter.translate(Offset::new(0.2375, 0.25));
    painter.rotate(turn);
}

const PLACES: [Place; 9] = [
    Place::Upright(0.0),
    Place::Upright(0.4),
    Place::Shrunk,
    Place::Turned(FIFTH),
    Place::Turned(std::f32::consts::FRAC_PI_4),
    Place::Skewed,
    Place::Cut,
    Place::Sliver,
    Place::TurnedAndCut,
];

/// Which pass draws a box.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pass {
    /// The one that tests depth, where it takes the box.
    Depth,
    Ordered,
    /// The ordered one, without antialiasing.
    Aliased,
}

fn put(painter: &mut FramePainter, form: Form, place: Place, pass: Pass) {
    // The pass that tests depth draws a segment of four boxes, circles among them; a run
    // under another mode keeps the segment from it.
    let mut mark = Paint::fill(Color::BLACK);
    painter.draw_rect(Rect::from_xywh(6.0, 0.0, 2.0, 2.0), &mark);
    painter.draw_rect(Rect::from_xywh(10.0, 0.0, 2.0, 2.0), &mark);
    if pass != Pass::Depth {
        mark = mark.with_blend_mode(BlendMode::Plus);
    }
    painter.draw_circle(Point::new(2.0, 2.0), 1.5, &mark);

    let scissor = match place {
        Place::Cut | Place::TurnedAndCut => Some(Rect::from_ltrb(30.0, 34.0, 110.0, 120.0)),
        Place::Sliver => Some(Rect::from_ltrb(0.0, 0.0, 27.0, 128.0)),
        _ => None,
    };
    painter.save();
    if let Some(scissor) = scissor {
        painter.clip_rect(scissor, Clip::HardEdge);
    }
    painter.translate(Offset::new(64.0, 64.0));
    match place {
        Place::Upright(off) => painter.translate(Offset::new(off, off)),
        Place::Shrunk => {
            let scale = 35.9 / 36.0;
            painter.transform(&Matrix4::new(
                scale, 0.0, 0.0, 0.0, 0.0, scale, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.5, 0.0, 1.0,
            ));
        }
        Place::Turned(turn) => turn_off_the_grid(painter, turn),
        // Its upright sides are a quarter of a pixel apart for each unit of the box, and no
        // pixel's centre lies on one of its sides, where an aliased edge is a tie.
        Place::Skewed => painter.transform(&Matrix4::new(
            0.8, 0.0, 0.0, 0.0, -1.5, 0.5, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.137, 0.211, 0.0, 1.0,
        )),
        Place::Cut | Place::Sliver => {}
        // No centre is nearer than 0.01 to its sides.
        Place::TurnedAndCut => painter.rotate(FIFTH),
    }
    let area = Rect::from_ltrb(-41.0, -36.0, 41.0, 36.0);
    draw(painter, form, area, pass == Pass::Aliased);
    painter.restore();
}

/// How many pixels of an aliased box may lie so near its contour that its two drawings differ there.
const MOST_TIES: usize = 8;

/// Whether the centre of a pixel lies on the contour of an aliased box, where its colour is there or
/// not: which, is a tie. A corner is moved to a 256th of a pixel and each triangle has its own plane
/// through such corners, so two triangles that meet at the pixel may answer apart, in one drawing
/// of the box too. `smooth` is the channel under antialiasing, which half covers a pixel whose
/// centre is on the contour, and a pixel within a 50th of one by nearly that.
fn is_a_tie(smooth: u8, got: u8, expected: u8) -> bool {
    let colour = got.max(expected);
    (2 * u16::from(smooth)).abs_diff(u16::from(colour)) <= 2 + u16::from(colour) / 25
}

/// A box drawn as its ring and its middle has the pixels of one drawn whole, wherever it lies.
///
/// Red-check: begin the middle on the contour in place of 1.5 pixels inside it, draw the middle
/// of a frame, keep the octagon of a box its scissor cuts, or let `fittedCuts` answer `cuts`.
///
/// ```diff
/// src/shaders/include/box_parts.wgsl
/// -    let inset = width + fringe;
/// +    let inset = width;
/// ```
///
/// ```diff
/// src/shaders/include/box_parts.wgsl
/// -        out.uv = select(within, size * 0.5, is_middle && is_band) * unit;
/// +        out.uv = within * unit;
/// ```
///
/// ```diff
/// src/shaders/rect_rounded_z.wgsl
/// -    if !texelScissorHolds(instance.bounds, instance.scissor, viewport.root_origin) {
/// -        middle = squareMiddle(vec4<f32>(width), radii, radii, BOX_FRINGE);
/// -    }
/// ```
///
/// ```diff
/// src/shaders/include/box_parts.wgsl
/// -    return cuts * min(1.0, 0.999 * min(min(fit.x, fit.y), min(fit.z, fit.w)));
/// +    return cuts;
/// ```
#[test]
fn a_box_in_two_parts_has_the_pixels_of_one_drawn_whole() {
    let mut stage = Stage::new((SIDE, SIDE));
    let mut in_depth = Vec::new();
    for form in FORMS {
        for place in PLACES {
            for pass in [Pass::Depth, Pass::Ordered, Pass::Aliased] {
                let mut pixels = |is_whole| {
                    let rendered = stage.boxes(is_whole, |painter| put(painter, form, place, pass));
                    if rendered.early_z_passes > 0 && !is_whole {
                        in_depth.push(form);
                    }
                    rendered.pixels
                };
                let (whole, divided) = (pixels(true), pixels(false));
                let smooth = (pass == Pass::Aliased).then(|| {
                    let draw = |painter: &mut _| put(painter, form, place, Pass::Ordered);
                    stage.boxes(true, draw).pixels
                });
                let mut ties = std::collections::BTreeSet::new();
                let painted = whole
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| pixel[2] > 0)
                    .count();
                assert!(
                    painted > 80,
                    "{form:?} {place:?} {pass:?}: {painted} pixels"
                );
                for (at, (got, expected)) in divided.iter().zip(&whole).enumerate() {
                    if got.abs_diff(*expected) <= 1 {
                        continue;
                    }
                    let (x, y) = (at / 4 % SIDE as usize, at / 4 / SIDE as usize);
                    let is_tie = (smooth.as_ref())
                        .is_some_and(|smooth| is_a_tie(smooth[at], *got, *expected));
                    ties.extend(is_tie.then_some(at / 4));
                    assert!(
                        is_tie && ties.len() <= MOST_TIES,
                        "{form:?} {place:?} {pass:?}, channel {} of ({x}, {y}): {got} for {expected}",
                        at % 4
                    );
                }
            }
        }
    }
    // The pass that tests depth takes a gradient in any place, and these boxes on the grid.
    let [upright, any] = [5, PLACES.len()];
    let expected = [
        (Form::Sharp, upright),
        (Form::Round, upright),
        (Form::Uneven, upright),
        (Form::Frame, upright),
        (Form::Linear, any),
        (Form::Pill, upright),
        (Form::LinearPill, any),
    ];
    let expected: Vec<_> = expected
        .into_iter()
        .flat_map(|(form, places)| std::iter::repeat_n(form, places))
        .collect();
    assert_eq!(in_depth, expected);
}
