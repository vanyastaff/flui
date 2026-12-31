//! One level of a cube of linear radiance: which way its texels look, and what it holds between
//! them.

use std::{
    f32::consts::{PI, TAU},
    ops::Range,
};

use super::{super::radiance::Equirect, dot};

/// The faces of a cube, in the order `+X -X +Y -Y +Z -Z`.
pub(super) const FACES: usize = 6;

/// Linear RGB radiance, and a part that is always zero: a vector register holds one of them, and what
/// is done to it is done at once.
pub(super) type Radiance = [f32; 4];

/// Six square faces of linear RGB radiance, rows from the top.
pub(super) struct CubeLevel {
    face: u32,
    texels: Vec<Radiance>,
}

impl CubeLevel {
    /// The texels a side of a face has.
    pub(super) fn face(&self) -> u32 {
        self.face
    }

    pub(super) fn texels(&self) -> &[Radiance] {
        &self.texels
    }

    /// The level whose every texel is `radiance` of the direction it looks in.
    pub(super) fn from_directions(face: u32, radiance: impl FnMut([f32; 3]) -> Radiance) -> Self {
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

    /// The texel at `column` and `row` of `face`, or of the face they look through past its edge.
    fn texel(&self, face: usize, column: isize, row: isize) -> Radiance {
        let side = self.face as usize;
        let inside = |at: isize| usize::try_from(at).is_ok_and(|at| at < side);
        let (face, column, row) = if inside(column) && inside(row) {
            (face, column as usize, row as usize)
        } else {
            let on_face = |at: isize| (at as f32 + 0.5) / side as f32 * 2.0 - 1.0;
            let (face, u, v) = face_of(direction_on(face, on_face(column), on_face(row)));
            let texel = |at: f32| (((0.5 + 0.5 * at) * side as f32) as usize).min(side - 1);
            (face, texel(u), texel(v))
        };
        self.texels[(face * side + row) * side + column]
    }
}

/// A level to read between texels: each face stands in a frame of the texels its edges look at, so
/// that a reader finds its four next to each other wherever on the face it looks.
pub(super) struct FramedLevel {
    /// The texels a side of a face has, its frame not counted.
    face: usize,
    /// Faces of `face + 2` texels a side.
    texels: Vec<Radiance>,
}

impl FramedLevel {
    pub(super) fn new(level: &CubeLevel) -> Self {
        let side = level.face as isize;
        let texels = (0..FACES)
            .flat_map(|face| (-1..=side).map(move |row| (face, row)))
            .flat_map(|(face, row)| (-1..=side).map(move |column| level.texel(face, column, row)))
            .collect();
        Self {
            face: level.face as usize,
            texels,
        }
    }

    /// The radiance from `direction`, of any length, between the four texels about it, on whatever
    /// faces they are: no edge shows.
    #[inline]
    pub(super) fn sample(&self, direction: [f32; 3]) -> Radiance {
        let (face, u, v) = face_of(direction);
        // From the centre of the frame's first texel, so never below a half.
        let place = |at: f32| (0.5 + 0.5 * at) * self.face as f32 + 0.5;
        let (x, y) = (place(u), place(v));
        // All a number above zero loses to the conversion is its fraction, and `f32::floor` is a
        // call where the processor is not known to have the instruction.
        let (left, top) = (x as u32, y as u32);
        let side = self.face + 2;
        let at = (face * side + top as usize) * side + left as usize;
        let (above, below) = (
            &self.texels[at..at + 2],
            &self.texels[at + side..at + side + 2],
        );
        blend(
            [above[0], above[1], below[0], below[1]],
            x - left as f32,
            y - top as f32,
        )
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
    texels: Vec<Radiance>,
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
                let mut sum = [0.0_f64; 4];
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
    fn sample(&self, [x, y, z]: [f32; 3]) -> Radiance {
        // From the centre of the texel before the first, so never below a half: the conversion
        // to a whole number is the floor.
        let column = (x.atan2(-z) + PI) / TAU * self.width as f32 + 0.5;
        let row = y.clamp(-1.0, 1.0).acos() / PI * self.height as f32 + 0.5;
        let (left, top) = (column as usize, row as usize);
        let (right, below) = (column - left as f32, row - top as f32);
        let texel = |down: usize, across: usize| {
            let row = (top + down).clamp(1, self.height) - 1;
            // The texel before the first is the last, and the one after the last the first.
            let column = match left + across {
                0 => self.width - 1,
                column if column > self.width => 0,
                column => column - 1,
            };
            self.texels[row * self.width + column]
        };
        let ([near, next], [under, beyond]) =
            ([texel(0, 0), texel(0, 1)], [texel(1, 0), texel(1, 1)]);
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

fn mean(four: [Radiance; 4]) -> Radiance {
    std::array::from_fn(|channel| four.iter().map(|texel| texel[channel]).sum::<f32>() / 4.0)
}

/// The value between `four` texels, the two above first, `right` of the way from left to right and
/// `below` from top to bottom.
fn blend(four: [Radiance; 4], right: f32, below: f32) -> Radiance {
    let [a, b, c, d] = four;
    let [to_a, to_b, to_c, to_d] = [
        (1.0 - right) * (1.0 - below),
        right * (1.0 - below),
        (1.0 - right) * below,
        right * below,
    ];
    std::array::from_fn(|part| a[part] * to_a + b[part] * to_b + c[part] * to_c + d[part] * to_d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A level that holds in each texel the direction it looks in answers every direction with
    /// itself, wherever on a face it looks through: over an edge and at a corner too.
    ///
    /// Red-check: let a texel past the edge of a face be the last one before it.
    /// ```diff
    /// src/scene3d/environment_map/cube.rs
    /// -            let (face, u, v) = face_of(direction_on(face, on_face(column), on_face(row)));
    /// +            let (u, v) = (on_face(column), on_face(row));
    /// ```
    #[test]
    fn a_framed_level_has_no_edge() {
        let level = CubeLevel::from_directions(64, |[x, y, z]| [x, y, z, 0.0]);
        let framed = FramedLevel::new(&level);
        let steps = || (-40..=40).map(|step| step as f32 / 40.0);
        for face in 0..FACES {
            for (u, v) in steps().flat_map(|u| steps().map(move |v| (u, v))) {
                let direction = direction_on(face, u, v);
                let length = dot(direction, direction).sqrt();
                let got = framed.sample(direction);
                for axis in 0..3 {
                    let want = direction[axis] / length;
                    assert!(
                        (got[axis] - want).abs() < 0.013,
                        "face {face} at {u}, {v}, axis {axis}: {} against {want}",
                        got[axis]
                    );
                }
            }
        }
    }
}
