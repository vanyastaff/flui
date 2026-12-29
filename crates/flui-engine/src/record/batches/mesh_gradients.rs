//! A gradient over a grid of coloured points (`Canvas::draw_mesh_gradient`, ADR-0571): its points
//! as `gradient_patches.wgsl` reads them, and how finely the vertex stage cuts its patches.

use std::iter::zip;

use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::{
    paint::Paint,
    styling::{GradientAlpha, GradientColorSpace, MeshGradient, MeshHandles, srgb_to_linear},
};

use super::{DrawBatcher, GRADIENT_STOPS_PER_SEGMENT, RecordTarget, shader_fills::ShaderFillShape};
use crate::{
    error::GeometryError,
    record::{
        command_ir::{GradientPatches, RecordError, ShaderFillGeometry, ShaderFillPaint},
        effects::GradientStop,
        ramps::StopEncoding,
        state_stack::GpuStateStack,
    },
};

/// How far, in device pixels, the drawn outline may stand from the curve it is for.
const OUTLINE_TOLERANCE: f64 = 0.125;

/// How far, in device pixels, a place inside the outline may be off: nothing there shows it but the
/// colour, which changes by less than a step of eight bits on the way unless the patch is tiny.
const PLACE_TOLERANCE: f64 = 0.5;

/// How far a colour may be off, in linear light multiplied by its alpha.
///
/// Encoded, that is half a step of eight bits at a middle grey, the reach of the dither, and less at
/// white. Beside zero the encoding is steeper, but the light of a dark colour bends by as much less; where
/// a channel of a saturated colour passes zero it is off by a step or two.
const LIGHT_TOLERANCE: f64 = 1.0 / 512.0;

/// The fewest pixels the side of a cell takes.
const CELL_PIXELS: f64 = 2.0;

/// The most steps along the side of a patch.
const MAX_STEPS: u32 = 64;

/// The most vertices a draw evaluates: a mesh of many patches takes fewer steps along each.
const MAX_VERTICES: u32 = 1 << 20;

/// The shortest way, in device pixels, along which anything is told to change.
const SHORTEST: f64 = 1e-3;

impl DrawBatcher {
    /// Fills `rect` with `mesh`, whose points are in units of it, at the alpha and in the blend mode
    /// of `paint`.
    pub(crate) fn draw_mesh_gradient(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        mesh: &MeshGradient,
        rect: Rect<f64>,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        let place = Placed {
            rect,
            fitted: state.fit_rect_bounds(rect),
        };
        let unit = mesh.bounds();
        let bounds = Rect::from_points(
            place.at(Point::new(unit.left(), unit.top())),
            place.at(Point::new(unit.right(), unit.bottom())),
        );
        // Checked before the points take their room among the stops.
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return;
        }
        let transform = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        let linear = glam::DMat2::from_cols(
            transform.x_axis.truncate().truncate(),
            transform.y_axis.truncate().truncate(),
        );
        let scale = f64::from(state.max_scale());
        let mut grid = Grid::of(mesh, place, bounds, scale);
        let facing = grid.move_sides_out(linear);
        if !(grid.points.iter().flat_map(GridPoint::texels).flatten()).all(f32::is_finite) {
            (target.segment.budget).record_error(RecordError::Geometry(GeometryError::NonFinite {
                context: "mesh gradient points",
            }));
            return;
        }
        let stops = grid.points.len() * GridPoint::STOPS;
        if target.segment.current_gradient_stops.len() + stops > GRADIENT_STOPS_PER_SEGMENT {
            target.seal();
        }
        let segment = &mut *target.segment;
        let first_stop = segment.current_gradient_stops.len() as u32;
        for point in &grid.points {
            let [place, sides, below, color, across, down] = point.texels();
            for pair in [[place, sides], [below, color], [across, down]] {
                (segment.current_gradient_stops)
                    .push(&mut segment.budget, GradientStop::of_points(pair));
            }
        }

        // An extended colour keeps its range (ADR-0470 §1).
        let (mut low, mut high) = ([0.0_f32; 3], [1.0_f32; 3]);
        for point in mesh.points() {
            let channels = point.color.to_rgba_f32_array();
            for ((low, high), channel) in zip(zip(&mut low, &mut high), channels) {
                (*low, *high) = (low.min(channel), high.max(channel));
            }
        }
        let patches = GradientPatches {
            first_stop,
            columns: mesh.columns() as u16,
            rows: mesh.rows() as u16,
            steps: grid.steps(scale, mesh.color_space()),
            facing,
            encoding: StopEncoding::of_colors(mesh.color_space(), GradientAlpha::Premultiplied)
                .bits(),
            low,
            high,
        };
        let paint_as = ShaderFillPaint::Patches(patches);
        Self::push_shader_fill(segment, state, bounds, paint, paint_as, |_, _| {
            Some(ShaderFillShape::of(ShaderFillGeometry::Patches))
        });
    }
}

/// Where the box of a mesh lands.
#[derive(Clone, Copy)]
struct Placed {
    rect: Rect<f64>,
    /// `rect` on the pixels its sides are drawn on (ADR-0425 §4).
    fitted: Rect<f64>,
}

impl Placed {
    /// The place of `point`, which is in units of the box: over the fitted box, and what lies outside
    /// as far from the fitted side as it is from the side, so the fit moves nothing by more than it
    /// moves a side.
    fn at(&self, point: Point<f64>) -> Point<f64> {
        let along = |share: f64, length: f64, fitted: f64, fitted_length: f64| {
            let inside = share.clamp(0.0, 1.0);
            (share - inside).mul_add(length, inside.mul_add(fitted_length, fitted))
        };
        let Self { rect, fitted } = self;
        Point::new(
            along(point.x, rect.width(), fitted.left(), fitted.width()),
            along(point.y, rect.height(), fitted.top(), fitted.height()),
        )
    }
}

/// A point of the grid as the vertex stage takes it, in the units of the draw: `GridPoint` of
/// `gradient_patches.wgsl`.
#[derive(Clone, Copy, Debug)]
struct GridPoint {
    /// From the top-left corner of the box of the patches.
    at: Offset<f64>,
    /// In place of one out of the grid, how far the point is moved out, in device pixels.
    handles: MeshHandles,
    /// How far the next point of the row and of the column stand; nothing at the last.
    ways: [f64; 2],
    /// As the gradient encodes it.
    color: [f64; 4],
    /// How the colour changes over a unit of the way along the row and along the column.
    slopes: [[f64; 4]; 2],
}

impl GridPoint {
    /// The entries of the table of stops one takes, of two texels each.
    const STOPS: usize = 3;

    fn texels(&self) -> [[f32; 4]; 2 * Self::STOPS] {
        let MeshHandles {
            left,
            top,
            right,
            bottom,
        } = self.handles;
        let pair = |a: Offset<f64>, b: Offset<f64>| [a.dx, a.dy, b.dx, b.dy];
        let [across, down] = self.ways;
        [
            pair(self.at, left),
            pair(right, top),
            [bottom.dx, bottom.dy, across, down],
            self.color,
            self.slopes[0],
            self.slopes[1],
        ]
        .map(|texel| texel.map(|number| number as f32))
    }
}

/// The points of a mesh gradient in the units of the draw.
struct Grid {
    columns: usize,
    /// By rows.
    points: Vec<GridPoint>,
}

impl Grid {
    /// The points of `mesh` where `place` puts them, from the corner of `bounds`, at `scale` device pixels for a
    /// unit of the draw.
    fn of(mesh: &MeshGradient, place: Placed, bounds: Rect<f64>, scale: f64) -> Self {
        let columns = mesh.columns();
        let points = (mesh.points().iter().enumerate()).map(|(index, point)| {
            let MeshHandles {
                left,
                top,
                right,
                bottom,
            } = mesh.handles(index % columns, index / columns);
            let at = place.at(point.at);
            let handle = |handle: Offset<f64>| {
                let end = place.at(point.at + handle);
                Offset::new(end.x - at.x, end.y - at.y)
            };
            GridPoint {
                at: Offset::new(at.x - bounds.left(), at.y - bounds.top()),
                handles: MeshHandles {
                    left: handle(left),
                    top: handle(top),
                    right: handle(right),
                    bottom: handle(bottom),
                },
                ways: [0.0; 2],
                color: mesh.encoded(point.color).map(f64::from),
                slopes: [[0.0; 4]; 2],
            }
        });
        let mut grid = Self {
            columns,
            points: points.collect(),
        };
        for row in 0..mesh.rows() {
            grid.slope(0, [row * columns, 1, columns], SHORTEST / scale);
        }
        for column in 0..columns {
            grid.slope(1, [column, columns, mesh.rows()], SHORTEST / scale);
        }
        grid
    }

    /// Sets, in place of the handles out of the grid, how far each point on its sides is moved out,
    /// `linear` mapping a unit of the draw to device pixels: a pixel, half way between the normals of
    /// the two sides that meet there. Answers which way the sides run round.
    fn move_sides_out(&mut self, linear: glam::DMat2) -> f32 {
        let device = |offset: Offset<f64>| linear * glam::dvec2(offset.dx, offset.dy);
        let (columns, rows) = (self.columns, self.points.len() / self.columns);
        // The points on the sides, clockwise as the grid stands, each with its handles to the one
        // before it and to the one after.
        let index = |column: usize, row: usize| row * columns + column;
        let top = (0..columns - 1).map(|column| index(column, 0));
        let right = (0..rows - 1).map(|row| index(columns - 1, row));
        let bottom = (1..columns).rev().map(|column| index(column, rows - 1));
        let left = (1..rows).rev().map(|row| index(0, row));
        let around: Vec<usize> = top.chain(right).chain(bottom).chain(left).collect();
        let towards = |point: &GridPoint, from: usize, to: usize| {
            let handles = point.handles;
            if to == from + 1 {
                handles.right
            } else if to == from + columns {
                handles.bottom
            } else if to + 1 == from {
                handles.left
            } else {
                handles.top
            }
        };
        let mut controls = Vec::with_capacity(around.len() * 3);
        for (at, &here) in around.iter().enumerate() {
            let next = around[(at + 1) % around.len()];
            let (point, after) = (&self.points[here], &self.points[next]);
            controls.push(device(point.at));
            controls.push(device(point.at + towards(point, here, next)));
            controls.push(device(after.at + towards(after, next, here)));
        }
        let count = controls.len();
        let area: f64 = (0..count)
            .map(|at| {
                (controls[at] - controls[0]).perp_dot(controls[(at + 1) % count] - controls[0])
            })
            .sum();
        let facing = if area < 0.0 { -1.0 } else { 1.0 };

        // The side runs on towards the next control point that stands apart.
        let run = |at: usize, step: usize| {
            (1..count)
                .map(|n| controls[(at + n * step) % count] - controls[at])
                .find(|way| way.length() > SHORTEST)
                .map_or(glam::DVec2::ZERO, glam::DVec2::normalize)
        };
        for (at, &here) in around.iter().enumerate() {
            let along = run(3 * at, 1) - run(3 * at, count - 1);
            let out = glam::dvec2(along.y, -along.x).normalize_or_zero() * facing;
            let out = Offset::new(out.x, out.y);
            let handles = &mut self.points[here].handles;
            let (column, row) = (here % columns, here / columns);
            if column == 0 {
                handles.left = out;
            }
            if column == columns - 1 {
                handles.right = out;
            }
            if row == 0 {
                handles.top = out;
            }
            if row == rows - 1 {
                handles.bottom = out;
            }
        }
        facing as f32
    }

    /// Sets the ways and the slopes along `axis` of a line of `count` points, `stride` apart from
    /// `first` on. Two points no further than `shortest` apart have no way between them.
    fn slope(&mut self, axis: usize, [first, stride, count]: [usize; 3], shortest: f64) {
        let place = |index: usize| first + index * stride;
        for index in 0..count - 1 {
            let next = self.points[place(index + 1)].at;
            let point = &mut self.points[place(index)];
            let way = (next - point.at).distance();
            point.ways[axis] = if way > shortest { way } else { 0.0 };
        }
        for channel in 0..4 {
            // The way to the next point and how the channel changes over a unit of it.
            let step = |index: usize| {
                let (from, to) = (&self.points[place(index)], &self.points[place(index + 1)]);
                let way = from.ways[axis];
                let change = to.color[channel] - from.color[channel];
                (way, if way > 0.0 { change / way } else { 0.0 })
            };
            let mut slopes: Vec<f64> = (0..count)
                .map(|index| {
                    if index == 0 || index == count - 1 {
                        return 0.0;
                    }
                    let ((back, before), (ahead, after)) = (step(index - 1), step(index));
                    inner_slope(back, before, ahead, after)
                })
                .collect();
            // At an end the curve has no bend beside the point.
            let (first_change, last_change) = (step(0).1, step(count - 2).1);
            if count == 2 {
                slopes.fill(first_change);
            } else {
                slopes[0] = 1.5 * first_change - 0.5 * slopes[1];
                slopes[count - 1] = 1.5 * last_change - 0.5 * slopes[count - 2];
            }
            for (index, slope) in slopes.into_iter().enumerate() {
                self.points[place(index)].slopes[axis][channel] = slope;
            }
        }
    }

    /// The steps along the side of each patch that keep it within the tolerances at `scale` device
    /// pixels for a unit of the draw.
    fn steps(&self, scale: f64, space: GradientColorSpace) -> u32 {
        let rows = self.points.len() / self.columns;
        // A patch of `n` steps takes `n * (2n + 4)` vertices.
        let patches = ((self.columns - 1) * (rows - 1)) as u32;
        let most = f64::from(MAX_VERTICES / patches / 2 + 1).sqrt() as u32 - 1;
        let most = most.min(MAX_STEPS);
        let mut steps = 1.0_f64;
        for row in 0..rows - 1 {
            for column in 0..self.columns - 1 {
                let first = row * self.columns + column;
                let [a, b, c, d] = [
                    first,
                    first + 1,
                    first + self.columns,
                    first + self.columns + 1,
                ]
                .map(|index| &self.points[index]);
                let corner = |point: &GridPoint, across: Offset<f64>, down: Offset<f64>| Corner {
                    value: [point.at.dx, point.at.dy],
                    across: [across.dx, across.dy],
                    down: [down.dx, down.dy],
                };
                let places = control_net([
                    corner(a, a.handles.right, a.handles.bottom),
                    corner(b, b.handles.left, b.handles.bottom),
                    corner(c, c.handles.right, c.handles.top),
                    corner(d, d.handles.left, d.handles.top),
                ]);
                // The handles of a colour, at a third of the way.
                let shade = |point: &GridPoint, across: f64, down: f64| Corner {
                    value: point.color,
                    across: point.slopes[0].map(|slope| slope * across / 3.0),
                    down: point.slopes[1].map(|slope| slope * down / 3.0),
                };
                let colors = control_net([
                    shade(a, a.ways[0], a.ways[1]),
                    shade(b, -a.ways[0], b.ways[1]),
                    shade(c, c.ways[0], -a.ways[1]),
                    shade(d, -c.ways[0], -b.ways[1]),
                ]);
                let column_of = |at: usize| places.map(|row| row[at]);
                let outline = [
                    (row == 0, places[0]),
                    (row + 2 == rows, places[3]),
                    (column == 0, column_of(0)),
                    (column + 2 == self.columns, column_of(3)),
                ];
                let outline = (outline.iter())
                    .filter(|(outer, _)| *outer)
                    .map(|(_, side)| side_bend(side, OUTLINE_TOLERANCE / scale))
                    .fold(0.0, f64::max);
                let wanted = (bend(&places) * scale / PLACE_TOLERANCE)
                    .max(outline * scale / OUTLINE_TOLERANCE)
                    .max(light_bend(&colors, space) / LIGHT_TOLERANCE)
                    .sqrt();
                let cells = extent(&places) * scale / CELL_PIXELS;
                steps = steps.max(wanted.min(cells));
                if steps >= f64::from(most) {
                    return most;
                }
            }
        }
        let taken = steps.ceil() as u32;
        let trial = std::env::var("MESH_STEPS").ok().and_then(|n| n.parse().ok());
        static TOLD: std::sync::Once = std::sync::Once::new();
        TOLD.call_once(|| println!("mesh steps: taken {taken}, trial {trial:?}"));
        trial.unwrap_or(taken)
    }
}

/// The slope at a point between two others that no value beside it overshoots: the harmonic mean of
/// the changes `before` and `after` over the ways `back` and `ahead` (F. N. Fritsch, J. Butland, "A
/// Method for Constructing Local Monotone Piecewise Cubic Interpolants", 1984), and none where the
/// values turn.
fn inner_slope(back: f64, before: f64, ahead: f64, after: f64) -> f64 {
    if before * after <= 0.0 {
        return 0.0;
    }
    let (near, far) = (2.0 * ahead + back, ahead + 2.0 * back);
    (near + far) / (near / before + far / after)
}

/// A corner of a patch: its value, and those of its handles from it.
struct Corner<const N: usize> {
    value: [f64; N],
    across: [f64; N],
    down: [f64; N],
}

/// The sixteen control points of the patch with no twist at the corners `[a, b, c, d]`, by rows.
fn control_net<const N: usize>([a, b, c, d]: [Corner<N>; 4]) -> [[[f64; N]; 4]; 4] {
    let of = |corner: &Corner<N>, across: f64, down: f64| {
        std::array::from_fn(|n| corner.value[n] + across * corner.across[n] + down * corner.down[n])
    };
    let row = |left: &Corner<N>, right: &Corner<N>, down: f64| {
        [
            of(left, 0.0, down),
            of(left, 1.0, down),
            of(right, 1.0, down),
            of(right, 0.0, down),
        ]
    };
    [
        row(&a, &b, 0.0),
        row(&a, &b, 1.0),
        row(&c, &d, 1.0),
        row(&c, &d, 0.0),
    ]
}

/// How far the patch of `net` stands from the two triangles over its corners, at most, to the second
/// order: `n` steps along each side divide it by `n * n`.
///
/// Along a side of a triangle the patch bows by an eighth of its second derivative in that direction,
/// and between the three sides by four thirds of the largest of these. The derivatives, across, down
/// and along the diagonal of a cell, are written as cubic patches of their own, which their control
/// points bound.
fn bend<const N: usize>(net: &[[[f64; N]; 4]; 4]) -> f64 {
    let mut most = 0.0_f64;
    // The control points of `degree + 1` along an axis as those of a cubic: how much of the point
    // before `at`, and of the one at it.
    let raise = |degree: usize, at: usize| match degree {
        // Of two points, the ends.
        1 => [(0, (3 - at) as f64 / 3.0), (1, at as f64 / 3.0)],
        _ => [
            (at.saturating_sub(1), at as f64 / 3.0),
            (at.min(2), (3 - at) as f64 / 3.0),
        ],
    };
    for i in 0..4 {
        for j in 0..4 {
            let (mut across, mut down, mut diagonal) = (0.0, 0.0, 0.0);
            for n in 0..N {
                let over = |row: usize, at: usize| {
                    net[row][at][n] - 2.0 * net[row][at + 1][n] + net[row][at + 2][n]
                };
                let under = |at: usize, column: usize| {
                    net[at][column][n] - 2.0 * net[at + 1][column][n] + net[at + 2][column][n]
                };
                let turn = |row: usize, column: usize| {
                    net[row][column][n] - net[row + 1][column][n] - net[row][column + 1][n]
                        + net[row + 1][column + 1][n]
                };
                let uu: f64 = (raise(1, j).iter().map(|&(at, share)| share * over(i, at))).sum();
                let vv: f64 = (raise(1, i).iter().map(|&(at, share)| share * under(at, j))).sum();
                let uv: f64 = (raise(2, i).iter())
                    .flat_map(|&(row, of)| {
                        raise(2, j).map(|(at, share)| of * share * turn(row, at))
                    })
                    .sum();
                let (uu, vv, uv) = (6.0 * uu, 6.0 * vv, 9.0 * uv);
                across += uu * uu;
                down += vv * vv;
                diagonal += (uu - 2.0 * uv + vv).powi(2);
            }
            most = most.max(across).max(down).max(diagonal);
        }
    }
    most.sqrt() / 6.0
}

/// How far the curve of `side` stands from the line between its ends, at most, to the second order;
/// nothing where its handles stand on that line within `tolerance`, whatever they do along it.
fn side_bend(side: &[[f64; 2]; 4], tolerance: f64) -> f64 {
    let [from, near, far, to] = side.map(glam::DVec2::from);
    let along = (to - from).normalize_or_zero();
    let off = |handle: glam::DVec2| along.perp_dot(handle - from).abs();
    if along != glam::DVec2::ZERO && off(near).max(off(far)) <= tolerance {
        return 0.0;
    }
    let bends = [from - 2.0 * near + far, near - 2.0 * far + to];
    6.0 / 8.0 * bends[0].length().max(bends[1].length())
}

/// How far the light of the colours of `net` stands from the two triangles over the corners of the
/// patch, as [`bend`] counts it, read at five places along each side: the light is no patch of its own.
fn light_bend(net: &[[[f64; 4]; 4]; 4], space: GradientColorSpace) -> f64 {
    const PARTS: usize = 4;
    /// The weights of the control points of a cubic at `at` parts of its way.
    const WEIGHTS: [[f64; 4]; PARTS + 1] = {
        let mut weights = [[0.0; 4]; PARTS + 1];
        let mut at = 0;
        while at <= PARTS {
            let t = at as f64 / PARTS as f64;
            let s = 1.0 - t;
            weights[at] = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
            at += 1;
        }
        weights
    };
    let mix = |points: &[[f64; 4]; 4], weights: &[f64; 4]| -> [f64; 4] {
        std::array::from_fn(|n| (0..4).map(|at| weights[at] * points[at][n]).sum())
    };
    let lights: [[[f64; 4]; PARTS + 1]; PARTS + 1] = {
        let columns: [[[f64; 4]; 4]; PARTS + 1] = WEIGHTS.map(|at| net.map(|row| mix(&row, &at)));
        std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                premultiplied_light(mix(&columns[column], &WEIGHTS[row]), space)
            })
        })
    };
    // Second differences across, down and along the diagonal of a cell.
    let bow = |a: [f64; 4], middle: [f64; 4], b: [f64; 4]| -> f64 {
        (0..4)
            .map(|n| (a[n] - 2.0 * middle[n] + b[n]).powi(2))
            .sum()
    };
    let mut most = 0.0_f64;
    for i in 0..=PARTS {
        for j in 1..PARTS {
            most = most
                .max(bow(lights[i][j - 1], lights[i][j], lights[i][j + 1]))
                .max(bow(lights[j - 1][i], lights[j][i], lights[j + 1][i]));
            if (1..PARTS).contains(&i) {
                most = most.max(bow(
                    lights[i - 1][j + 1],
                    lights[i][j],
                    lights[i + 1][j - 1],
                ));
            }
        }
    }
    most.sqrt() * (PARTS * PARTS) as f64 / 6.0
}

/// The linear light of `color`, as `space` encodes it and multiplied by its alpha, multiplied by its
/// alpha: `premultipliedLight` of `gradient_patches.wgsl`.
fn premultiplied_light([x, y, z, alpha]: [f64; 4], space: GradientColorSpace) -> [f64; 4] {
    let alpha = alpha.min(1.0);
    if alpha <= 1e-6 {
        return [0.0; 4];
    }
    let [x, y, z] = [x, y, z].map(|channel| channel / alpha);
    let [red, green, blue] = match space {
        GradientColorSpace::Srgb => {
            [x, y, z].map(|channel| f64::from(srgb_to_linear(channel as f32)))
        }
        GradientColorSpace::LinearSrgb => [x, y, z],
        GradientColorSpace::Oklab => {
            let long = x + 0.396_337_777_4 * y + 0.215_803_757_3 * z;
            let medium = x - 0.105_561_345_8 * y - 0.063_854_172_8 * z;
            let short = x - 0.089_484_177_5 * y - 1.291_485_548_0 * z;
            let [long, medium, short] = [long, medium, short].map(|cone| cone * cone * cone);
            [
                4.076_741_662_1 * long - 3.307_711_591_3 * medium + 0.230_969_929_2 * short,
                -1.268_438_004_6 * long + 2.609_757_401_1 * medium - 0.341_319_396_5 * short,
                -0.004_196_086_3 * long - 0.703_418_614_7 * medium + 1.707_614_701_0 * short,
            ]
        }
    };
    [red * alpha, green * alpha, blue * alpha, alpha]
}

/// The longer side of the box of `net`.
fn extent(net: &[[[f64; 2]; 4]; 4]) -> f64 {
    let side = |axis: usize| {
        let along = net.iter().flatten().map(|point| point[axis]);
        let (low, high) = along.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), at| {
            (low.min(at), high.max(at))
        });
        high - low
    };
    side(0).max(side(1))
}
