//! The transform a draw uses and where the device grid lies under it (ADR-0425 §1, §3).
//!
//! A [`Ctm`] holds the matrix a draw is mapped by and its [`Grid`], the frame content edges
//! fit in. The two change together: [`Ctm::concat`] is the only writer of either, so no
//! caller can move the matrix and leave the grid behind. The grid is derived from the motion
//! each matrix states ([`TransformMotion`]): a matrix at rest is part of the rest frame, and a
//! moving translation is carried in whole device pixels, so the number an edge fits from has the
//! same bits in every frame of the motion.

use flui_layer::TransformMotion;

use crate::record::pixel_shift::split_translation;

/// How far below a half a content edge still rounds up: 1/512 of a device pixel.
///
/// Two expressions of one edge (`scale × (a + b)` beside `scale × a + scale × b`) can differ
/// in their last bit, and at a ratio of 1.5 every odd logical coordinate is a half in device
/// pixels: a tie decided by a last bit puts two edges a pixel apart. The reach moves the
/// unstable point from the half, which layout produces, to `0.5 - 1/512`, which it does not.
/// It exceeds what two `f64` chains of a frame can differ by and stays below the step of an
/// `f32` at 16 384 pixels (ADR-0425 §1).
const TIE_REACH: f64 = 1.0 / 512.0;

/// The steps of a device pixel a chunk's translation settles on ([`Ctm::settled`]): 2^20.
///
/// A step holds the last bits two `f64` sums that name one place differ by, 2^-29 of a pixel at
/// the farthest translation a recording is kept at. It is no wider than that needs: a fit under
/// the settled translation and one under the exact translation, two chunks' of one edge or a
/// clip's above a chunk, land a pixel apart where the half step carries the edge across the point
/// [`fit`] turns at.
const SETTLED_PARTS: f64 = 1_048_576.0;

/// The magnitude from which every `f64` stands on the lattice of [`SETTLED_PARTS`], 2^32: neighbours
/// lie 2^-20 apart there, and the product with the steps could overflow far beyond it.
const ON_THE_LATTICE: f64 = 4_294_967_296.0;

/// A device coordinate on its boundary: the nearest one; from [`TIE_REACH`] below a half
/// upward, the next one. NaN stays NaN and infinities stay infinite.
pub(crate) fn fit(x: f64) -> f64 {
    let floor = x.floor();
    if x - floor >= 0.5 - TIE_REACH {
        floor + 1.0
    } else {
        floor
    }
}

/// Scale and offset of a transform that is a translation plus a positive axis-aligned scale:
/// a local `x` lands on `scale × x + offset` on each axis.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ScaleOffset {
    scale: [f64; 2],
    offset: [f64; 2],
}

impl ScaleOffset {
    const IDENTITY: Self = Self {
        scale: [1.0, 1.0],
        offset: [0.0, 0.0],
    };

    /// `matrix` as a scale and an offset, or `None` when it rotates, skews, reflects,
    /// projects, mixes in its third axis or holds a value that is not finite.
    fn of(matrix: &glam::DMat4) -> Option<Self> {
        let m = matrix.to_cols_array();
        let planar = [m[1], m[2], m[3], m[4], m[6], m[7], m[8], m[9], m[11], m[14]]
            .iter()
            .all(|&value| value == 0.0)
            && m[15] == 1.0;
        let finite = [m[0], m[5], m[10], m[12], m[13]]
            .iter()
            .all(|value| value.is_finite());
        (planar && finite && m[0] > 0.0 && m[5] > 0.0).then_some(Self {
            scale: [m[0], m[5]],
            offset: [m[12], m[13]],
        })
    }

    /// The translation of `matrix` when it is a pure, finite translation in the plane.
    fn translation_of(matrix: &glam::DMat4) -> Option<[f64; 2]> {
        Self::of(matrix)
            .filter(|map| map.scale == [1.0, 1.0] && matrix.z_axis.z == 1.0)
            .map(|map| map.offset)
    }

    /// `self` after `inner`: a local `x` of `inner`'s space lands on
    /// `self.scale × (inner.scale × x + inner.offset) + self.offset`.
    fn then(self, inner: Self) -> Self {
        Self {
            scale: [
                self.scale[0] * inner.scale[0],
                self.scale[1] * inner.scale[1],
            ],
            offset: [
                self.scale[0] * inner.offset[0] + self.offset[0],
                self.scale[1] * inner.offset[1] + self.offset[1],
            ],
        }
    }
}

/// Where the device grid lies under a draw.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grid {
    /// The rest frame is `rest`: a local edge maps onto a device edge. `carry` is the whole
    /// device pixels the moving translations above add, which the drawing matrix holds too.
    Direct { rest: ScaleOffset, carry: [f64; 2] },
    /// No pixel edge lines up: the rest frame rotates, skews, reflects or projects, a matrix
    /// is not finite, or a moving matrix above scales or rotates, whose rest frame is not
    /// built yet.
    Off,
}

/// The transform a draw uses and where the device grid lies under it.
///
/// The fields are private to this module, so the matrix and the grid change only together.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ctm {
    draw: glam::DMat4,
    grid: Grid,
}

const _: () = assert!(std::mem::size_of::<Ctm>() <= std::mem::size_of::<glam::DMat4>() + 56);

/// Which grid a draw is under, as a recording key reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum GridKind {
    /// Content edges fit in the rest frame.
    Direct,
    /// Content is drawn at its true matrix.
    Off,
}

/// A `Direct` grid split into whole pixels and a fraction: a local coordinate `x` on an axis
/// lands on `whole + fit(scale × x + fraction)`. `whole` holds the carried pixels and the
/// floor of the rest frame's offset; `fraction` is what the offset holds below a pixel, the
/// same bits in every frame of a motion and for every caller.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PixelFrame {
    scale: [f64; 2],
    whole: [f64; 2],
    fraction: [f64; 2],
}

impl PixelFrame {
    /// The device scale of each axis.
    pub(crate) const fn scale(&self) -> [f64; 2] {
        self.scale
    }

    /// The whole device pixels of the frame's origin on each axis.
    pub(crate) const fn whole(&self) -> [f64; 2] {
        self.whole
    }

    /// The fraction of a device pixel the rest frame's offset holds on each axis, in `[0, 1)`.
    pub(crate) const fn fraction(&self) -> [f64; 2] {
        self.fraction
    }

    /// The device boundary the local coordinate `x` on `axis` (0 for x, 1 for y) fits to.
    pub(crate) fn fit(&self, axis: usize, x: f64) -> f64 {
        self.whole[axis] + fit(self.scale[axis] * x + self.fraction[axis])
    }
}

impl Ctm {
    /// The identity, at rest: the grid of the root target.
    pub(crate) const IDENTITY: Self = Self {
        draw: glam::DMat4::IDENTITY,
        grid: Grid::Direct {
            rest: ScaleOffset::IDENTITY,
            carry: [0.0, 0.0],
        },
    };

    /// Post-multiplies `matrix` with its motion and derives the grid (ADR-0425 §3):
    ///
    /// - at rest, a translation plus a positive axis-aligned scale joins the rest frame;
    /// - at rest, any other matrix turns the grid off;
    /// - moving, a pure translation keeps the rest frame and adds its fitted device image to
    ///   the carry, which the drawing matrix takes in place of the fractional one;
    /// - moving, any other matrix turns the grid off and is drawn as it is.
    ///
    /// Under an `Off` grid every matrix is drawn as it is.
    pub(crate) fn concat(&mut self, matrix: &glam::DMat4, motion: TransformMotion) {
        let Grid::Direct { rest, carry } = self.grid else {
            self.draw *= *matrix;
            return;
        };
        match motion {
            TransformMotion::AtRest => {
                self.draw *= *matrix;
                self.grid = match ScaleOffset::of(matrix) {
                    Some(inner) => Grid::Direct {
                        rest: rest.then(inner),
                        carry,
                    },
                    None => Grid::Off,
                };
            }
            TransformMotion::Moving => {
                if let Some(translation) = ScaleOffset::translation_of(matrix) {
                    let step = [
                        fit(rest.scale[0] * translation[0]),
                        fit(rest.scale[1] * translation[1]),
                    ];
                    self.draw.w_axis.x += step[0];
                    self.draw.w_axis.y += step[1];
                    self.grid = Grid::Direct {
                        rest,
                        carry: [carry[0] + step[0], carry[1] + step[1]],
                    };
                } else {
                    self.draw *= *matrix;
                    self.grid = Grid::Off;
                }
            }
        }
    }

    /// [`Self::concat`] of a translation in the plane at rest, which every boundary of a scene is
    /// placed by: the same numbers, without the product of two matrices.
    pub(crate) fn translate(&mut self, offset: [f64; 2]) {
        let [x, y] = offset;
        if !(x.is_finite() && y.is_finite()) {
            let matrix = glam::DMat4::from_translation(glam::dvec3(x, y, 0.0));
            self.concat(&matrix, TransformMotion::AtRest);
            return;
        }
        let m = &mut self.draw;
        m.w_axis = m.x_axis * x + m.y_axis * y + m.w_axis;
        if let Grid::Direct { rest, .. } = &mut self.grid {
            *rest = rest.then(ScaleOffset {
                offset,
                ..ScaleOffset::IDENTITY
            });
        }
    }

    /// Post-multiplies `to_texels`, which takes a picture to an offscreen that is resampled on its
    /// way to the screen: no texel of it is a pixel, so the grid is off whatever the matrix, a pure
    /// translation included.
    pub(crate) fn concat_resampled(&mut self, to_texels: &glam::DMat4) {
        self.draw *= *to_texels;
        self.grid = Grid::Off;
    }

    /// `self` with its translation on the [`SETTLED_PARTS`] lattice, the matrix and the grid
    /// alike: what a chunk is recorded and keyed under. A transform that is not affine, whose
    /// translation is divided by a depth, stays as it is.
    ///
    /// The steps of the lattice repeat in every pixel, so a move by whole pixels keeps the
    /// fraction's bits, which the composed translation does not where the scale, its inverse or an
    /// offset has no finite binary form. An offset at [`ON_THE_LATTICE`] or past it stays as it is.
    pub(crate) fn settled(self) -> Self {
        let m = self.draw.to_cols_array();
        if m[3] != 0.0 || m[7] != 0.0 || m[11] != 0.0 || m[15] != 1.0 {
            return self;
        }
        let settle = |x: f64| {
            if x.abs() < ON_THE_LATTICE {
                (x * SETTLED_PARTS + 0.5).floor() / SETTLED_PARTS
            } else {
                x
            }
        };
        let mut settled = self;
        let offset = if let Grid::Direct { rest, carry } = &mut settled.grid {
            rest.offset = [settle(rest.offset[0]), settle(rest.offset[1])];
            [rest.offset[0] + carry[0], rest.offset[1] + carry[1]]
        } else {
            [settle(m[12]), settle(m[13])]
        };
        settled.draw.w_axis.x = offset[0];
        settled.draw.w_axis.y = offset[1];
        settled
    }

    /// The matrix a draw is mapped by: the composed transform, with each moving translation
    /// replaced by the whole device pixels it carries.
    pub(crate) const fn draw(&self) -> &glam::DMat4 {
        &self.draw
    }

    /// Which grid the draw is under.
    #[cfg(test)]
    pub(crate) const fn grid_kind(&self) -> GridKind {
        match self.grid {
            Grid::Direct { .. } => GridKind::Direct,
            Grid::Off => GridKind::Off,
        }
    }

    /// The `Direct` grid split into whole pixels and a fraction; `None` under `Off` and for a
    /// rest frame whose offset is not finite.
    pub(crate) fn pixel_frame(&self) -> Option<PixelFrame> {
        let Grid::Direct { rest, carry } = self.grid else {
            return None;
        };
        let (x, y) = (
            split_translation(rest.offset[0]),
            split_translation(rest.offset[1]),
        );
        let frame = PixelFrame {
            scale: rest.scale,
            whole: [carry[0] + x.0, carry[1] + y.0],
            fraction: [x.1, y.1],
        };
        let [[sx, sy], [wx, wy], [fx, fy]] = [frame.scale, frame.whole, frame.fraction];
        let finite = [sx, sy, wx, wy, fx, fy].iter().all(|x| x.is_finite());
        finite.then_some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::{Ctm, GridKind, ON_THE_LATTICE, PixelFrame, TIE_REACH, TransformMotion, fit};

    fn translation(x: f64, y: f64) -> glam::DMat4 {
        glam::DMat4::from_translation(glam::dvec3(x, y, 0.0))
    }

    fn scale(x: f64, y: f64) -> glam::DMat4 {
        glam::DMat4::from_scale(glam::dvec3(x, y, 1.0))
    }

    fn frame(ctm: &Ctm) -> PixelFrame {
        ctm.pixel_frame().expect("a Direct grid splits")
    }

    /// A translation at rest leaves the numbers [`Ctm::concat`] of its matrix leaves, under every
    /// grid and where the offset is not finite.
    ///
    /// Red-check: leave the scale above out of the offset.
    /// ```diff
    /// src/record/ctm.rs
    /// -        m.w_axis = m.x_axis * x + m.y_axis * y + m.w_axis;
    /// +        m.w_axis += glam::dvec4(x, y, 0.0, 0.0);
    /// ```
    #[test]
    fn a_translation_is_the_concat_of_its_matrix() {
        let mut perspective = scale(2.0, 2.0);
        perspective.x_axis.w = 0.001;
        let mut moving = Ctm::IDENTITY;
        moving.concat(&translation(0.4, -1.1), TransformMotion::Moving);
        let mut above = vec![Ctm::IDENTITY, moving];
        for matrix in [
            scale(1.5, 1.1),
            glam::DMat4::from_rotation_z(0.3),
            perspective,
        ] {
            let mut ctm = moving;
            ctm.concat(&matrix, TransformMotion::AtRest);
            above.push(ctm);
        }
        for (case, ctm) in above.into_iter().enumerate() {
            for [x, y] in [
                [0.1, 3.7],
                [-250.3, 1e6],
                [f64::NAN, 0.0],
                [0.0, f64::INFINITY],
            ] {
                let (mut placed, mut product) = (ctm, ctm);
                placed.translate([x, y]);
                product.concat(&translation(x, y), TransformMotion::AtRest);
                let name = format!("case {case} by {x}, {y}");
                assert_eq!(placed.grid, product.grid, "{name}");
                let numbers = |ctm: &Ctm| ctm.draw.to_cols_array().map(|n| n.to_string());
                assert_eq!(numbers(&placed), numbers(&product), "{name}");
            }
        }
    }

    /// The translation of a transform with a depth is divided by it, so no lattice holds it.
    #[test]
    fn a_perspective_keeps_its_translation_where_it_is() {
        let mut matrix = translation(0.1, 0.3);
        assert_ne!(
            placed_by(matrix).settled().draw,
            matrix,
            "a flat one settles"
        );
        matrix.x_axis.w = 0.001;
        assert_eq!(placed_by(matrix).settled().draw, matrix);

        fn placed_by(matrix: glam::DMat4) -> Ctm {
            let mut ctm = Ctm::IDENTITY;
            ctm.concat(&matrix, TransformMotion::AtRest);
            ctm
        }
    }

    /// One row per cell of ADR-0425 §3's table that names no `Carried` grid, and a save and a
    /// restore around a moving translation: the grid each push leaves, the matrix a draw is
    /// mapped by, and the carry a moving translation adds in whole device pixels.
    #[test]
    fn a_grid_follows_the_rest_frame() {
        // At rest, a translation plus a positive scale under Direct: `rest ∘ m`, carry kept.
        let mut ctm = Ctm::IDENTITY;
        ctm.concat(&scale(1.5, 1.5), TransformMotion::AtRest);
        ctm.concat(&translation(2.25, 0.5), TransformMotion::AtRest);
        let placed = frame(&ctm);
        assert_eq!(
            placed.scale(),
            [1.5, 1.5],
            "at rest: the scale joins the rest frame"
        );
        assert_eq!(
            placed.whole(),
            [3.0, 0.0],
            "at rest: 1.5 × 2.25 = 3.375 has 3 whole pixels"
        );
        assert_eq!(
            placed.fraction(),
            [0.375, 0.75],
            "at rest: the fraction is the offset's"
        );

        // At rest, any other matrix under Direct: Off.
        let mut rotated = ctm;
        rotated.concat(
            &glam::DMat4::from_rotation_z(std::f64::consts::FRAC_PI_4),
            TransformMotion::AtRest,
        );
        assert_eq!(
            rotated.grid_kind(),
            GridKind::Off,
            "at rest: a rotation turns it off"
        );
        let mut reflected = ctm;
        reflected.concat(&scale(-1.0, 1.0), TransformMotion::AtRest);
        assert_eq!(
            reflected.grid_kind(),
            GridKind::Off,
            "at rest: a reflection"
        );
        let mut projected = ctm;
        let mut perspective = glam::DMat4::IDENTITY;
        perspective.x_axis.w = 0.001;
        projected.concat(&perspective, TransformMotion::AtRest);
        assert_eq!(
            projected.grid_kind(),
            GridKind::Off,
            "at rest: a projection"
        );
        let mut not_finite = ctm;
        not_finite.concat(&translation(f64::NAN, 0.0), TransformMotion::AtRest);
        assert_eq!(
            not_finite.grid_kind(),
            GridKind::Off,
            "at rest: a NaN offset"
        );

        // Moving, a pure translation under Direct: rest kept, carry plus fit(scale × t), which
        // the drawing matrix takes in place of the fractional translation.
        let mut moving = ctm;
        moving.concat(&translation(0.4, -1.1), TransformMotion::Moving);
        let carried = frame(&moving);
        assert_eq!(
            carried.fraction(),
            placed.fraction(),
            "moving: the fraction keeps its bits"
        );
        assert_eq!(
            carried.scale(),
            placed.scale(),
            "moving: the scale is the rest frame's"
        );
        // 1.5 × 0.4 = 0.6 fits to 1, and 1.5 × -1.1 = -1.65 fits to -2.
        assert_eq!(
            carried.whole(),
            [4.0, -2.0],
            "moving: the carry is whole pixels"
        );
        assert_eq!(
            moving.draw().w_axis.truncate().truncate(),
            ctm.draw().w_axis.truncate().truncate() + glam::dvec2(1.0, -2.0),
            "moving: the drawing matrix carries the whole pixels"
        );

        // At rest under a carry: `rest ∘ m`, the carry kept.
        let mut inside = moving;
        inside.concat(&translation(1.0, 0.0), TransformMotion::AtRest);
        assert_eq!(frame(&inside).whole(), [5.0, -2.0], "at rest under a carry");
        assert_eq!(
            frame(&inside).fraction(),
            [0.875, 0.75],
            "at rest under a carry"
        );

        // Moving, any other matrix under Direct: Off until `Carried` is built, drawn as it is.
        let mut moving_scale = ctm;
        moving_scale.concat(&scale(1.1, 1.1), TransformMotion::Moving);
        assert_eq!(
            moving_scale.grid_kind(),
            GridKind::Off,
            "moving: a scale turns it off"
        );
        assert_eq!(*moving_scale.draw(), *ctm.draw() * scale(1.1, 1.1));

        // Under Off: every push stays Off, and a moving translation is the matrix as it is.
        let mut off = rotated;
        off.concat(&translation(0.4, 0.0), TransformMotion::Moving);
        assert_eq!(
            off.grid_kind(),
            GridKind::Off,
            "under Off: a moving translation"
        );
        assert_eq!(*off.draw(), *rotated.draw() * translation(0.4, 0.0));
        off.concat(&translation(1.0, 0.0), TransformMotion::AtRest);
        assert_eq!(
            off.grid_kind(),
            GridKind::Off,
            "under Off: a translation at rest"
        );

        // A save keeps the whole value and a restore brings it back.
        let saved = ctm;
        let mut scoped = ctm;
        scoped.concat(&translation(7.7, 0.0), TransformMotion::Moving);
        scoped = saved;
        assert_eq!(
            frame(&scoped),
            placed,
            "a restore returns the grid it found"
        );
        assert_eq!(*scoped.draw(), *ctm.draw());
    }

    /// A translation past the lattice stays where it is, on the device grid and off it.
    ///
    /// Red-check: settle every offset, and the farthest one overflows to infinity.
    /// ```diff
    /// src/record/ctm.rs
    /// -            if x.abs() < ON_THE_LATTICE {
    /// +            if true {
    /// ```
    #[test]
    fn an_offset_past_the_lattice_settles_on_itself() {
        for far in [ON_THE_LATTICE, -1e30, f64::MAX] {
            for angle in [0.0, 0.5] {
                let mut ctm = Ctm::IDENTITY;
                ctm.concat(
                    &glam::DMat4::from_rotation_z(angle),
                    TransformMotion::AtRest,
                );
                ctm.concat(&translation(far, 0.0), TransformMotion::AtRest);
                let placed = ctm.draw().w_axis.x;
                assert!(placed.is_finite(), "{far}: a finite place to settle");
                assert_eq!(
                    ctm.settled().draw().w_axis.x,
                    placed,
                    "{far}, turned by {angle}"
                );
            }
        }
    }

    /// The end of one chunk and the top of the next are one boundary, the first fitted within its
    /// chunk and the second from a translation that settled, just below the point a fit turns at too.
    #[test]
    fn a_settled_chunk_meets_the_one_above_it() {
        for edge in [100.498, 40.4979, 33.4977, 12.5, 7.3] {
            for ratio in [1.0, 1.25, 2.625] {
                let mut above = Ctm::IDENTITY;
                above.concat(&scale(ratio, ratio), TransformMotion::AtRest);
                let mut below = above;
                below.concat(&translation(0.0, edge / ratio), TransformMotion::AtRest);
                assert_eq!(
                    frame(&above.settled()).fit(1, edge / ratio),
                    frame(&below.settled()).fit(1, 0.0),
                    "at {edge} device pixels, ratio {ratio}"
                );
            }
        }
    }

    /// `scale × (a + b)` and `scale × a + scale × b` land on one boundary on either side of a
    /// half, where the two can differ in their last bit, and a coordinate just past the reach
    /// below a half still rounds down.
    #[test]
    fn two_expressions_of_one_edge_fit_alike() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            for b in [0.1, 1.0 / 3.0, 0.25, 2.0 / 3.0, 0.233] {
                for half in [0.5, 7.5, 40_000.5] {
                    // `a + b` is the logical coordinate whose device image is the half.
                    let a = half / scale - b;
                    let joined = scale * (a + b);
                    let split = scale * a + scale * b;
                    assert_eq!(
                        fit(joined),
                        half + 0.5,
                        "scale {scale}: {joined} fits apart"
                    );
                    assert_eq!(fit(split), half + 0.5, "scale {scale}: {split} fits apart");
                }
            }
        }
        assert_eq!(
            fit(0.5 - TIE_REACH),
            1.0,
            "the reach below a half rounds up"
        );
        assert_eq!(
            fit(0.5 - 2.0 * TIE_REACH),
            0.0,
            "past the reach rounds down"
        );
        assert_eq!(fit(-0.5), 0.0, "a tie rounds toward +∞");
        assert_eq!(
            fit(-1.0 - TIE_REACH),
            -1.0,
            "a coordinate just below a boundary keeps it"
        );
    }
}
