//! GPU readback of fills, strokes and `draw_drrect` rings of rounded boxes
//! whose corners are ellipses, which one `EllipticalRectInstance` draws
//! (ADR-0427 §1), and of the same corners through the clip
//! (`include/clip.wgsl`) and a gradient fill, against the contour computed
//! here in `f64`: every pixel of the target at four pixel phases, upright on
//! the device grid, upright under a non-uniform grid scale, turned, and turned
//! under a non-uniform scale, with four independent corners, one of them
//! square.
//!
//! The oracle is the exact shape: a stroke is every point within half its
//! width of the contour, measured by the Euclidean distance to the four sides
//! and the four quarter ellipses; a ring is the outer box less the inner one.
//! It covers each pixel by 16 x 16 samples, and a hard-edged draw by its
//! centre. On the grid it fits the edges as `GpuStateStack::fit_ring` and
//! `fit_edges` do (ADR-0425 §4).

use std::{fmt::Write as _, sync::Arc};

use flui_foundation::geometry::{Offset, RRect, Radius, Rect};
use flui_painting::{
    paint::{BlendMode, Clip, Paint, Shader, StrokeJoin, TileMode},
    styling::{Color, ColorRamp},
};
use glam::{DAffine2, DVec2, dvec2};

use crate::painter::FramePainter;

const SIDE: u32 = 160;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Samples of the oracle across each axis of a pixel.
const ORACLE_GRID: u32 = 16;
/// Levels of 255 a pixel may differ from the oracle. The shader's edge is a
/// smoothstep one device pixel wide across the distance, the oracle's a box
/// filter: on a straight edge the two differ by up to 25 levels, and the 256
/// samples quantize the oracle by 1 more. A pixel that holds a bend of the
/// edge sharper than itself (the tip of a narrow arc, the crease of a
/// stroke's inner edge past a corner narrower than half its width) differs
/// by up to 37, measured. An edge moved by a tenth of a device pixel moves
/// an upright edge's pixels by 25 levels more; half a pixel, the bar of the
/// elliptical corner, is 128.
const TOLERANCE: u8 = 40;
/// Levels a pixel within `SHARP_REACH` device pixels of a sharp corner's
/// vertex may differ from the oracle. One distance carries the nearer edge
/// only, so a pixel centred on a convex vertex covers half of itself where
/// the corner's area is a quarter, 64 levels, beside the smoothstep's 25:
/// 79 measured.
const SHARP_TOLERANCE: u8 = 96;
const SHARP_REACH: f64 = 1.5;
/// The radius of curvature, in local units, below which the end of an arc's
/// long axis counts as a sharp corner's vertex (`RoundedBox::tight_ends`).
const TIGHT_BEND: f64 = 0.5;
/// How far from the ink's edge, in device pixels, a hard-edged draw is held
/// to the oracle's verdict at the pixel's centre: nearer, the shader's `f32`
/// field may fall on either side.
const HARD_EDGE_MARGIN: f64 = 0.15;

/// A corner's horizontal and vertical semi-axes; zero is a square corner.
#[derive(Clone, Copy, Debug)]
struct Corner {
    rx: f64,
    ry: f64,
}

const fn corner(rx: f64, ry: f64) -> Corner {
    Corner { rx, ry }
}

/// A box `[left, top, right, bottom]` whose corners `[tl, tr, br, bl]` are
/// quarter ellipses, in local units.
#[derive(Clone, Copy, Debug)]
struct RoundedBox {
    edges: [f64; 4],
    corners: [Corner; 4],
}

/// The parameter steps over which a quarter arc's distance is scanned for
/// local minima before each is bisected.
const ARC_SCAN: u32 = 96;

impl RoundedBox {
    fn rrect(&self) -> RRect {
        let [left, top, right, bottom] = self.edges;
        let radius = |corner: Corner| Radius::new(corner.rx, corner.ry);
        RRect::from_rect_and_corners(
            Rect::from_ltrb(left, top, right, bottom),
            radius(self.corners[0]),
            radius(self.corners[1]),
            radius(self.corners[2]),
            radius(self.corners[3]),
        )
    }

    /// The box with each side moved in by `insets` `[left, top, right,
    /// bottom]`, its corners `corners`.
    fn inset(&self, insets: [f64; 4], corners: [Corner; 4]) -> Self {
        let [left, top, right, bottom] = self.edges;
        Self {
            edges: [
                left + insets[0],
                top + insets[1],
                right - insets[2],
                bottom - insets[3],
            ],
            corners,
        }
    }

    /// The box with each edge `[left, top, right, bottom]` replaced.
    fn with_edges(&self, edges: [f64; 4]) -> Self {
        Self { edges, ..*self }
    }

    /// The corners `[tl, tr, br, bl]`, one zero on either axis square, as
    /// the engine takes it.
    fn corners(&self) -> [Corner; 4] {
        self.corners.map(|arc| {
            if arc.rx > 0.0 && arc.ry > 0.0 {
                arc
            } else {
                corner(0.0, 0.0)
            }
        })
    }

    /// The vertices of the square corners.
    fn square_vertices(&self) -> impl Iterator<Item = DVec2> {
        self.arcs()
            .into_iter()
            .filter(|(_, _, arc)| arc.rx == 0.0)
            .map(|(centre, _, _)| centre)
    }

    /// The points where an arc bends sharper than `TIGHT_BEND`: the end of a
    /// narrow ellipse's long axis, which one distance draws as it draws a
    /// square corner's vertex, each with its corner's outward signs.
    fn tight_ends(&self) -> impl Iterator<Item = (DVec2, DVec2)> {
        self.arcs()
            .into_iter()
            .filter(|(_, _, arc)| {
                arc.rx > 0.0 && arc.rx.min(arc.ry).powi(2) / arc.rx.max(arc.ry) < TIGHT_BEND
            })
            .map(|(centre, sign, arc)| {
                let along = if arc.rx > arc.ry {
                    dvec2(arc.rx, 0.0)
                } else {
                    dvec2(0.0, arc.ry)
                };
                (centre + sign * along, sign)
            })
    }

    /// Each corner: its ellipse's centre, its outward signs and its semi-axes.
    fn arcs(&self) -> [(DVec2, DVec2, Corner); 4] {
        let [left, top, right, bottom] = self.edges;
        let [tl, tr, br, bl] = self.corners();
        [
            (dvec2(left + tl.rx, top + tl.ry), dvec2(-1.0, -1.0), tl),
            (dvec2(right - tr.rx, top + tr.ry), dvec2(1.0, -1.0), tr),
            (dvec2(right - br.rx, bottom - br.ry), dvec2(1.0, 1.0), br),
            (dvec2(left + bl.rx, bottom - bl.ry), dvec2(-1.0, 1.0), bl),
        ]
    }

    fn contains(&self, p: DVec2) -> bool {
        let [left, top, right, bottom] = self.edges;
        if !(left..=right).contains(&p.x) || !(top..=bottom).contains(&p.y) {
            return false;
        }
        self.arcs().into_iter().all(|(centre, sign, arc)| {
            let q = (p - centre) * sign;
            if arc.rx <= 0.0 || arc.ry <= 0.0 || q.x <= 0.0 || q.y <= 0.0 {
                return true;
            }
            (q.x / arc.rx).powi(2) + (q.y / arc.ry).powi(2) <= 1.0
        })
    }

    /// The Euclidean distance from `p` to the contour.
    fn contour_distance(&self, p: DVec2) -> f64 {
        let [left, top, right, bottom] = self.edges;
        let [tl, tr, br, bl] = self.corners();
        let sides = [
            (dvec2(left + tl.rx, top), dvec2(right - tr.rx, top)),
            (dvec2(right, top + tr.ry), dvec2(right, bottom - br.ry)),
            (dvec2(right - br.rx, bottom), dvec2(left + bl.rx, bottom)),
            (dvec2(left, bottom - bl.ry), dvec2(left, top + tl.ry)),
        ];
        let mut nearest = sides
            .into_iter()
            .map(|(from, to)| segment_distance(p, from, to))
            .fold(f64::INFINITY, f64::min);
        for (centre, sign, arc) in self.arcs() {
            if arc.rx <= 0.0 || arc.ry <= 0.0 {
                continue;
            }
            // The arc lies in its radius box: no point of it is nearer than
            // the box.
            let q = (p - centre) * sign;
            let outside_box = dvec2(
                (-q.x).max(q.x - arc.rx).max(0.0),
                (-q.y).max(q.y - arc.ry).max(0.0),
            );
            if outside_box.length() >= nearest {
                continue;
            }
            let arc_distance = if q.x >= 0.0 && q.y >= 0.0 {
                ellipse_distance(q, arc)
            } else {
                quarter_arc_distance(q, arc)
            };
            nearest = nearest.min(arc_distance);
        }
        nearest
    }
}

/// The distance from `q >= 0` to the ellipse with semi-axes `arc`, whose
/// nearest point to `q` lies in the same quadrant: Eberly's bisection on the
/// root of the nearest point's equation ("Distance from a Point to an
/// Ellipse, an Ellipsoid, or a Hyperellipsoid", Geometric Tools, 2013).
fn ellipse_distance(q: DVec2, arc: Corner) -> f64 {
    let (major, minor, y0, y1) = if arc.rx >= arc.ry {
        (arc.rx, arc.ry, q.x, q.y)
    } else {
        (arc.ry, arc.rx, q.y, q.x)
    };
    if y1 > 0.0 {
        if y0 == 0.0 {
            return (y1 - minor).abs();
        }
        let (z0, z1) = (y0 / major, y1 / minor);
        let g = z0 * z0 + z1 * z1 - 1.0;
        if g == 0.0 {
            return 0.0;
        }
        let ratio = (major / minor).powi(2);
        let scaled = ratio * z0;
        let (mut low, mut high) = (z1 - 1.0, if g < 0.0 { 0.0 } else { scaled.hypot(z1) - 1.0 });
        let mut s = low;
        for _ in 0..1100 {
            s = f64::midpoint(low, high);
            if s == low || s == high {
                break;
            }
            let value = (scaled / (s + ratio)).powi(2) + (z1 / (s + 1.0)).powi(2) - 1.0;
            if value > 0.0 {
                low = s;
            } else if value < 0.0 {
                high = s;
            } else {
                break;
            }
        }
        let (x0, x1) = (ratio * y0 / (s + ratio), y1 / (s + 1.0));
        return (x0 - y0).hypot(x1 - y1);
    }
    let along = major * y0;
    let spread = major * major - minor * minor;
    if along < spread {
        let x = along / spread;
        (major * x - y0).hypot(minor * (1.0 - x * x).sqrt())
    } else {
        (y0 - major).abs()
    }
}

fn segment_distance(p: DVec2, from: DVec2, to: DVec2) -> f64 {
    let along = to - from;
    let length_squared = along.length_squared();
    if length_squared == 0.0 {
        return p.distance(from);
    }
    let t = ((p - from).dot(along) / length_squared).clamp(0.0, 1.0);
    p.distance(from + along * t)
}

/// The distance from `q` to the arc `(rx cos t, ry sin t)`, `t` in
/// `[0, pi/2]`: the least over its ends and over every local minimum of the
/// squared distance, each found by bisecting the sign change of its
/// derivative.
fn quarter_arc_distance(q: DVec2, arc: Corner) -> f64 {
    let (a, b) = (arc.rx, arc.ry);
    let squared = |t: f64| (dvec2(a * t.cos(), b * t.sin()) - q).length_squared();
    // Half the derivative of `squared`.
    let slope = |t: f64| {
        let (sin, cos) = t.sin_cos();
        (b * b - a * a) * sin * cos + a * q.x * sin - b * q.y * cos
    };
    let end = std::f64::consts::FRAC_PI_2;
    let mut least = squared(0.0).min(squared(end));
    let step = end / f64::from(ARC_SCAN);
    for index in 0..ARC_SCAN {
        let (mut low, mut high) = (step * f64::from(index), step * f64::from(index + 1));
        if !(slope(low) < 0.0 && slope(high) >= 0.0) {
            continue;
        }
        for _ in 0..60 {
            let middle = f64::midpoint(low, high);
            if slope(middle) < 0.0 {
                low = middle;
            } else {
                high = middle;
            }
        }
        least = least.min(squared(f64::midpoint(low, high)));
    }
    least.sqrt()
}

/// What one draw paints of a rounded box.
#[derive(Clone, Copy, Debug)]
enum Ink {
    /// The box.
    Fill { shape: RoundedBox },
    /// Every point within half `width` of the contour.
    Stroke { shape: RoundedBox, width: f64 },
    /// The stroke of `width` of a box whose square corners a miter join draws to
    /// their vertices and whose others are circular: the box moved out by half
    /// the width less the box moved in by as much.
    Mitred { shape: RoundedBox, width: f64 },
    /// `outer` less `inner`.
    Ring {
        outer: RoundedBox,
        inner: RoundedBox,
    },
}

/// How a case paints its ink.
#[derive(Clone, Copy, Debug)]
enum Brush {
    /// Opaque white, a stroke's corners meeting at `join`, anti-aliased or
    /// hard-edged.
    Solid { join: StrokeJoin, anti_alias: bool },
    /// A fill whose colour is a linear gradient between two opaque colours,
    /// drawn by `gradients/linear.wgsl`.
    Gradient,
    /// The box as a rounded clip over a fill of the whole target, drawn by
    /// `include/clip.wgsl`.
    Clipping,
}

const ROUND: Brush = Brush::Solid {
    join: StrokeJoin::Round,
    anti_alias: true,
};
const MITER: Brush = Brush::Solid {
    join: StrokeJoin::Miter,
    anti_alias: true,
};
const HARD_MITER: Brush = Brush::Solid {
    join: StrokeJoin::Miter,
    anti_alias: false,
};
const HARD_EDGED: Brush = Brush::Solid {
    join: StrokeJoin::Round,
    anti_alias: false,
};

/// The clip a case draws under.
#[derive(Clone, Copy, Debug)]
enum Under {
    Nothing,
    /// The device columns from `SCISSOR_LEFT` on: a clip on pixel boundaries,
    /// set before the placement, which the segment's scissor carries.
    Scissor,
    /// A rounded box placed with the ink, which the instance's clip slot
    /// carries.
    Clip(RoundedBox),
}

/// The first device column `Under::Scissor` keeps.
const SCISSOR_LEFT: u32 = 72;

/// The ring a mitred stroke of `shape` covers ([`Ink::Mitred`]): each circular
/// corner half the width wider outside and narrower inside, each square one
/// square on both sides.
fn mitred_ring(shape: &RoundedBox, width: f64) -> Ink {
    let half = width * 0.5;
    let moved = |by: f64| {
        shape.inset(
            [-by; 4],
            shape.corners().map(|arc| {
                let radius = if arc.rx > 0.0 {
                    (arc.rx + by).max(0.0)
                } else {
                    0.0
                };
                corner(radius, radius)
            }),
        )
    };
    Ink::Ring {
        outer: moved(half),
        inner: moved(-half),
    }
}

impl Ink {
    /// Whether the local point `p` is ink, given the contour distance where
    /// a stroke needs it.
    fn covers(&self, p: DVec2) -> bool {
        match self {
            Self::Fill { shape } => shape.contains(p),
            Self::Stroke { shape, width } => shape.contour_distance(p) <= width * 0.5,
            Self::Mitred { shape, width } => mitred_ring(shape, *width).covers(p),
            Self::Ring { outer, inner } => outer.contains(p) && !inner.contains(p),
        }
    }

    /// Whether every point within `reach` of `p` is ink, or none is;
    /// `None` when that is not certain.
    fn firm(&self, p: DVec2, reach: f64) -> Option<bool> {
        match self {
            Self::Fill { shape } => (shape.contour_distance(p) > reach).then(|| shape.contains(p)),
            Self::Stroke { shape, width } => {
                let distance = shape.contour_distance(p);
                if distance + reach < width * 0.5 {
                    Some(true)
                } else if distance - reach > width * 0.5 {
                    Some(false)
                } else {
                    None
                }
            }
            Self::Mitred { shape, width } => mitred_ring(shape, *width).firm(p, reach),
            // No contour within reach: every sample is on the side `p` is.
            Self::Ring { outer, inner } => (outer.contour_distance(p) > reach
                && inner.contour_distance(p) > reach)
                .then(|| self.covers(p)),
        }
    }

    /// The vertices of the ink's sharp corners, local: a box's and a ring's
    /// square corners and the tight ends of their arcs, and the hole's
    /// corner inside a square corner or a tight end of a stroke, whose round
    /// join leaves its outside round.
    fn sharp_vertices(&self) -> Vec<DVec2> {
        match self {
            Self::Fill { shape } => shape
                .square_vertices()
                .chain(shape.tight_ends().map(|(end, _)| end))
                .collect(),
            Self::Stroke { shape, width } => shape
                .arcs()
                .into_iter()
                .filter(|(_, _, arc)| arc.rx == 0.0)
                .map(|(vertex, sign, _)| (vertex, sign))
                .chain(shape.tight_ends())
                .flat_map(|(vertex, sign)| [vertex, vertex - sign * (width * 0.5)])
                .collect(),
            Self::Mitred { shape, width } => mitred_ring(shape, *width).sharp_vertices(),
            Self::Ring { outer, inner } => outer
                .square_vertices()
                .chain(inner.square_vertices())
                .chain(outer.tight_ends().map(|(end, _)| end))
                .chain(inner.tight_ends().map(|(end, _)| end))
                .collect(),
        }
    }

    fn draw(&self, painter: &mut FramePainter, brush: Brush) {
        let solid = |anti_alias: bool| Paint::fill(Color::WHITE).with_anti_alias(anti_alias);
        match (*self, brush) {
            (Self::Fill { shape }, Brush::Solid { anti_alias, .. }) => {
                painter.draw_rrect(shape.rrect(), &solid(anti_alias));
            }
            (Self::Fill { shape }, Brush::Gradient) => {
                let [left, top, right, bottom] = shape.edges;
                let gradient = Shader::LinearGradient {
                    from: Offset::new(left, top),
                    to: Offset::new(right, bottom),
                    ramp: ColorRamp::from([Color::rgb(255, 64, 0), Color::rgb(0, 96, 255)]),
                    tile_mode: TileMode::Clamp,
                };
                painter.draw_rrect(shape.rrect(), &solid(true).with_shader(gradient));
            }
            (Self::Fill { shape }, Brush::Clipping) => {
                painter.save();
                painter.clip_rrect(shape.rrect(), Clip::AntiAlias);
                painter.draw_rect(Rect::from_ltrb(-400.0, -400.0, 400.0, 400.0), &solid(true));
                painter.restore();
            }
            (
                Self::Stroke { shape, width } | Self::Mitred { shape, width },
                Brush::Solid { join, anti_alias },
            ) => {
                let mut paint = Paint::stroke(Color::WHITE, width).with_anti_alias(anti_alias);
                paint.stroke_join = join;
                painter.draw_rrect(shape.rrect(), &paint);
            }
            (Self::Ring { outer, inner }, Brush::Solid { anti_alias, .. }) => {
                painter.draw_drrect(outer.rrect(), inner.rrect(), &solid(anti_alias));
            }
            (ink, brush) => panic!("no case draws {ink:?} with {brush:?}"),
        }
    }

    /// The ink a grid-fitted draw of this one lands as under `placement`,
    /// upright: the stroke's ink box and hole, or the ring's two boxes, as
    /// `GpuStateStack::fit_ring` fits them, a box as `fit_edges` does, the
    /// corners as recorded (ADR-0425 §4). A pair `fit_ring` refuses is drawn
    /// where it lies.
    fn fitted(&self, placement: &Placement) -> Self {
        match *self {
            Self::Fill { shape } => Self::Fill {
                shape: shape.with_edges(placement.fit_edges(shape.edges)),
            },
            Self::Stroke { shape, width } => {
                let half = width * 0.5;
                let [left, top, right, bottom] = shape.edges;
                let Some((ink, hole)) = placement.fit_ring(
                    [left - half, top - half, right + half, bottom + half],
                    [left + half, top + half, right - half, bottom - half],
                ) else {
                    return *self;
                };
                let fitted_width = hole[0] - ink[0];
                let centre = [
                    ink[0] + fitted_width * 0.5,
                    ink[1] + fitted_width * 0.5,
                    ink[2] - fitted_width * 0.5,
                    ink[3] - fitted_width * 0.5,
                ];
                Self::Stroke {
                    shape: shape.with_edges(centre),
                    width: fitted_width,
                }
            }
            Self::Mitred { shape, width } => mitred_ring(&shape, width).fitted(placement),
            Self::Ring { outer, inner } => match placement.fit_ring(outer.edges, inner.edges) {
                Some((outer_edges, inner_edges)) => Self::Ring {
                    outer: outer.with_edges(outer_edges),
                    inner: inner.with_edges(inner_edges),
                },
                None => *self,
            },
        }
    }
}

/// Where a draw stands: `device = T(centre + phase) * R(angle) * S(scale) *
/// local`, the painter's operations in that order.
#[derive(Clone, Copy, Debug)]
struct Placement {
    phase: (f64, f64),
    angle: f32,
    scale: (f32, f32),
}

impl Placement {
    fn apply(&self, painter: &mut FramePainter) {
        let centre = f64::from(SIDE) * 0.5;
        painter.translate(Offset::new(centre + self.phase.0, centre + self.phase.1));
        painter.rotate(self.angle);
        painter.scale(self.scale.0, self.scale.1);
    }

    fn to_device(self) -> DAffine2 {
        let centre = f64::from(SIDE) * 0.5;
        DAffine2::from_translation(dvec2(centre + self.phase.0, centre + self.phase.1))
            * DAffine2::from_angle(f64::from(self.angle))
            * DAffine2::from_scale(dvec2(f64::from(self.scale.0), f64::from(self.scale.1)))
    }

    /// The device image of the local edges `[left, top, right, bottom]` of
    /// an upright placement, each on the nearest pixel boundary.
    fn device_boundaries(&self, edges: [f64; 4]) -> [f64; 4] {
        let to_device = self.to_device();
        let fit = |x: f64| (x + 0.5).floor();
        let near = to_device.transform_point2(dvec2(edges[0], edges[1]));
        let far = to_device.transform_point2(dvec2(edges[2], edges[3]));
        [fit(near.x), fit(near.y), fit(far.x), fit(far.y)]
    }

    /// The local edges whose device image is `device`.
    fn local_edges(&self, device: [f64; 4]) -> [f64; 4] {
        let to_local = self.to_device().inverse();
        let near = to_local.transform_point2(dvec2(device[0], device[1]));
        let far = to_local.transform_point2(dvec2(device[2], device[3]));
        [near.x, near.y, far.x, far.y]
    }

    /// An upright placement lands its edges on the grid: each local edge is
    /// taken to its device boundary and back.
    fn fit_edges(&self, edges: [f64; 4]) -> [f64; 4] {
        self.local_edges(self.device_boundaries(edges))
    }

    /// `GpuStateStack::fit_ring` of an upright placement: both boxes' edges
    /// on their device boundaries, and a side with a width whose two edges
    /// land on one boundary one pixel wide inward. `None` when `inner` is
    /// not inside `outer`, or the outer box or the inner one after that
    /// pixel has less than one pixel on an axis.
    fn fit_ring(&self, outer: [f64; 4], inner: [f64; 4]) -> Option<([f64; 4], [f64; 4])> {
        let nests = inner[0] >= outer[0]
            && inner[1] >= outer[1]
            && inner[2] <= outer[2]
            && inner[3] <= outer[3]
            && inner[0] <= inner[2]
            && inner[1] <= inner[3];
        if !nests {
            return None;
        }
        let fitted_outer = self.device_boundaries(outer);
        let mut fitted_inner = self.device_boundaries(inner);
        let widths = [
            inner[0] - outer[0],
            inner[1] - outer[1],
            outer[2] - inner[2],
            outer[3] - inner[3],
        ];
        for (side, inward) in [1.0, 1.0, -1.0, -1.0].into_iter().enumerate() {
            if widths[side] > 0.0 && fitted_inner[side] == fitted_outer[side] {
                fitted_inner[side] += inward;
            }
        }
        if fitted_outer[2] - fitted_outer[0] < 1.0
            || fitted_outer[3] - fitted_outer[1] < 1.0
            || fitted_inner[2] < fitted_inner[0]
            || fitted_inner[3] < fitted_inner[1]
        {
            return None;
        }
        Some((
            self.local_edges(fitted_outer),
            self.local_edges(fitted_inner),
        ))
    }

    /// The ink this placement draws: fitted when it is upright.
    fn drawn(&self, ink: Ink) -> Ink {
        if self.angle == 0.0 {
            ink.fitted(self)
        } else {
            ink
        }
    }
}

/// The part of the pixel centred at the device point `centre` that `ink`
/// covers, 16 x 16 samples a pixel; `reach` is the farthest a sample lies
/// from the centre, in local units.
fn pixel_coverage(ink: &Ink, to_local: DAffine2, centre: DVec2, reach: f64) -> f64 {
    if let Some(firm) = ink.firm(to_local.transform_point2(centre), reach) {
        return if firm { 1.0 } else { 0.0 };
    }
    let mut inside = 0_u32;
    // A sheared lattice: each of the 256 samples has a column and a row of
    // its own, so an axis-parallel edge moves the coverage by 1/256 rather
    // than by a whole row of 16.
    let grid = f64::from(ORACLE_GRID);
    for sample_row in 0..ORACLE_GRID {
        for sample_column in 0..ORACLE_GRID {
            let (column, row) = (f64::from(sample_column), f64::from(sample_row));
            let offset = dvec2(
                (column + (row + 0.5) / grid) / grid - 0.5,
                (row + (column + 0.5) / grid) / grid - 0.5,
            );
            if ink.covers(to_local.transform_point2(centre + offset)) {
                inside += 1;
            }
        }
    }
    f64::from(inside) / f64::from(ORACLE_GRID * ORACLE_GRID)
}

/// A case: the ink, how it is painted and the clip it is drawn under.
#[derive(Clone, Copy, Debug)]
struct Case {
    ink: Ink,
    brush: Brush,
    under: Under,
}

/// What one pixel must read: a level of 255, and how many levels the
/// readback may differ from it.
#[derive(Clone, Copy, Debug)]
struct Expected {
    level: u8,
    bound: u8,
}

/// What every pixel of `case` under `placement` must read. An anti-aliased
/// pixel is the ink's coverage times the clip's, each within `TOLERANCE`,
/// `SHARP_TOLERANCE` within `SHARP_REACH` of a sharp vertex, the two added
/// where both are partial. A hard-edged pixel is the oracle's verdict at its
/// centre, exactly, where the centre lies `HARD_EDGE_MARGIN` or farther from
/// the ink's edge, and anything nearer.
fn expected(case: &Case, placement: Placement) -> Vec<Expected> {
    let to_device = placement.to_device();
    let to_local = to_device.inverse();
    let matrix = to_local.matrix2;
    let reach = 0.5 * (matrix.x_axis.abs() + matrix.y_axis.abs()).length();
    // The most local units a device pixel spans along either device axis.
    let per_pixel = matrix.x_axis.length().max(matrix.y_axis.length());
    let ink = placement.drawn(case.ink);
    let clip = match case.under {
        Under::Clip(shape) => Some(placement.drawn(Ink::Fill { shape })),
        Under::Nothing | Under::Scissor => None,
    };
    let hard = matches!(
        case.brush,
        Brush::Solid {
            anti_alias: false,
            ..
        }
    );
    let vertices: Vec<DVec2> = ink
        .sharp_vertices()
        .into_iter()
        .chain(clip.iter().flat_map(Ink::sharp_vertices))
        .map(|vertex| to_device.transform_point2(vertex))
        .collect();
    let mut pixels = Vec::with_capacity((SIDE * SIDE) as usize);
    for row in 0..SIDE {
        for column in 0..SIDE {
            let centre = dvec2(f64::from(column) + 0.5, f64::from(row) + 0.5);
            let clip_coverage = match (case.under, &clip) {
                (Under::Scissor, _) => {
                    if column >= SCISSOR_LEFT {
                        1.0
                    } else {
                        0.0
                    }
                }
                (_, Some(clip)) => pixel_coverage(clip, to_local, centre, reach),
                (_, None) => 1.0,
            };
            let ink_coverage = if hard {
                match ink.firm(
                    to_local.transform_point2(centre),
                    HARD_EDGE_MARGIN * per_pixel,
                ) {
                    Some(true) => 1.0,
                    Some(false) => 0.0,
                    None => {
                        pixels.push(Expected {
                            level: 128,
                            bound: 255,
                        });
                        continue;
                    }
                }
            } else {
                pixel_coverage(&ink, to_local, centre, reach)
            };
            let partial = |coverage: f64| coverage > 0.0 && coverage < 1.0;
            let sharp = vertices
                .iter()
                .any(|vertex| vertex.distance(centre) <= SHARP_REACH);
            let edge = if hard {
                0
            } else if sharp {
                SHARP_TOLERANCE
            } else {
                TOLERANCE
            };
            let bound = if partial(ink_coverage) && partial(clip_coverage) {
                edge.saturating_add(TOLERANCE)
            } else {
                edge
            };
            pixels.push(Expected {
                level: (ink_coverage * clip_coverage * 255.0).round() as u8,
                bound,
            });
        }
    }
    pixels
}

/// The device and queue a test draws every placement of its cases on.
type Gpu = (Arc<wgpu::Device>, Arc<wgpu::Queue>);

fn gpu() -> Gpu {
    crate::tests::support::test_device_and_queue("elliptical stroke")
}

/// What `case` drew under `placement`: the alpha of every pixel and the
/// rounded boxes the segment recorded (`RectInstance`, `EllipticalRectInstance`,
/// tessellated vertices).
fn render(case: &Case, placement: Placement, gpu: &Gpu) -> (Vec<u8>, (usize, usize, usize)) {
    let (device, queue) = gpu;
    let (texture, view) = crate::tests::support::create_target(
        device,
        "elliptical stroke target",
        SIDE,
        SIDE,
        FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(device, queue, &view, wgpu::Color::TRANSPARENT);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(device),
        Arc::clone(queue),
        FORMAT,
        (SIDE, SIDE),
    );
    if matches!(case.under, Under::Scissor) {
        let side = f64::from(SIDE);
        painter.clip_rect(
            Rect::from_ltrb(f64::from(SCISSOR_LEFT), 0.0, side, side),
            Clip::AntiAlias,
        );
    }
    placement.apply(&mut painter);
    if let Under::Clip(shape) = case.under {
        painter.clip_rrect(shape.rrect(), Clip::AntiAlias);
    }
    case.ink.draw(&mut painter, case.brush);
    let counts = painter.current_rounded_box_counts();
    let mut encoder = crate::device::encoder::FrameEncoder::new(device, Some("elliptical stroke"));
    painter
        .render(
            crate::device::RenderTarget::sampleable(&view, &texture),
            &mut encoder,
        )
        .expect("the painter renders");
    queue.submit(encoder.finish());
    let alpha = crate::tests::support::readback_pixels(device, queue, &texture, SIDE, SIDE)
        .into_iter()
        .map(|[_, _, _, alpha]| alpha)
        .collect();
    (alpha, counts)
}

/// The box every case strokes or rings: four corners of different semi-axes,
/// the top right one narrow and tall, the bottom right one square.
const SHAPE: RoundedBox = RoundedBox {
    edges: [-40.0, -28.0, 40.0, 28.0],
    corners: [
        corner(22.0, 9.0),
        corner(5.0, 24.0),
        corner(0.0, 0.0),
        corner(16.0, 7.0),
    ],
};

/// The phases every placement is drawn at, in device pixels.
const PHASES: [(f64, f64); 4] = [(0.0, 0.0), (0.25, 0.5), (0.5, 0.125), (0.75, 0.875)];

/// Upright on the grid, upright under a non-uniform grid scale, turned, and
/// turned under a non-uniform scale.
const FRAMES: [Frame; 4] = [
    ("upright", 0.0, (1.0, 1.0)),
    ("upright, scaled 1.5 by 0.75", 0.0, (1.5, 0.75)),
    ("turned 25 degrees", 0.436_332_3, (1.0, 1.0)),
    (
        "turned 25 degrees, scaled 1.3 by 0.8",
        0.436_332_3,
        (1.3, 0.8),
    ),
];

/// One placement of a case: its name, its angle and its scale.
type Frame = (&'static str, f32, (f32, f32));

/// Upright on the grid at its own scale, where every edge goes through the
/// grid.
const UPRIGHT: [Frame; 1] = [("upright", 0.0, (1.0, 1.0))];

/// Upright under a non-uniform grid scale and turned under a non-uniform
/// scale: the grid's fit and the affine route each under unequal axes.
const SCALED: [Frame; 2] = [FRAMES[1], FRAMES[3]];

/// Draws `case` at every frame of `frames` and every phase and holds each
/// readback against the oracle, and a solid draw to one instance with no
/// tessellation: a `RectInstance` where it is a band, else an `EllipticalRectInstance`.
fn assert_matches_the_contour(label: &str, case: &Case, frames: &[Frame]) {
    let gpu = gpu();
    let mut failures = Vec::new();
    for &(frame, angle, scale) in frames {
        for phase in PHASES {
            let placement = Placement {
                phase,
                angle,
                scale,
            };
            let (alpha, counts) = render(case, placement, &gpu);
            // A band where its corners reach half the shorter side at most.
            let is_band = matches!(case.ink, Ink::Mitred { shape, .. }
                if shape.corners.iter().all(|arc| arc.rx <= 28.0));
            if let Brush::Solid { .. } = case.brush {
                assert_eq!(
                    counts,
                    if is_band { (1, 0, 0) } else { (0, 1, 0) },
                    "{label}, {frame}, phase {phase:?}: the draw is not one instance"
                );
            }
            let pixels = expected(case, placement);
            let (excess, worst, index) = alpha
                .iter()
                .zip(&pixels)
                .map(|(drawn, pixel)| (drawn.abs_diff(pixel.level), pixel.bound))
                .enumerate()
                .map(|(index, (difference, bound))| {
                    (i16::from(difference) - i16::from(bound), difference, index)
                })
                .max()
                .expect("the target has pixels");
            let covered = pixels
                .iter()
                .map(|pixel| usize::from(pixel.level == 255))
                .sum::<usize>();
            assert!(
                covered > 100,
                "{label}, {frame}: the oracle covers only {covered} pixels"
            );
            if excess > 0 {
                let (x, y) = (index as u32 % SIDE, index as u32 / SIDE);
                let local = placement
                    .to_device()
                    .inverse()
                    .transform_point2(dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5));
                let mut around = String::new();
                for row in y.saturating_sub(2)..(y + 3).min(SIDE) {
                    for column in x.saturating_sub(2)..(x + 3).min(SIDE) {
                        let at = (row * SIDE + column) as usize;
                        write!(around, " {:>3}/{:<3}", alpha[at], pixels[at].level)
                            .expect("a String takes any text");
                    }
                    around.push('\n');
                }
                failures.push(format!(
                    "{frame}, phase {phase:?}: {worst} levels, {excess} past its bound, at \
                     ({x}, {y}), local {local:?}, drawn/oracle around it:\n{around}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{label} differs from its contour by more than its bound ({TOLERANCE} levels, \
         {SHARP_TOLERANCE} beside a sharp corner, 0 for a hard edge):\n{}",
        failures.join("\n")
    );
}

/// `outer` deflated by `width` on every side, each semi-axis `width`
/// shorter: the inner box of a border as `BoxDecoration` paints it.
fn deflated(outer: RoundedBox, width: f64) -> RoundedBox {
    outer.inset(
        [width; 4],
        outer
            .corners
            .map(|arc| corner((arc.rx - width).max(0.0), (arc.ry - width).max(0.0))),
    )
}

/// `SHAPE`'s ring whose sides are inset by four different widths and whose
/// inner corners are their own, one rounded inside the outer square corner.
fn unequal_ring() -> Ink {
    Ink::Ring {
        outer: SHAPE,
        inner: SHAPE.inset(
            [6.0, 4.0, 9.0, 5.0],
            [
                corner(14.0, 6.0),
                corner(3.0, 18.0),
                corner(4.0, 4.0),
                corner(9.0, 3.0),
            ],
        ),
    }
}

/// A stroke 12 wide of a box with four independent elliptical corners and
/// a square one under a round join covers every point within 6 of the
/// contour: past the narrow 5 by 24 corner on its inner side, where the arc
/// is nearer than either side, and round outside the square corner.
#[test]
fn an_elliptical_stroke_covers_the_points_within_half_its_width_of_the_contour() {
    assert_matches_the_contour(
        "stroke",
        &Case {
            ink: Ink::Stroke {
                shape: SHAPE,
                width: 12.0,
            },
            brush: ROUND,
            under: Under::Nothing,
        },
        &FRAMES,
    );
}

/// The stroke of a box with circular corners and square ones under a miter
/// join, 12 and 4 wide, is one instance: a square corner comes to its vertex,
/// a corner of radius 5 is square on the inner side of the wider stroke, and
/// the arc of a wide corner keeps the stroke's width. So is that of a tab
/// whose top corners meet, longer than half its height.
#[test]
fn a_mitred_stroke_of_circular_and_square_corners_keeps_its_vertices() {
    let square = corner(0.0, 0.0);
    for (label, corners) in [
        (
            "mitred stroke",
            [
                corner(20.0, 20.0),
                corner(5.0, 5.0),
                square,
                corner(11.0, 11.0),
            ],
        ),
        (
            "mitred tab",
            [corner(40.0, 40.0), corner(40.0, 40.0), square, square],
        ),
    ] {
        let shape = RoundedBox { corners, ..SHAPE };
        for width in [12.0, 4.0] {
            for brush in [MITER, HARD_MITER] {
                assert_matches_the_contour(
                    label,
                    &Case {
                        ink: Ink::Mitred { shape, width },
                        brush,
                        under: Under::Nothing,
                    },
                    &FRAMES,
                );
            }
        }
    }
}

/// A border as `BoxDecoration` paints it with elliptical radii: a ring whose
/// inner box is the outer one deflated by 5, each semi-axis 5 shorter. Its
/// inner edge is that ellipse, not the outer contour's offset.
#[test]
fn an_elliptical_border_is_the_outer_box_less_the_inner_one() {
    assert_matches_the_contour(
        "border",
        &Case {
            ink: Ink::Ring {
                outer: SHAPE,
                inner: deflated(SHAPE, 5.0),
            },
            brush: MITER,
            under: Under::Nothing,
        },
        &FRAMES,
    );
}

/// A ring whose sides are inset by four different widths and whose inner
/// corners are their own, one rounded inside the outer square corner.
#[test]
fn a_ring_with_unequal_sides_and_corners_is_the_outer_box_less_the_inner_one() {
    assert_matches_the_contour(
        "unequal ring",
        &Case {
            ink: unequal_ring(),
            brush: MITER,
            under: Under::Nothing,
        },
        &FRAMES,
    );
}

/// A hard-edged stroke and ring cover exactly the pixels whose centres are
/// ink: the instance's aliased flag beside its ring flag, and the stroke's
/// band `|d| <= w / 2`, not its box.
#[test]
fn a_hard_edged_stroke_and_ring_cover_the_pixels_whose_centres_are_ink() {
    for (label, ink) in [
        (
            "hard-edged stroke",
            Ink::Stroke {
                shape: SHAPE,
                width: 12.0,
            },
        ),
        ("hard-edged ring", unequal_ring()),
    ] {
        assert_matches_the_contour(
            label,
            &Case {
                ink,
                brush: HARD_EDGED,
                under: Under::Nothing,
            },
            &SCALED,
        );
    }
}

/// Borders one and two device pixels wide and thinner than one, on the
/// device grid at fractional phases, land where `fit_ring` puts their edges:
/// a side thinner than a pixel whose two edges fit to one boundary takes the
/// pixel inside it. A stroke wider than its box, whose hole `fit_ring`
/// refuses, is drawn where it lies.
#[test]
fn thin_elliptical_borders_land_where_the_grid_fits_their_edges() {
    for width in [1.0, 2.0, 0.4] {
        assert_matches_the_contour(
            &format!("stroke {width} wide"),
            &Case {
                ink: Ink::Stroke {
                    shape: SHAPE,
                    width,
                },
                brush: ROUND,
                under: Under::Nothing,
            },
            &UPRIGHT,
        );
    }
    // Inner corners centred on the outer ones once fitted (the 0.4 side fits
    // one pixel wide), and the bottom left one short enough of its outer
    // corner that the conservative nest check passes whether the 1.5 side
    // fits one pixel wide or two.
    let thin_ring = SHAPE.inset(
        [1.0, 2.0, 0.4, 1.5],
        [
            corner(21.0, 7.0),
            corner(4.0, 22.0),
            corner(0.0, 0.0),
            corner(15.0, 5.6),
        ],
    );
    assert_matches_the_contour(
        "ring of sides 1, 2, 0.4 and 1.5",
        &Case {
            ink: Ink::Ring {
                outer: SHAPE,
                inner: thin_ring,
            },
            brush: MITER,
            under: Under::Nothing,
        },
        &UPRIGHT,
    );
    let small = RoundedBox {
        edges: [-6.0, -4.0, 6.0, 4.0],
        corners: [
            corner(4.0, 2.0),
            corner(1.5, 3.0),
            corner(5.0, 1.0),
            corner(2.0, 2.5),
        ],
    };
    assert_matches_the_contour(
        "stroke wider than its box",
        &Case {
            ink: Ink::Stroke {
                shape: small,
                width: 14.0,
            },
            brush: ROUND,
            under: Under::Nothing,
        },
        &UPRIGHT,
    );
}

/// A box whose corners reach 31:1, 8:1, 12:1 and 20:1.
const ECCENTRIC: RoundedBox = RoundedBox {
    edges: [-50.0, -10.0, 50.0, 10.0],
    corners: [
        corner(40.0, 1.3),
        corner(2.0, 16.0),
        corner(30.0, 2.5),
        corner(20.0, 1.0),
    ],
};

/// `SHAPE` and `ECCENTRIC`, whose narrow corners bend sharper than a pixel,
/// filled by `brush` and held to the contour.
fn assert_fills_match_the_contour(label: &str, brush: Brush, frames: &[Frame]) {
    for (name, shape) in [("shape", SHAPE), ("eccentric", ECCENTRIC)] {
        assert_matches_the_contour(
            &format!("{name} {label}"),
            &Case {
                ink: Ink::Fill { shape },
                brush,
                under: Under::Nothing,
            },
            frames,
        );
    }
}

/// The fill's instance draws its elliptical corners to the contour.
#[test]
fn an_elliptical_fill_covers_its_box() {
    assert_fills_match_the_contour("fill", ROUND, &SCALED);
}

/// A draw under a rounded clip of elliptical corners is cut at the contour, by
/// its slot (`include/clip.wgsl`) or a mask where the scale squeezes them.
#[test]
fn an_elliptical_clip_cuts_at_its_box() {
    assert_fills_match_the_contour("clip", Brush::Clipping, &SCALED);
}

/// A gradient fill (`gradients/linear.wgsl`) covers its box.
#[test]
fn an_elliptical_gradient_fill_covers_its_box() {
    assert_fills_match_the_contour("gradient", Brush::Gradient, &SCALED);
}

/// A stroke of corners up to 31:1, whose tight ends bend sharper than a
/// pixel.
#[test]
fn an_eccentric_stroke_covers_the_points_within_half_its_width_of_the_contour() {
    assert_matches_the_contour(
        "eccentric stroke",
        &Case {
            ink: Ink::Stroke {
                shape: ECCENTRIC,
                width: 4.0,
            },
            brush: ROUND,
            under: Under::Nothing,
        },
        &SCALED,
    );
}

/// The rounded clip the clipped cases draw under, placed with the ink and
/// crossing it on every side.
const CLIP: RoundedBox = RoundedBox {
    edges: [-30.0, -36.0, 52.0, 20.0],
    corners: [corner(18.0, 10.0); 4],
};

/// A stroke under a scissor on pixel boundaries and under a rounded clip
/// placed with it. The run carries the scissor and the clip's chain, whose
/// mask cuts it, and the instance the clip's slot, which cuts it where no
/// mask is bound: either alone holds the clip.
#[test]
fn a_clipped_elliptical_stroke_covers_the_clip_less_the_rest() {
    for (label, under) in [("scissor", Under::Scissor), ("clip", Under::Clip(CLIP))] {
        assert_matches_the_contour(
            &format!("stroke under a {label}"),
            &Case {
                ink: Ink::Stroke {
                    shape: SHAPE,
                    width: 12.0,
                },
                brush: ROUND,
                under,
            },
            &SCALED,
        );
    }
}

/// A ring under a scissor and under a rounded clip, as the stroke.
#[test]
fn a_clipped_elliptical_ring_covers_the_clip_less_the_rest() {
    for (label, under) in [("scissor", Under::Scissor), ("clip", Under::Clip(CLIP))] {
        assert_matches_the_contour(
            &format!("ring under a {label}"),
            &Case {
                ink: unequal_ring(),
                brush: ROUND,
                under,
            },
            &SCALED,
        );
    }
}

/// The rounded boxes `draw` records on a device that runs nothing:
/// `RectInstance`s, `EllipticalRectInstance`s and tessellated vertices.
fn recorded(draw: impl FnOnce(&mut FramePainter)) -> (usize, usize, usize) {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, (SIDE, SIDE));
    painter.translate(Offset::new(80.0, 80.0));
    draw(&mut painter);
    painter.current_rounded_box_counts()
}

/// Which strokes and rings are one instance, and which a path. A stroke whose
/// corners are all rounded is one instance under any join, and one with a
/// square corner only under a round join, whose ink the contour's distance
/// reaches; under a miter join a box with a square corner and an elliptical
/// one is a path. A ring is one instance while its inner box provably nests in the
/// outer one; one that crosses it is a path. A
/// concentric ring with circular corners stays the `RectInstance` band.
#[test]
fn elliptical_strokes_and_nested_rings_draw_as_one_instance() {
    let rounded = RoundedBox {
        corners: [
            corner(22.0, 9.0),
            corner(5.0, 24.0),
            corner(12.0, 3.0),
            corner(16.0, 7.0),
        ],
        ..SHAPE
    };
    let stroke = |shape: RoundedBox, join: StrokeJoin| {
        recorded(|painter| {
            let mut paint = Paint::stroke(Color::WHITE, 6.0);
            paint.stroke_join = join;
            painter.draw_rrect(shape.rrect(), &paint);
        })
    };
    assert_eq!(stroke(rounded, StrokeJoin::Miter), (0, 1, 0));
    assert_eq!(stroke(SHAPE, StrokeJoin::Round), (0, 1, 0));
    let (_, elliptical, vertices) = stroke(SHAPE, StrokeJoin::Miter);
    assert_eq!(
        elliptical, 0,
        "a square corner under a miter join is drawn analytically"
    );
    assert!(
        vertices > 0,
        "a square corner under a miter join is not drawn"
    );

    let ring = |outer: RoundedBox, inner: RoundedBox| {
        recorded(|painter| {
            painter.draw_drrect(outer.rrect(), inner.rrect(), &Paint::fill(Color::WHITE));
        })
    };
    let nested = SHAPE.inset([6.0, 4.0, 9.0, 5.0], [corner(10.0, 4.0); 4]);
    assert_eq!(ring(SHAPE, nested), (0, 1, 0));
    // A hole whose corners are longer than its side, in a box whose corners take the whole of
    // theirs: the border of a tab.
    let (round, arc, square) = (corner(40.0, 40.0), corner(38.0, 38.0), corner(0.0, 0.0));
    let tab = RoundedBox {
        edges: [-40.0, -20.0, 40.0, 20.0],
        corners: [round, round, square, square],
    };
    let hole = tab.inset([2.0; 4], [arc, arc, square, square]);
    assert_eq!(ring(tab, hole), (0, 1, 0));
    // The inner box's square top right corner lies outside the outer box's
    // narrow arc there.
    let crossing = SHAPE.inset([6.0, 1.0, 1.0, 5.0], [corner(0.0, 0.0); 4]);
    let (_, elliptical, vertices) = ring(SHAPE, crossing);
    assert_eq!(
        elliptical, 0,
        "a ring that does not nest is drawn as one instance"
    );
    assert!(vertices > 0, "a ring that does not nest is not drawn");
    let circular = RoundedBox {
        edges: SHAPE.edges,
        corners: [corner(12.0, 12.0); 4],
    };
    let concentric = circular.inset([4.0; 4], [corner(8.0, 8.0); 4]);
    assert_eq!(ring(circular, concentric), (1, 0, 0));

    // Off the grid, a stroke thinner than a pixel is the shader's thin band,
    // whose two sides stay apart only in a box 2 + w device pixels across:
    // a smaller box is drawn as a path, a larger one is an instance.
    let turned_stroke = |side: f64| {
        recorded(|painter| {
            painter.rotate(0.436_332_3);
            let small = RoundedBox {
                edges: [-side * 0.5, -side * 0.5, side * 0.5, side * 0.5],
                corners: [corner(side * 0.4, side * 0.2); 4],
            };
            painter.draw_rrect(small.rrect(), &Paint::stroke(Color::WHITE, 0.4));
        })
    };
    let (_, elliptical, vertices) = turned_stroke(1.5);
    assert_eq!(
        elliptical, 0,
        "a thin stroke whose sides meet is drawn as one instance"
    );
    assert!(vertices > 0, "a thin stroke whose sides meet is not drawn");
    assert_eq!(turned_stroke(4.0), (0, 1, 0));
}

/// A square corner beside circular ones is one instance where the join draws
/// it to a point or rounds it. A bevel join cuts it, and so does a miter join
/// whose limit is below the `√2` of a right angle: both are paths. Where every
/// corner is rounded the join changes nothing.
#[test]
fn a_stroke_with_a_square_corner_is_one_instance_unless_its_join_cuts_the_corner() {
    let (round, square) = (corner(12.0, 12.0), corner(0.0, 0.0));
    let tab = [round, round, square, square];
    let limit = std::f64::consts::SQRT_2;
    let tall = [corner(40.0, 40.0), corner(40.0, 40.0), square, square];
    let long = [corner(20.0, 8.0), round, square, square];
    let (band, ring, path) = ((1, 0), (0, 1), (0, 0));
    for (label, corners, join, limit, route) in [
        ("miter", tab, StrokeJoin::Miter, 4.0, band),
        ("miter at its limit", tab, StrokeJoin::Miter, limit, band),
        ("miter over its limit", tab, StrokeJoin::Miter, 1.4, path),
        (
            "miter, corners past half a side",
            tall,
            StrokeJoin::Miter,
            4.0,
            ring,
        ),
        (
            "bevel, corners past half a side",
            tall,
            StrokeJoin::Bevel,
            4.0,
            path,
        ),
        (
            "miter beside an ellipse",
            long,
            StrokeJoin::Miter,
            4.0,
            path,
        ),
        ("round", tab, StrokeJoin::Round, 1.0, band),
        ("bevel", tab, StrokeJoin::Bevel, 4.0, path),
        (
            "bevel, all rounded",
            [round; 4],
            StrokeJoin::Bevel,
            4.0,
            band,
        ),
        (
            "miter, all square",
            [square; 4],
            StrokeJoin::Miter,
            4.0,
            band,
        ),
    ] {
        let shape = RoundedBox { corners, ..SHAPE };
        let mut paint = Paint::stroke(Color::WHITE, 6.0).with_stroke_miter_limit(limit);
        paint.stroke_join = join;
        let (rects, elliptical, vertices) =
            recorded(|painter| painter.draw_rrect(shape.rrect(), &paint));
        assert_eq!((rects, elliptical), route, "{label}");
        assert_eq!(vertices > 0, route == path, "{label}: {vertices} vertices");
    }
}

/// The strokes and rings one instance cannot draw keep their routes: a
/// stroke whose fitted sides are not one width, a dashed, shaded or
/// non-`SrcOver` stroke or ring, a concentric band the `RectInstance`
/// refuses, and the stroke of an inverted box. The stroke of a box that is
/// not finite draws nothing. Neither records an error, so the next draw is
/// recorded.
#[test]
fn draws_an_elliptical_instance_cannot_draw_keep_their_routes() {
    // 12.5 wide at phase (0.1, 0.6): the left and right sides fit 12 pixels
    // wide, the top and bottom ones 13.
    let phase = (0.1, 0.6);
    let half = 6.25;
    let [left, top, right, bottom] = SHAPE.edges;
    let (ink, hole) = Placement {
        phase,
        angle: 0.0,
        scale: (1.0, 1.0),
    }
    .fit_ring(
        [left - half, top - half, right + half, bottom + half],
        [left + half, top + half, right - half, bottom - half],
    )
    .expect("the stroke's ink and hole fit");
    assert_ne!(
        hole[0] - ink[0],
        hole[1] - ink[1],
        "the case fits its sides to one width"
    );
    let (_, elliptical, vertices) = recorded(|painter| {
        painter.translate(Offset::new(phase.0, phase.1));
        let mut paint = Paint::stroke(Color::WHITE, 12.5);
        paint.stroke_join = StrokeJoin::Round;
        painter.draw_rrect(SHAPE.rrect(), &paint);
    });
    assert_eq!(
        elliptical, 0,
        "a stroke whose fitted sides differ is one instance"
    );
    assert!(
        vertices > 0,
        "a stroke whose fitted sides differ is not drawn"
    );

    let gradient = Shader::LinearGradient {
        from: Offset::new(-40.0, 0.0),
        to: Offset::new(40.0, 0.0),
        ramp: ColorRamp::from([Color::WHITE, Color::BLACK]),
        tile_mode: TileMode::Clamp,
    };
    let mut stroke = Paint::stroke(Color::WHITE, 6.0);
    stroke.stroke_join = StrokeJoin::Round;
    let fill = Paint::fill(Color::WHITE);
    for (label, paint) in [
        (
            "dashed stroke",
            stroke.clone().with_dash(vec![4.0, 2.0], 0.0),
        ),
        (
            "shaded stroke",
            stroke.clone().with_shader(gradient.clone()),
        ),
        (
            "multiplied stroke",
            stroke.clone().with_blend_mode(BlendMode::Multiply),
        ),
    ] {
        let (_, elliptical, _) = recorded(|painter| painter.draw_rrect(SHAPE.rrect(), &paint));
        assert_eq!(elliptical, 0, "a {label} is one instance");
    }
    let nested = SHAPE.inset([6.0, 4.0, 9.0, 5.0], [corner(10.0, 4.0); 4]);
    for (label, paint) in [
        ("shaded ring", fill.clone().with_shader(gradient)),
        (
            "multiplied ring",
            fill.clone().with_blend_mode(BlendMode::Multiply),
        ),
    ] {
        let (_, elliptical, _) = recorded(|painter| {
            painter.draw_drrect(SHAPE.rrect(), nested.rrect(), &paint);
        });
        assert_eq!(elliptical, 0, "a {label} is one instance");
    }
    // A concentric band on circular corners whose sides fit 5 and 4 pixels
    // wide at that phase: the `RectInstance` refuses it, and it is a path.
    let circular = RoundedBox {
        edges: SHAPE.edges,
        corners: [corner(12.0, 12.0); 4],
    };
    let band = circular.inset([4.5; 4], [corner(7.5, 7.5); 4]);
    let (rects, elliptical, vertices) = recorded(|painter| {
        painter.translate(Offset::new(phase.0, phase.1));
        painter.draw_drrect(circular.rrect(), band.rrect(), &fill);
    });
    assert_eq!(
        (rects, elliptical),
        (0, 0),
        "a concentric band of unequal fitted sides is one instance"
    );
    assert!(
        vertices > 0,
        "a concentric band of unequal fitted sides is not drawn"
    );

    let corners = [
        Radius::new(4.0, 2.0),
        Radius::new(1.0, 3.0),
        Radius::new(2.0, 2.0),
        Radius::new(3.0, 1.0),
    ];
    for (label, rect) in [
        ("inverted", Rect::from_ltrb(10.0, -20.0, 7.0, 20.0)),
        ("not finite", Rect::from_ltrb(f64::NAN, -20.0, 7.0, 20.0)),
    ] {
        let degenerate =
            RRect::from_rect_and_corners(rect, corners[0], corners[1], corners[2], corners[3]);
        let (_, elliptical, _) = recorded(|painter| {
            painter.draw_rrect(degenerate, &stroke);
            painter.draw_rrect(SHAPE.rrect(), &stroke);
        });
        assert_eq!(
            elliptical, 1,
            "the stroke of an {label} box is an instance, or its error drops the next draw"
        );
    }
}

/// A stroke whose width the grid or the cast to `f32` takes to zero is not
/// the instance's fill: the box's inside stays clear, on the grid and off it.
#[test]
fn a_stroke_too_thin_for_the_instance_does_not_fill_its_box() {
    let gpu = gpu();
    for (label, angle, width) in [("on the grid", 0.0, 1e-15), ("turned", 0.436_332_3, 1e-46)] {
        let case = Case {
            ink: Ink::Stroke {
                shape: SHAPE,
                width,
            },
            brush: ROUND,
            under: Under::Nothing,
        };
        let (alpha, (_, elliptical, _)) = render(
            &case,
            Placement {
                phase: (0.25, 0.5),
                angle,
                scale: (1.0, 1.0),
            },
            &gpu,
        );
        assert_eq!(elliptical, 0, "{label}: the stroke is one instance");
        let centre = (SIDE / 2 * SIDE + SIDE / 2) as usize;
        assert_eq!(alpha[centre], 0, "{label}: the box's inside is painted");
    }
}

/// The oracle's distance agrees with the closed form of a box whose corners
/// are circles, inside it and outside it.
#[test]
fn the_oracle_distance_is_the_closed_form_on_circular_corners() {
    let (half, radius) = (dvec2(30.0, 20.0), 8.0);
    let shape = RoundedBox {
        edges: [-half.x, -half.y, half.x, half.y],
        corners: [corner(radius, radius); 4],
    };
    for row in 0..=40 {
        for column in 0..=40 {
            let p = dvec2(
                -45.0 + 90.0 * f64::from(column) / 40.0,
                -35.0 + 70.0 * f64::from(row) / 40.0,
            );
            let q = p.abs() - half + DVec2::splat(radius);
            let closed = (q.x.max(q.y).min(0.0) + q.max(DVec2::ZERO).length() - radius).abs();
            let distance = shape.contour_distance(p);
            assert!(
                (distance - closed).abs() < 1e-9,
                "at {p:?}: {distance} against {closed}"
            );
        }
    }
}

/// Eberly's distance to an ellipse agrees with the scan of its quarter arc,
/// inside it and outside it, on wide and tall ellipses.
#[test]
fn the_oracle_ellipse_distance_agrees_with_the_arc_scan() {
    for arc in [
        corner(22.0, 9.0),
        corner(5.0, 24.0),
        corner(16.0, 7.0),
        corner(40.0, 2.0),
    ] {
        for row in 0..=30 {
            for column in 0..=30 {
                let q = dvec2(
                    (arc.rx + 8.0) * f64::from(column) / 30.0,
                    (arc.ry + 8.0) * f64::from(row) / 30.0,
                );
                let (bisected, scanned) = (ellipse_distance(q, arc), quarter_arc_distance(q, arc));
                assert!(
                    (bisected - scanned).abs() < 1e-9,
                    "{arc:?} at {q:?}: {bisected} against {scanned}"
                );
            }
        }
    }
}
