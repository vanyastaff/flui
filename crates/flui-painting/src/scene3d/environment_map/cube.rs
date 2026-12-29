//! One level of a cube of linear radiance: which way its texels look, and what it holds between
//! them.

use std::{
    f32::consts::{PI, TAU},
    ops::Range,
};

use super::{super::radiance::Equirect, dot};

/// The faces of a cube, in the order `+X -X +Y -Y +Z -Z`.
pub(super) const FACES: usize = 6;

/// Six square faces of linear RGB radiance, rows from the top.
pub(super) struct CubeLevel {
    face: u32,
    texels: Vec<[f32; 3]>,
}

impl CubeLevel {
    /// The texels a side of a face has.
    pub(super) fn face(&self) -> u32 {
        self.face
    }

    pub(super) fn texels(&self) -> &[[f32; 3]] {
        &self.texels
    }

    /// The level whose every texel is `radiance` of the direction it looks in.
    pub(super) fn from_directions(face: u32, radiance: impl FnMut([f32; 3]) -> [f32; 3]) -> Self {
        let texels = (0..FACES * (face * face) as usize)
            .map(|index| texel_direction(face, index))
            .map(radiance)
            .collect();
        Self { face, texels }
    }

    /// `equirect` with faces of `face` texels.
    pub(super) fn from_equirect(equirect: &Equirect<'_>, face: u32) -> Self {
        let panorama = Panorama::new(equirect, 4 * face as usize);
        Self::from_directions(face, |direction| panorama.sample(direction))
    }

    /// The level with half the texels a side, each the mean of four.
    pub(super) fn halved(&self) -> Self {
        let face = self.face / 2;
        let (half, whole) = (face as usize, self.face as usize);
        let mut texels = Vec::with_capacity(FACES * half * half);
        for side in self.texels.chunks_exact(whole * whole) {
            for row in 0..half {
                for column in 0..half {
                    let at = 2 * (row * whole + column);
                    let four = [
                        side[at],
                        side[at + 1],
                        side[at + whole],
                        side[at + whole + 1],
                    ];
                    texels.push(mean(four));
                }
            }
        }
        Self { face, texels }
    }

    /// The radiance from `direction`, of any length, between the four texels about it. A texel past
    /// the edge of a face is the one of the next face it looks through, so no edge shows.
    pub(super) fn sample(&self, direction: [f32; 3]) -> [f32; 3] {
        let (face, u, v) = face_of(direction);
        let side = self.face as f32;
        let place = |at: f32| f32::midpoint(at, 1.0) * side - 0.5;
        let (x, y) = (place(u), place(v));
        let (left, top) = (x.floor(), y.floor());
        let (right, below) = (x - left, y - top);
        let weights = [
            (0.0, 0.0, (1.0 - right) * (1.0 - below)),
            (1.0, 0.0, right * (1.0 - below)),
            (0.0, 1.0, (1.0 - right) * below),
            (1.0, 1.0, right * below),
        ];
        let mut sum = [0.0_f32; 3];
        for (across, down, weight) in weights {
            let texel = self.texel(face, left + across, top + down);
            for (sum, value) in sum.iter_mut().zip(texel) {
                *sum += value * weight;
            }
        }
        sum
    }

    /// The texel at `column` and `row` of `face`, or of the face they look through past its edge.
    fn texel(&self, face: usize, column: f32, row: f32) -> [f32; 3] {
        let side = self.face as f32;
        let inside = |at: f32| (0.0..side).contains(&at);
        let (face, column, row) = if inside(column) && inside(row) {
            (face, column, row)
        } else {
            let on_face = |at: f32| (at + 0.5) / side * 2.0 - 1.0;
            let (face, u, v) = face_of(direction_on(face, on_face(column), on_face(row)));
            let texel = |at: f32| {
                (f32::midpoint(at, 1.0) * side)
                    .floor()
                    .clamp(0.0, side - 1.0)
            };
            (face, texel(u), texel(v))
        };
        let side = self.face as usize;
        self.texels[(face * side + row as usize) * side + column as usize]
    }
}

/// The unit direction the texel `index` of a level with faces of `face` texels looks in.
pub(super) fn texel_direction(face: u32, index: usize) -> [f32; 3] {
    let (side, u, v) = texel_place(face, index);
    let direction = direction_on(side, u, v);
    let length = dot(direction, direction).sqrt();
    direction.map(|axis| axis / length)
}

/// The solid angle that texel covers, near enough: its area seen from the centre.
pub(super) fn texel_solid_angle(face: u32, index: usize) -> f32 {
    let (_, u, v) = texel_place(face, index);
    let side = 2.0 / face as f32;
    side * side / (1.0 + u * u + v * v).powf(1.5)
}

/// The face of the texel `index`, and where on it the texel's centre is, from -1 to 1.
fn texel_place(face: u32, index: usize) -> (usize, f32, f32) {
    let side = face as usize;
    let at = |texel: usize| (texel as f32 + 0.5) / face as f32 * 2.0 - 1.0;
    let (row, column) = (index / side, index % side);
    (row / side, at(column), at(row % side))
}

/// Where the point `(u, v)` of a face is, `u` to its right and `v` down, as every graphics API
/// lays the faces of a cube texture out.
fn direction_on(face: usize, u: f32, v: f32) -> [f32; 3] {
    match face {
        0 => [1.0, -v, -u],
        1 => [-1.0, -v, u],
        2 => [u, 1.0, v],
        3 => [u, -1.0, -v],
        4 => [u, -v, 1.0],
        _ => [-u, -v, -1.0],
    }
}

/// The face `direction` looks through, and where on it: [`direction_on`] undone.
fn face_of([x, y, z]: [f32; 3]) -> (usize, f32, f32) {
    let (across, up, along) = (x.abs(), y.abs(), z.abs());
    if across >= up && across >= along {
        let face = usize::from(x < 0.0);
        (face, -z / x, -y / across)
    } else if up >= along {
        let face = 2 + usize::from(y < 0.0);
        (face, x / up, z / y)
    } else {
        let face = 4 + usize::from(z < 0.0);
        (face, x / z, -y / along)
    }
}

/// An equirectangular image no wider than the cube made of it reads, its pixels averaged. What a
/// pixel holds below zero counts as none, so it takes nothing from its neighbours.
struct Panorama {
    width: usize,
    height: usize,
    texels: Vec<[f32; 3]>,
}

impl Panorama {
    fn new(equirect: &Equirect<'_>, most: usize) -> Self {
        let width = equirect.width.min(most);
        let height = equirect.height.min(most / 2);
        let mut texels = Vec::with_capacity(width * height);
        for row in 0..height {
            let rows = span(row, height, equirect.height);
            for column in 0..width {
                let columns = span(column, width, equirect.width);
                let count = (rows.len() * columns.len()) as f64;
                let mut sum = [0.0_f64; 3];
                for row in rows.clone() {
                    for column in columns.clone() {
                        for (sum, value) in sum.iter_mut().zip(equirect.at(row, column)) {
                            *sum += value.max(0.0);
                        }
                    }
                }
                #[expect(clippy::cast_possible_truncation, reason = "radiance is kept as f32")]
                texels.push(sum.map(|sum| (sum / count) as f32));
            }
        }
        Self {
            width,
            height,
            texels,
        }
    }

    /// The radiance from the unit `direction`, between the four texels about it: round the image
    /// from side to side, and no further than its first and last rows.
    fn sample(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        let column = (x.atan2(-z) + PI) / TAU * self.width as f32 - 0.5;
        let row = y.clamp(-1.0, 1.0).acos() / PI * self.height as f32 - 0.5;
        let (left, top) = (column.floor(), row.floor());
        let (right, below) = (column - left, row - top);
        let last = self.height as f32 - 1.0;
        let texel = |down: f32, across: f32| {
            let row = (top + down).clamp(0.0, last) as usize;
            let column = (left + across).rem_euclid(self.width as f32) as usize;
            self.texels[row * self.width + column.min(self.width - 1)]
        };
        let ([near, next], [under, beyond]) = (
            [texel(0.0, 0.0), texel(0.0, 1.0)],
            [texel(1.0, 0.0), texel(1.0, 1.0)],
        );
        std::array::from_fn(|channel| {
            let above = near[channel] + (next[channel] - near[channel]) * right;
            let under = under[channel] + (beyond[channel] - under[channel]) * right;
            above + (under - above) * below
        })
    }
}

/// The pixels of a side of `pixels` that the `index`th of `texels` averages. Counted in 64 bits:
/// the product passes 32 for an image millions of pixels wide.
fn span(index: usize, texels: usize, pixels: usize) -> Range<usize> {
    let start = |index: usize| (index as u64 * pixels as u64 / texels as u64) as usize;
    start(index)..start(index + 1)
}

fn mean(four: [[f32; 3]; 4]) -> [f32; 3] {
    std::array::from_fn(|channel| four.iter().map(|texel| texel[channel]).sum::<f32>() / 4.0)
}
