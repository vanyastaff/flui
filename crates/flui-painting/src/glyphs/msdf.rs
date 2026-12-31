//! 3-channel Chlumsky multi-channel signed distance field (`MSDF`) generator.
//!
//! Converts a Y-up `skrifa` glyph outline into an `Rgba8Unorm` bitmap where
//! `R`, `G`, `B` encode edge-coloured signed pseudo-distances and `A` encodes
//! the true Euclidean signed distance, both normalized around `0.5` over
//! `[-px_range / 2, +px_range / 2]`. Sharp contour corners are preserved by
//! assigning distinct two-channel pairs to adjacent smooth edge spans so the
//! fragment shader's `median(r, g, b)` reconstructs the exact wedge apex.

mod cells;
#[cfg(test)]
mod drawn_edge;
mod held;
mod texels;
mod union;

use zeno::{Point, Transform, Vector, Verb};

use super::rasterizer::OutlineBuf;
use super::{FieldFineness, GlyphContent, GlyphImage};

const CHANNEL_R: u8 = 1;
const CHANNEL_G: u8 = 2;
const CHANNEL_B: u8 = 4;
const COLOR_YELLOW: u8 = CHANNEL_R | CHANNEL_G;
const COLOR_CYAN: u8 = CHANNEL_G | CHANNEL_B;
const COLOR_MAGENTA: u8 = CHANNEL_R | CHANNEL_B;
const COLOR_WHITE: u8 = CHANNEL_R | CHANNEL_G | CHANNEL_B;

/// Minimum cross-product sin(angle) (`~17 deg`) that marks a sharp contour corner.
const CORNER_SIN_THRESHOLD: f32 = 0.29;
const MAX_MSDF_AXIS: u32 = 512;
const MAX_MSDF_SEGMENTS: usize = 4_096;

#[derive(Clone, Copy)]
enum RawSegment {
    Line {
        p0: Point,
        p1: Point,
        color: u8,
    },
    Quad {
        p0: Point,
        p1: Point,
        p2: Point,
        color: u8,
    },
    Cubic {
        p0: Point,
        p1: Point,
        p2: Point,
        p3: Point,
        color: u8,
    },
}

impl RawSegment {
    fn start_dir(self) -> Point {
        match self {
            Self::Line { p0, p1, .. } => normalize(p1 - p0),
            Self::Quad { p0, p1, p2, .. } => {
                let d = p1 - p0;
                if d.length() > 1e-5 {
                    normalize(d)
                } else {
                    normalize(p2 - p0)
                }
            }
            Self::Cubic { p0, p1, p2, p3, .. } => {
                let d1 = p1 - p0;
                if d1.length() > 1e-5 {
                    normalize(d1)
                } else {
                    let d2 = p2 - p0;
                    if d2.length() > 1e-5 {
                        normalize(d2)
                    } else {
                        normalize(p3 - p0)
                    }
                }
            }
        }
    }

    fn end_dir(self) -> Point {
        match self {
            Self::Line { p0, p1, .. } => normalize(p1 - p0),
            Self::Quad { p0, p1, p2, .. } => {
                let d = p2 - p1;
                if d.length() > 1e-5 {
                    normalize(d)
                } else {
                    normalize(p2 - p0)
                }
            }
            Self::Cubic { p0, p1, p2, p3, .. } => {
                let d1 = p3 - p2;
                if d1.length() > 1e-5 {
                    normalize(d1)
                } else {
                    let d2 = p3 - p1;
                    if d2.length() > 1e-5 {
                        normalize(d2)
                    } else {
                        normalize(p3 - p0)
                    }
                }
            }
        }
    }

    fn set_color(&mut self, c: u8) {
        match self {
            Self::Line { color, .. } | Self::Quad { color, .. } | Self::Cubic { color, .. } => {
                *color = c;
            }
        }
    }

    fn split_into_three(self) -> [Self; 3] {
        match self {
            Self::Line { p0, p1, color } => {
                let a = lerp_pt(p0, p1, 1.0 / 3.0);
                let b = lerp_pt(p0, p1, 2.0 / 3.0);
                [
                    Self::Line { p0, p1: a, color },
                    Self::Line {
                        p0: a,
                        p1: b,
                        color,
                    },
                    Self::Line { p0: b, p1, color },
                ]
            }
            Self::Quad { p0, p1, p2, color } => {
                let (first, rest) = split_quad(p0, p1, p2, 1.0 / 3.0);
                let (second, third) = split_quad(rest.0, rest.1, rest.2, 0.5);
                [
                    Self::Quad {
                        p0: first.0,
                        p1: first.1,
                        p2: first.2,
                        color,
                    },
                    Self::Quad {
                        p0: second.0,
                        p1: second.1,
                        p2: second.2,
                        color,
                    },
                    Self::Quad {
                        p0: third.0,
                        p1: third.1,
                        p2: third.2,
                        color,
                    },
                ]
            }
            Self::Cubic {
                p0,
                p1,
                p2,
                p3,
                color,
            } => {
                let (first, rest) = split_cubic(p0, p1, p2, p3, 1.0 / 3.0);
                let (second, third) = split_cubic(rest.0, rest.1, rest.2, rest.3, 0.5);
                [
                    Self::Cubic {
                        p0: first.0,
                        p1: first.1,
                        p2: first.2,
                        p3: first.3,
                        color,
                    },
                    Self::Cubic {
                        p0: second.0,
                        p1: second.1,
                        p2: second.2,
                        p3: second.3,
                        color,
                    },
                    Self::Cubic {
                        p0: third.0,
                        p1: third.1,
                        p2: third.2,
                        p3: third.3,
                        color,
                    },
                ]
            }
        }
    }
}

/// Flattened line segment carrying its edge colour and whether `p0` / `p1` sit
/// at contour corners (where tangent pseudo-distance extends past the endpoint).
#[derive(Clone, Copy)]
struct FlatSegment {
    p0: Point,
    p1: Point,
    dir: Point,
    len: f32,
    color: u8,
    extend_start: bool,
    extend_end: bool,
}

impl FlatSegment {
    /// The segment from its end to its start.
    fn reversed(self) -> Self {
        Self {
            p0: self.p1,
            p1: self.p0,
            dir: Point::ZERO - self.dir,
            extend_start: self.extend_end,
            extend_end: self.extend_start,
            ..self
        }
    }
}

/// The field of an outline set at [`GlyphContent::MSDF_CANONICAL_SIZE`], as fine as it takes to draw the
/// outline (ADR-0620): two or four times finer where a stroke of it is too thin for the canonical size.
/// None is finer than `finest`. With a `halo` it is the field of the shape that reaches so many texels past
/// the outline with round corners: a distance to the same outline, so it needs no path of its own and no
/// channels that tell its corners, and no finer field, for no stroke of it is thin. `None` where the
/// outline fits no field.
pub(super) fn generate_msdf(
    outline: &OutlineBuf,
    finest: FieldFineness,
    halo: f32,
) -> Option<GlyphImage> {
    let px_range = GlyphContent::MSDF_PX_RANGE;
    let mut field = field_of(outline, FieldFineness::Once, px_range, halo)?;
    for fineness in [FieldFineness::Twice, FieldFineness::FourTimes] {
        if field.is_held || fineness.texels() > finest.texels() {
            break;
        }
        let Some(finer) = field_of(outline, fineness, px_range, halo) else {
            break;
        };
        field = finer;
    }
    Some(field.image)
}

/// A field, and whether it draws its outline.
struct Field {
    image: GlyphImage,
    is_held: bool,
}

impl Field {
    /// The field of an outline without ink.
    fn empty(left: i32, top: i32, fineness: FieldFineness) -> Option<Self> {
        let content = GlyphContent::Msdf(fineness);
        let image = GlyphImage::try_new(left, top, 0, 0, content, Vec::new()).ok()?;
        Some(Self {
            image,
            is_held: true,
        })
    }
}

/// The field of `outline`, or of its `halo`, whose range is `px_range` texels of the canonical size.
fn field_of(
    outline: &OutlineBuf,
    fineness: FieldFineness,
    px_range: f32,
    halo: f32,
) -> Option<Field> {
    let finer = fineness.texels() as f32;
    let (px_range, halo) = (px_range * finer, halo * finer);
    let scaled;
    let outline = if fineness == FieldFineness::Once {
        outline
    } else {
        let mut larger = OutlineBuf {
            points: outline.points.clone(),
            verbs: outline.verbs.clone(),
        };
        larger.transform(&Transform::scale(finer, finer));
        scaled = larger;
        &scaled
    };
    if outline.is_empty() {
        return Field::empty(0, 0, fineness);
    }

    let mut contours = parse_contours(outline);
    if contours.is_empty() {
        return Field::empty(0, 0, fineness);
    }

    contours.iter_mut().for_each(color_contour);
    let mut segments = Vec::new();
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    // An outline with more curves than fine chords are allowed for is drawn
    // from coarse ones.
    let fits = [CHORD_ERROR, COARSE_CHORD_ERROR]
        .into_iter()
        .any(|chord_error| {
            segments.clear();
            contours.iter().all(|contour| {
                flatten_colored_contour(
                    contour,
                    chord_error,
                    &mut segments,
                    &mut min_x,
                    &mut min_y,
                    &mut max_x,
                    &mut max_y,
                )
            })
        });
    if !fits {
        return None;
    }

    if segments.is_empty() || !min_x.is_finite() || !max_x.is_finite() {
        return Field::empty(0, 0, fineness);
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "px_range is about 4 and a halo at most a third of an em"
    )]
    let pad = ((px_range.ceil() + halo.ceil()) as i32).max(2);
    let min_x_f = f64::from(min_x).floor();
    let min_y_f = f64::from(min_y).floor();
    let max_x_f = f64::from(max_x).ceil();
    let max_y_f = f64::from(max_y).ceil();
    if !(min_x_f.is_finite() && min_y_f.is_finite() && max_x_f.is_finite() && max_y_f.is_finite()) {
        return None;
    }
    let lo_limit = f64::from(i32::MIN + pad);
    let hi_limit = f64::from(i32::MAX - pad);
    if min_x_f < lo_limit || min_y_f < lo_limit || max_x_f > hi_limit || max_y_f > hi_limit {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "f64 bounds checked against exact i32::MIN + pad ..= i32::MAX - pad above"
    )]
    let left = (min_x_f as i32) - pad;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "f64 bounds checked against exact i32::MIN + pad ..= i32::MAX - pad above"
    )]
    let bottom = (min_y_f as i32) - pad;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "f64 bounds checked against exact i32::MIN + pad ..= i32::MAX - pad above"
    )]
    let right = (max_x_f as i32) + pad;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "f64 bounds checked against exact i32::MIN + pad ..= i32::MAX - pad above"
    )]
    let top = (max_y_f as i32) + pad;

    let width = u32::try_from(right.saturating_sub(left)).ok()?;
    let height = u32::try_from(top.saturating_sub(bottom)).ok()?;
    if width == 0 || height == 0 {
        return Field::empty(left, top, fineness);
    }
    if width > MAX_MSDF_AXIS || height > MAX_MSDF_AXIS {
        return None;
    }

    let field = texels::FieldBox {
        left,
        top,
        width: width as usize,
        height: height as usize,
        inv_range: 1.0 / px_range.max(1.0),
        halo,
    };
    let edge = union::outline_of(&segments);
    let data = texels::field_texels(&segments, &edge, &field);
    let is_held = halo > 0.0 || held::is_held(&edge, data.as_chunks::<4>().0, &field, finer);
    let content = GlyphContent::Msdf(fineness);
    let image = GlyphImage::try_new(left, top, width, height, content, data).ok()?;
    Some(Field { image, is_held })
}

/// The coverage of the shape that reaches `halo` pixels past `outline`, which is moved by `offset`
/// first, with round corners. A pixel is as full as its middle is far within: the shape has no
/// corner for that to be wrong at. As a stroke of the outline it would have holes, in a counter
/// smaller than the halo. `None` where it is larger than a field may be.
pub(super) fn halo_mask(outline: &mut OutlineBuf, halo: f32, offset: Vector) -> Option<GlyphImage> {
    for point in &mut outline.points {
        *point = Point::new(point.x + offset.x, point.y + offset.y);
    }
    let field = field_of(outline, FieldFineness::Once, 1.0, halo)?.image;
    let coverage = field
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|[.., plain]| *plain);
    GlyphImage::try_new(
        field.left(),
        field.top(),
        field.width(),
        field.height(),
        GlyphContent::Mask,
        coverage.collect(),
    )
    .ok()
}

fn parse_contours(outline: &OutlineBuf) -> Vec<Vec<RawSegment>> {
    let mut contours = Vec::new();
    let mut current = Vec::new();
    let mut pos = 0usize;
    let mut start = Point::ZERO;
    let mut cur = Point::ZERO;

    for verb in &outline.verbs {
        match *verb {
            Verb::MoveTo => {
                if !current.is_empty() {
                    contours.push(std::mem::take(&mut current));
                }
                start = outline.points[pos];
                cur = start;
                pos += 1;
            }
            Verb::LineTo => {
                let next = outline.points[pos];
                pos += 1;
                if (next - cur).length() > 1e-5 {
                    current.push(RawSegment::Line {
                        p0: cur,
                        p1: next,
                        color: COLOR_WHITE,
                    });
                    cur = next;
                }
            }
            Verb::QuadTo => {
                let c = outline.points[pos];
                let next = outline.points[pos + 1];
                pos += 2;
                if (next - cur).length() > 1e-5 || (c - cur).length() > 1e-5 {
                    current.push(RawSegment::Quad {
                        p0: cur,
                        p1: c,
                        p2: next,
                        color: COLOR_WHITE,
                    });
                    cur = next;
                }
            }
            Verb::CurveTo => {
                let c0 = outline.points[pos];
                let c1 = outline.points[pos + 1];
                let next = outline.points[pos + 2];
                pos += 3;
                if (next - cur).length() > 1e-5
                    || (c0 - cur).length() > 1e-5
                    || (c1 - cur).length() > 1e-5
                {
                    current.push(RawSegment::Cubic {
                        p0: cur,
                        p1: c0,
                        p2: c1,
                        p3: next,
                        color: COLOR_WHITE,
                    });
                    cur = next;
                }
            }
            Verb::Close => {
                if (start - cur).length() > 1e-5 {
                    current.push(RawSegment::Line {
                        p0: cur,
                        p1: start,
                        color: COLOR_WHITE,
                    });
                }
                cur = start;
                if !current.is_empty() {
                    contours.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if !current.is_empty() {
        if (start - cur).length() > 1e-5 {
            current.push(RawSegment::Line {
                p0: cur,
                p1: start,
                color: COLOR_WHITE,
            });
        }
        contours.push(current);
    }
    contours
}

fn is_corner(dir_in: Point, dir_out: Point) -> bool {
    let dot = dir_in.x * dir_out.x + dir_in.y * dir_out.y;
    let cross = dir_in.x * dir_out.y - dir_in.y * dir_out.x;
    dot <= 0.0 || cross.abs() >= CORNER_SIN_THRESHOLD
}

fn switch_color(current: u8, banned: u8) -> u8 {
    for candidate in [COLOR_CYAN, COLOR_MAGENTA, COLOR_YELLOW] {
        if candidate != current && candidate != banned {
            return candidate;
        }
    }
    COLOR_CYAN
}

fn color_contour(edges: &mut Vec<RawSegment>) {
    let n = edges.len();
    if n == 0 {
        return;
    }
    let mut corners = Vec::new();
    for i in 0..n {
        let prev = edges[(i + n - 1) % n].end_dir();
        let cur = edges[i].start_dir();
        if is_corner(prev, cur) {
            corners.push(i);
        }
    }

    if corners.is_empty() {
        for edge in edges.iter_mut() {
            edge.set_color(COLOR_WHITE);
        }
        return;
    }

    if corners.len() == 1 {
        let c0 = corners[0];
        let mut rotated = Vec::with_capacity(n + 2);
        if n == 1 {
            let parts = edges[0].split_into_three();
            rotated.extend_from_slice(&parts);
            rotated[0].set_color(COLOR_MAGENTA);
            rotated[1].set_color(COLOR_WHITE);
            rotated[2].set_color(COLOR_YELLOW);
        } else {
            for k in 0..n {
                rotated.push(edges[(c0 + k) % n]);
            }
            let total = rotated.len();
            for (idx, edge) in rotated.iter_mut().enumerate() {
                let third = (idx * 3) / total;
                edge.set_color(match third {
                    0 => COLOR_MAGENTA,
                    1 => COLOR_WHITE,
                    _ => COLOR_YELLOW,
                });
            }
        }
        *edges = rotated;
        return;
    }

    let m = corners.len();
    let mut span_colors = vec![COLOR_CYAN; m];
    span_colors[0] = COLOR_MAGENTA;
    let mut prev_color = COLOR_MAGENTA;
    for (span_idx, slot) in span_colors.iter_mut().enumerate().skip(1) {
        let banned = if span_idx + 1 == m { COLOR_MAGENTA } else { 0 };
        let next = switch_color(prev_color, banned);
        *slot = next;
        prev_color = next;
    }

    for span_idx in 0..m {
        let start = corners[span_idx];
        let end = corners[(span_idx + 1) % m];
        let color = span_colors[span_idx];
        let mut i = start;
        loop {
            edges[i].set_color(color);
            i = (i + 1) % n;
            if i == end {
                break;
            }
        }
    }
}

struct FlatContourSink<'a> {
    out: &'a mut Vec<FlatSegment>,
    min_x: &'a mut f32,
    min_y: &'a mut f32,
    max_x: &'a mut f32,
    max_y: &'a mut f32,
    overflowed: bool,
}

impl FlatContourSink<'_> {
    fn push_seg(
        &mut self,
        p0: Point,
        p1: Point,
        color: u8,
        extend_start: bool,
        extend_end: bool,
        min_len: f32,
    ) -> bool {
        if self.out.len() >= MAX_MSDF_SEGMENTS {
            self.overflowed = true;
            return false;
        }
        let d = p1 - p0;
        let len = d.length();
        if !len.is_finite() || len <= min_len {
            return false;
        }
        let seg_min_x = p0.x.min(p1.x);
        let seg_max_x = p0.x.max(p1.x);
        let seg_min_y = p0.y.min(p1.y);
        let seg_max_y = p0.y.max(p1.y);
        *self.min_x = self.min_x.min(seg_min_x);
        *self.min_y = self.min_y.min(seg_min_y);
        *self.max_x = self.max_x.max(seg_max_x);
        *self.max_y = self.max_y.max(seg_max_y);
        self.out.push(FlatSegment {
            p0,
            p1,
            dir: Point::new(d.x / len, d.y / len),
            len,
            color,
            extend_start,
            extend_end,
        });
        true
    }
}

fn flatten_colored_contour(
    contour: &[RawSegment],
    chord_error: f32,
    out: &mut Vec<FlatSegment>,
    min_x: &mut f32,
    min_y: &mut f32,
    max_x: &mut f32,
    max_y: &mut f32,
) -> bool {
    let n = contour.len();
    if n == 0 {
        return true;
    }
    let mut sink = FlatContourSink {
        out,
        min_x,
        min_y,
        max_x,
        max_y,
        overflowed: false,
    };
    let color_of = |e: RawSegment| match e {
        RawSegment::Line { color, .. }
        | RawSegment::Quad { color, .. }
        | RawSegment::Cubic { color, .. } => color,
    };

    for i in 0..n {
        let prev_color = color_of(contour[(i + n - 1) % n]);
        let next_color = color_of(contour[(i + 1) % n]);
        let cur = contour[i];
        let cur_color = color_of(cur);
        let start_is_corner = prev_color != cur_color;
        let end_is_corner = next_color != cur_color;

        match cur {
            RawSegment::Line { p0, p1, color } => {
                let _ = sink.push_seg(p0, p1, color, start_is_corner, end_is_corner, 1e-5);
            }
            RawSegment::Quad { p0, p1, p2, color } => {
                let steps = curve_steps_quad(p0, p1, p2, chord_error);
                let mut prev = p0;
                let mut first_pending = start_is_corner;
                for s in 1..=steps {
                    let t = (s as f32) / (steps as f32);
                    let next = eval_quad(p0, p1, p2, t);
                    let min_len = if s == steps { 1e-7 } else { 1e-5 };
                    if sink.push_seg(
                        prev,
                        next,
                        color,
                        first_pending,
                        s == steps && end_is_corner,
                        min_len,
                    ) {
                        prev = next;
                        first_pending = false;
                    }
                }
            }
            RawSegment::Cubic {
                p0,
                p1,
                p2,
                p3,
                color,
            } => {
                let steps = curve_steps_cubic(p0, p1, p2, p3, chord_error);
                let mut prev = p0;
                let mut first_pending = start_is_corner;
                for s in 1..=steps {
                    let t = (s as f32) / (steps as f32);
                    let next = eval_cubic(p0, p1, p2, p3, t);
                    let min_len = if s == steps { 1e-7 } else { 1e-5 };
                    if sink.push_seg(
                        prev,
                        next,
                        color,
                        first_pending,
                        s == steps && end_is_corner,
                        min_len,
                    ) {
                        prev = next;
                        first_pending = false;
                    }
                }
            }
        }
        if sink.overflowed {
            return false;
        }
    }
    !sink.overflowed
}

#[inline]
fn normalize(v: Point) -> Point {
    let l = v.length();
    if l > 1e-6 {
        Point::new(v.x / l, v.y / l)
    } else {
        Point::ZERO
    }
}

#[inline]
fn lerp_pt(a: Point, b: Point, t: f32) -> Point {
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

#[inline]
fn eval_quad(p0: Point, p1: Point, p2: Point, t: f32) -> Point {
    let u = 1.0 - t;
    Point::new(
        u * u * p0.x + 2.0 * u * t * p1.x + t * t * p2.x,
        u * u * p0.y + 2.0 * u * t * p1.y + t * t * p2.y,
    )
}

#[inline]
fn eval_cubic(p0: Point, p1: Point, p2: Point, p3: Point, t: f32) -> Point {
    let u = 1.0 - t;
    let uu = u * u;
    let tt = t * t;
    Point::new(
        uu * u * p0.x + 3.0 * uu * t * p1.x + 3.0 * u * tt * p2.x + tt * t * p3.x,
        uu * u * p0.y + 3.0 * uu * t * p1.y + 3.0 * u * tt * p2.y + tt * t * p3.y,
    )
}

fn split_quad(
    p0: Point,
    p1: Point,
    p2: Point,
    t: f32,
) -> ((Point, Point, Point), (Point, Point, Point)) {
    let q0 = lerp_pt(p0, p1, t);
    let q1 = lerp_pt(p1, p2, t);
    let r = lerp_pt(q0, q1, t);
    ((p0, q0, r), (r, q1, p2))
}

type CubicHalf = (Point, Point, Point, Point);

fn split_cubic(p0: Point, p1: Point, p2: Point, p3: Point, t: f32) -> (CubicHalf, CubicHalf) {
    let q0 = lerp_pt(p0, p1, t);
    let q1 = lerp_pt(p1, p2, t);
    let q2 = lerp_pt(p2, p3, t);
    let r0 = lerp_pt(q0, q1, t);
    let r1 = lerp_pt(q1, q2, t);
    let s = lerp_pt(r0, r1, t);
    ((p0, q0, r0, s), (s, r1, q2, p3))
}

/// How far, in texels, a chord may lie from its curve: what a byte of a field
/// four texels wide tells apart. A field is drawn many times its size, and
/// longer chords show as a wave on the outline.
const CHORD_ERROR: f32 = 0.015;

/// [`CHORD_ERROR`] for an outline whose fine chords pass [`MAX_MSDF_SEGMENTS`].
const COARSE_CHORD_ERROR: f32 = 0.05;

fn curve_steps_quad(p0: Point, p1: Point, p2: Point, chord_error: f32) -> usize {
    let dev = ((p0.x - 2.0 * p1.x + p2.x).hypot(p0.y - 2.0 * p1.y + p2.y)) * 0.25;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive subdivision count"
    )]
    let steps = (dev / chord_error).sqrt().ceil() as usize;
    steps.clamp(2, 48)
}

fn curve_steps_cubic(p0: Point, p1: Point, p2: Point, p3: Point, chord_error: f32) -> usize {
    let d1 = (p0.x - 2.0 * p1.x + p2.x).hypot(p0.y - 2.0 * p1.y + p2.y);
    let d2 = (p1.x - 2.0 * p2.x + p3.x).hypot(p1.y - 2.0 * p2.y + p3.y);
    let dev = d1.max(d2) * 0.75;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive subdivision count"
    )]
    let steps = (dev / chord_error).sqrt().ceil() as usize;
    steps.clamp(3, 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn median3(a: u8, b: u8, c: u8) -> u8 {
        a.max(b).min(a.min(b).max(c))
    }

    #[test]
    fn sharp_right_angle_corner_preserves_distinct_edge_channels_over_true_sdf() {
        // Y-up square `[0.5, 16.5] x [0.5, 16.5]` so texel centres `(x + 0.5, y + 0.5)`
        // align cleanly with the corner apex `(16.5, 16.5)` and exterior diagonal `(17.5, 17.5)`.
        let outline = OutlineBuf {
            points: vec![
                Point::new(0.5, 0.5),
                Point::new(16.5, 0.5),
                Point::new(16.5, 16.5),
                Point::new(0.5, 16.5),
            ],
            verbs: vec![
                Verb::MoveTo,
                Verb::LineTo,
                Verb::LineTo,
                Verb::LineTo,
                Verb::Close,
            ],
        };

        let img = generate_msdf(&outline, FieldFineness::FourTimes, 0.0)
            .expect("MSDF generates for square outline");
        assert_eq!(img.content(), GlyphContent::Msdf(FieldFineness::Once));

        // 1. Diagonal `(17.5, 17.5)` (`(1, 1)` outside the `(16.5, 16.5)` right-angle apex):
        //    tangent-extended MSDF `median(r, g, b)` reconstructs `-1.0` (`~64`), whereas
        //    Euclidean SDF `a` rounds the corner to `-sqrt(2) = -1.414` (`~37`).
        let px_x = (17 - img.left()) as u32;
        let px_y = (img.top() - 18) as u32;
        let idx = ((px_y * img.width() + px_x) * 4) as usize;
        let [r, g, b, a] = [
            img.data()[idx],
            img.data()[idx + 1],
            img.data()[idx + 2],
            img.data()[idx + 3],
        ];
        let med = median3(r, g, b);
        assert!(
            med > a + 15 && med.abs_diff(64) <= 3 && a.abs_diff(37) <= 3,
            "MSDF median ({med}) must reconstruct sharp `-1.0` corner over rounded Euclidean SDF ({a})"
        );

        // 2. Asymmetric exterior `(18.5, 17.5)` (`dx = 2, dy = 1` from apex): the two
        //    adjacent edges sit at perpendicular distances `2.0` (`0`) and `1.0` (`64`),
        //    so R, G, B carry distinct per-edge values rather than a single SDF scalar.
        let idx_asym = ((px_y * img.width() + (px_x + 1)) * 4) as usize;
        let [r2, g2, b2] = [
            img.data()[idx_asym],
            img.data()[idx_asym + 1],
            img.data()[idx_asym + 2],
        ];
        assert!(
            !(r2 == g2 && g2 == b2),
            "adjacent sharp-corner edges must carry distinct MSDF channel values off the bisector, got {:?}",
            [r2, g2, b2]
        );
    }

    #[test]
    fn generate_msdf_rejects_out_of_i32_bounds_instead_of_saturating() {
        let huge = 1e12_f32;
        let delta = 1e6_f32;
        let outline = OutlineBuf {
            points: vec![
                Point::new(huge, huge),
                Point::new(huge + delta, huge),
                Point::new(huge + delta, huge + delta),
                Point::new(huge, huge + delta),
            ],
            verbs: vec![
                Verb::MoveTo,
                Verb::LineTo,
                Verb::LineTo,
                Verb::LineTo,
                Verb::Close,
            ],
        };
        assert!(
            generate_msdf(&outline, FieldFineness::FourTimes, 0.0).is_none(),
            "coordinates outside i32 range must return None rather than saturating to i32::MAX"
        );
        // 2^31 (`2_147_483_648.0_f32`) rounds to `i32::MAX` in `f32`, so checking in
        // `f64` is required to reject it cleanly.
        let near_max = 2_147_483_520.0_f32;
        let boundary = 2_147_483_648.0_f32;
        let boundary_outline = OutlineBuf {
            points: vec![
                Point::new(near_max, 0.0),
                Point::new(boundary, 0.0),
                Point::new(boundary, 128.0),
                Point::new(near_max, 128.0),
            ],
            verbs: vec![
                Verb::MoveTo,
                Verb::LineTo,
                Verb::LineTo,
                Verb::LineTo,
                Verb::Close,
            ],
        };
        assert!(
            generate_msdf(&boundary_outline, FieldFineness::FourTimes, 0.0).is_none(),
            "2^31 boundary must return None instead of saturating to i32::MAX"
        );
    }
}
