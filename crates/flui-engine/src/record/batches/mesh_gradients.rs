//! A gradient over a grid of coloured points (`Canvas::draw_mesh_gradient`, ADR-0571): its points
//! as `gradient_patches.wgsl` reads them, and how finely the vertex stage cuts its patches.

use std::{iter::zip, ops::Add};

use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::{
    paint::Paint,
    styling::{GradientAlpha, GradientColorSpace, MeshGradient, MeshHandles},
};
use glam::{DVec2, DVec4, Mat3A, Vec3A, Vec4};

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
/// colour, which hardly changes on the way.
const PLACE_TOLERANCE: f64 = 0.5;

/// How far a colour may be off, as sRGB encodes it: half a step of eight bits, the reach of the dither.
/// Where a channel of a saturated colour passes zero between two vertices it is off by a few steps.
const COLOR_TOLERANCE: f64 = 1.0 / 512.0;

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
    // Kept a function: CI's `size` job looks for its name in the counter (ADR-0594).
    #[inline(never)]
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
        let device = |offset: Offset<f64>| linear * DVec2::new(offset.dx, offset.dy);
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
                .map_or(DVec2::ZERO, DVec2::normalize)
        };
        for (at, &here) in around.iter().enumerate() {
            let along = run(3 * at, 1) - run(3 * at, count - 1);
            let out = DVec2::new(along.y, -along.x).normalize_or_zero() * facing;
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
                    value: DVec2::new(point.at.dx, point.at.dy),
                    across: DVec2::new(across.dx, across.dy),
                    down: DVec2::new(down.dx, down.dy),
                };
                let places = control_net([
                    corner(a, a.handles.right, a.handles.bottom),
                    corner(b, b.handles.left, b.handles.bottom),
                    corner(c, c.handles.right, c.handles.top),
                    corner(d, d.handles.left, d.handles.top),
                ]);
                let cells = extent(&places) * scale / CELL_PIXELS;
                if cells <= steps {
                    continue;
                }
                // The handles of a colour, at a third of the way.
                let shade = |point: &GridPoint, across: f64, down: f64| Corner {
                    value: DVec4::from(point.color).as_vec4(),
                    across: (DVec4::from(point.slopes[0]) * across / 3.0).as_vec4(),
                    down: (DVec4::from(point.slopes[1]) * down / 3.0).as_vec4(),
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
                let enough = (steps * steps * COLOR_TOLERANCE) as f32;
                let wanted = (bend(&places) * scale / PLACE_TOLERANCE)
                    .max(outline * scale / OUTLINE_TOLERANCE)
                    .max(f64::from(color_bend(&colors, space, enough)) / COLOR_TOLERANCE)
                    .sqrt();
                steps = steps.max(wanted.min(cells));
                if steps >= f64::from(most) {
                    return most;
                }
            }
        }
        steps.ceil() as u32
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
struct Corner<V> {
    value: V,
    across: V,
    down: V,
}

/// The sixteen control points of the patch with no twist at the corners `[a, b, c, d]`, by rows.
fn control_net<V: Copy + Add<Output = V>>([a, b, c, d]: [Corner<V>; 4]) -> [[V; 4]; 4] {
    let side = |left: &Corner<V>, right: &Corner<V>| {
        [
            left.value,
            left.value + left.across,
            right.value + right.across,
            right.value,
        ]
    };
    let inner = |left: &Corner<V>, right: &Corner<V>| {
        let [from, near, far, to] = side(left, right);
        [
            from + left.down,
            near + left.down,
            far + right.down,
            to + right.down,
        ]
    };
    [side(&a, &b), inner(&a, &b), inner(&c, &d), side(&c, &d)]
}

/// How far the patch of `net` stands from the two triangles over its corners, at most, to the second
/// order: `n` steps along each side divide it by `n * n`.
///
/// Along a side of a triangle the patch bows by an eighth of its second derivative in that direction,
/// and between the three sides by four thirds of the largest of these. The derivatives, across, down
/// and along the diagonal of a cell, are written as cubic patches of their own, which their control
/// points bound.
fn bend(net: &[[DVec2; 4]; 4]) -> f64 {
    // The control points of a curve of two or three as those of a cubic.
    let of_two = |a: DVec2, b: DVec2| [a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b];
    let of_three =
        |a: DVec2, b: DVec2, c: DVec2| [a, b.lerp(a, 1.0 / 3.0), b.lerp(c, 1.0 / 3.0), c];
    let bows = |[a, b, c, d]: [DVec2; 4]| of_two(a - 2.0 * b + c, b - 2.0 * c + d);
    let across = net.map(bows);
    // By columns.
    let down: [[DVec2; 4]; 4] = std::array::from_fn(|column| bows(net.map(|row| row[column])));
    let turn = |row: usize, column: usize| {
        net[row][column] - net[row + 1][column] - net[row][column + 1] + net[row + 1][column + 1]
    };
    let turns: [[DVec2; 4]; 3] =
        std::array::from_fn(|row| of_three(turn(row, 0), turn(row, 1), turn(row, 2)));
    let mut most = 0.0_f64;
    for column in 0..4 {
        let twist = of_three(turns[0][column], turns[1][column], turns[2][column]);
        for row in 0..4 {
            let (across, down) = (6.0 * across[row][column], 6.0 * down[column][row]);
            most = most
                .max(across.length_squared())
                .max(down.length_squared())
                .max((across - 18.0 * twist[row] + down).length_squared());
        }
    }
    most.sqrt() / 6.0
}

/// How far the curve of `side` stands from the line between its ends, at most, to the second order;
/// nothing where its handles stand on that line within `tolerance`, whatever they do along it.
fn side_bend(&[from, near, far, to]: &[DVec2; 4], tolerance: f64) -> f64 {
    let along = (to - from).normalize_or_zero();
    let off = |handle: DVec2| along.perp_dot(handle - from).abs();
    if along != DVec2::ZERO && off(near).max(off(far)) <= tolerance {
        return 0.0;
    }
    let bends = [from - 2.0 * near + far, near - 2.0 * far + to];
    6.0 / 8.0 * bends[0].length().max(bends[1].length())
}

/// How far the colours of `net`, mixed as linear light, stand from the two triangles over the corners of
/// the patch once they are encoded, as [`bend`] counts it; or `enough`, where that is no less.
///
/// The light is no patch of its own, so it is read at five places along each side.
fn color_bend(net: &[[Vec4; 4]; 4], space: GradientColorSpace, enough: f32) -> f32 {
    let mix = |points: [Vec4; 4], weights: [f32; 4]| -> Vec4 {
        zip(points, weights)
            .map(|(point, weight)| point * weight)
            .sum()
    };
    let columns = CURVE_WEIGHTS.map(|weights| net.map(|row| mix(row, weights)));
    let lights = CURVE_WEIGHTS
        .map(|weights| columns.map(|column| premultiplied_light(mix(column, weights), space)));
    // Each line of places across and down, and the diagonals of the cells between them.
    let lines = || (0..=PARTS).flat_map(|at| [lights[at], lights.map(|row| row[at])]);
    let diagonals = || {
        (1..PARTS * PARTS)
            .filter(|at| at % PARTS != 0 && at / PARTS != 0)
            .map(|at| {
                let (row, column) = (at / PARTS, at % PARTS);
                Bow::of([
                    lights[row - 1][column + 1],
                    lights[row][column],
                    lights[row + 1][column - 1],
                ])
            })
    };
    let bound = PARTS as f32 * PARTS as f32 / 6.0;

    // Most patches of a mesh of many bend little: the largest change of each channel where the encoding
    // is the steepest is enough to tell.
    let largest = (lines().flat_map(line_bows).chain(diagonals()))
        .fold(Vec4::ZERO, |most, bow| most.max(bow.change.abs()));
    let least = (lights.iter().flatten()).fold(Vec4::ONE, |least, light| {
        least.min(light.abs() / light.w.max(1e-6))
    });
    if bound * encoded(largest, least).length() <= enough {
        return enough;
    }
    let square = (lines().flat_map(line_bows).chain(diagonals()))
        .map(|bow| encoded(bow.change, bow.at).length_squared())
        .fold(0.0, f32::max);
    enough.max(bound * square.sqrt())
}

/// The parts of a side between the places [`color_bend`] reads.
const PARTS: usize = 4;

/// The weights of the control points of a cubic at each of those places.
const CURVE_WEIGHTS: [[f32; 4]; PARTS + 1] = {
    let mut weights = [[0.0; 4]; PARTS + 1];
    let mut at = 0;
    while at <= PARTS {
        let t = at as f32 / PARTS as f32;
        let s = 1.0 - t;
        weights[at] = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
        at += 1;
    }
    weights
};

fn second_difference([before, here, after]: [Vec4; 3]) -> Vec4 {
    before - 2.0 * here + after
}

/// How the light bows at a place of a line.
#[derive(Clone, Copy)]
struct Bow {
    /// The second difference of the light.
    change: Vec4,
    /// The colour about the place, its alpha taken out.
    at: Vec4,
}

impl Bow {
    fn of(around: [Vec4; 3]) -> Self {
        Self::about(second_difference(around), around)
    }

    fn about(change: Vec4, around: [Vec4; 3]) -> Self {
        let sum: Vec4 = around.into_iter().map(Vec4::abs).sum();
        let at = sum / sum.w.max(1e-6);
        Self { change, at }
    }
}

/// How the light of a line bows at its places. A colour that levels off at a point bends the most
/// there, so the two ends go on as the places beside them do.
fn line_bows([first, before, middle, after, last]: [Vec4; PARTS + 1]) -> [Bow; PARTS + 1] {
    let near = Bow::of([first, before, middle]);
    let inner = Bow::of([before, middle, after]);
    let far = Bow::of([middle, after, last]);
    let onward = |bow: Bow| 2.0 * bow.change - inner.change;
    [
        Bow::about(onward(near), [first, first, before]),
        near,
        inner,
        far,
        Bow::about(onward(far), [after, last, last]),
    ]
}

/// `change`, a small one of the light of the colour `at`, once it is encoded.
///
/// The slope is that of `linear_to_srgb` within a tenth, by a square root in place of the power.
fn encoded(change: Vec4, at: Vec4) -> Vec4 {
    let root = Vec4::from_array(at.to_array().map(f32::sqrt));
    let flat = (0.474 * at + 1.834 * root - 0.033).max(Vec4::splat(1.0 / 12.92));
    change / flat.with_w(1.0)
}

/// The linear light of `color`, as `space` encodes it and multiplied by its alpha, multiplied by its
/// alpha: `premultipliedLight` of `gradient_patches.wgsl`, near enough to count steps by.
fn premultiplied_light(color: Vec4, space: GradientColorSpace) -> Vec4 {
    let alpha = color.w.min(1.0);
    if alpha <= 1e-6 {
        return Vec4::ZERO;
    }
    let straight = Vec3A::from_vec4(color) / alpha;
    let light = match space {
        // The transfer curve as a cubic, within a hundredth.
        GradientColorSpace::Srgb => {
            let far = straight.abs();
            straight * (far * (far * 0.305_306_01 + 0.682_171_1) + 0.012_522_878)
        }
        GradientColorSpace::LinearSrgb => straight,
        GradientColorSpace::Oklab => {
            let cones = TO_CONES * straight;
            FROM_CONES * (cones * cones * cones)
        }
    };
    (light * alpha).extend(alpha)
}

/// Oklab to the cube roots of the cone responses, and the responses to linear sRGB, by columns
/// (`oklabToLinearSrgb` of `gradients/stops.wgsl`).
const TO_CONES: Mat3A = Mat3A::from_cols(
    Vec3A::ONE,
    Vec3A::new(0.396_337_78, -0.105_561_346, -0.089_484_18),
    Vec3A::new(0.215_803_76, -0.063_854_17, -1.291_485_5),
);
const FROM_CONES: Mat3A = Mat3A::from_cols(
    Vec3A::new(4.076_741_7, -1.268_438, -0.004_196_086_3),
    Vec3A::new(-3.307_711_6, 2.609_757_4, -0.703_418_6),
    Vec3A::new(0.230_969_94, -0.341_319_4, 1.707_614_7),
);

/// The longer side of the box of `net`.
fn extent(net: &[[DVec2; 4]; 4]) -> f64 {
    let points = || net.iter().flatten().copied();
    let low = points().fold(DVec2::INFINITY, DVec2::min);
    let high = points().fold(DVec2::NEG_INFINITY, DVec2::max);
    (high - low).max_element()
}
