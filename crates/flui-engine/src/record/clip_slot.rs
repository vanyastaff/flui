//! The shape a draw carries in its clip slot, a box of round or square corners,
//! in the form its shader reads (`shaders/include/clip_shape.wgsl`, ADR-0489).

use bytemuck::{Pod, Zeroable};
use flui_foundation::geometry::{RRect, RSuperellipse, Radius, Rect};
use glam::{DMat4, DVec2, Vec2Swizzles, dvec2};

use crate::record::clip_contour::on_grid;

/// One rounded box, or [`ClipSlot::NONE`]: an entry of a segment's clip table,
/// and the uniform of a path batch.
///
/// Its sides and corners are measured in pixels along its own two axes: a
/// coordinate of a point is how many pixels it lies from a line of that axis
/// through the root's origin, whatever maps the shape to the screen. Each side
/// is held where it stands, summed in `f64`, so a side in view is held to a
/// thousandth of a pixel however large the shape and however far its centre;
/// a shape grown from nothing is measured as one drawn that small.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct ClipSlot {
    /// The coordinates of the first side along each axis: the left and the top,
    /// or the top and the left where the first axis is the shape's y.
    first: [f32; 2],
    /// The coordinates of the last side along each axis.
    last: [f32; 2],
    /// The corners' radii along the first axis: of the corner of both first
    /// sides, then in turn around the box from the last side of the first axis.
    /// A square corner has neither radius.
    radii_x: [f32; 4],
    /// The corners' radii along the second axis.
    radii_y: [f32; 4],
    /// How both coordinates change by a pixel along the screen's x, then its y.
    axes: [f32; 4],
    /// Where the second axis passes from the corner of its first side to that
    /// of its last: beside the first side of the first axis, and beside the last.
    turn_down: [f32; 2],
    /// Where the first axis passes from the corners of its first side to those
    /// of its last.
    turn_across: f32,
    /// [`Self::ROUNDED`], [`Self::SUPERELLIPSE`] and [`Self::HARD`], 0 for no
    /// clip; above [`Self::MODE_SHIFT`] the number a folded pipeline reads for a
    /// path batch's blend mode (ADR-0456 §2).
    kind: u32,
}

const _: () =
    assert!(size_of::<ClipSlot>() as u64 == crate::resources::uniform_pool::CLIP_UNIFORM_BYTES);

/// The curve a slot's corners follow.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Corners {
    Ellipse,
    /// An `n = 4` superellipse.
    Superellipse,
}

impl Corners {
    /// The bend, in pixels, under which a corner is nearer a square one than
    /// the line `clipShapeCoverage` cuts its pixel by.
    const fn least_bend(self) -> f64 {
        match self {
            Self::Ellipse => 0.57,
            Self::Superellipse => 1.05,
        }
    }

    /// The part of its box a corner leaves out.
    const fn left_out(self) -> f64 {
        match self {
            Self::Ellipse => 1.0 - std::f64::consts::FRAC_PI_4,
            // `Γ(5/4)^2 / Γ(3/2)` is within.
            Self::Superellipse => 1.0 - 0.927_037_338_650_686,
        }
    }
}

impl ClipSlot {
    /// No clip.
    pub(crate) const NONE: Self = Self {
        first: [0.0; 2],
        last: [0.0; 2],
        radii_x: [0.0; 4],
        radii_y: [0.0; 4],
        axes: [1.0, 0.0, 0.0, 1.0],
        turn_down: [0.0; 2],
        turn_across: 0.0,
        kind: 0,
    };

    /// Set in `kind` by every shape.
    const ROUNDED: u32 = 1;
    /// `CLIP_SUPERELLIPSE` of the shader.
    const SUPERELLIPSE: u32 = 2;
    /// `CLIP_HARD` of the shader.
    const HARD: u32 = 4;
    /// `CLIP_MODE_SHIFT` of the shader.
    const MODE_SHIFT: u32 = 8;

    /// The slot of `rrect` under `transform`, fitted as hit testing and the mask
    /// fit it ([`RRect::normalized`]): exact on a side, and about an eighth of a
    /// pixel's area off at worst at a corner that bends within about a pixel,
    /// where a mask is up to a sixteenth off anywhere on the edge.
    ///
    /// `None` for a box without area, for a transform that keeps none, for a box
    /// so large that no `f32` holds its square, and for the shapes a mask is
    /// nearer to by more ([`Self::placed`]).
    pub(crate) fn rrect(rrect: RRect, transform: &DMat4, hard: bool) -> Option<Self> {
        let rrect = rrect.normalized();
        Self::placed(
            rrect.rect,
            [
                rrect.top_left,
                rrect.top_right,
                rrect.bottom_right,
                rrect.bottom_left,
            ],
            Corners::Ellipse,
            transform,
            hard,
        )
    }

    /// The slot of `rse` under `transform`, fitted as the mask fits it
    /// ([`RSuperellipse::normalized`]). `None` as in [`Self::rrect`].
    pub(crate) fn rsuperellipse(rse: RSuperellipse, transform: &DMat4, hard: bool) -> Option<Self> {
        let rse = rse.normalized();
        Self::placed(
            rse.outer_rect(),
            [
                rse.tl_radius(),
                rse.tr_radius(),
                rse.br_radius(),
                rse.bl_radius(),
            ],
            Corners::Superellipse,
            transform,
            hard,
        )
    }

    /// The shader cuts a pixel by one line (`clipShapeCoverage`), which a
    /// corner that bends to much less than a pixel is not. Such a corner is
    /// drawn square, and the box as much smaller as its corners leave out, so
    /// a shape within a pixel keeps its area. Three shapes are far from what
    /// that leaves, and have no slot:
    ///
    /// - A corner far longer than wide, whose ends bend that sharply.
    /// - A square corner whose sides lean to within 78 degrees of each other:
    ///   the area the two leave of a pixel is not the product of what each
    ///   leaves.
    /// - Two opposite corners that reach past each other on both axes, so no
    ///   line parts the corners.
    fn placed(
        bounds: Rect<f64>,
        corners: [Radius<f64>; 4],
        curve: Corners,
        transform: &DMat4,
        hard: bool,
    ) -> Option<Self> {
        /// The squares of a longer side pass what an `f32` holds.
        const LONGEST: f64 = (1_u64 << 62) as f64;
        /// The product of two sides is within eleven levels of their corner.
        const LEAN: f64 = 0.2;

        let (a, b) = (transform.x_axis.x, transform.x_axis.y);
        let (c, d) = (transform.y_axis.x, transform.y_axis.y);
        let determinant = a * d - b * c;
        // The rows of the inverse, each over its own length: how far a pixel
        // moves from the line on which the shape's coordinate is constant.
        let rows = [dvec2(d, -c), dvec2(-b, a)];
        let axes = rows.map(|row| row * (determinant.signum() / row.length()));
        let pixels = dvec2(
            determinant.abs() / rows[0].length(),
            determinant.abs() / rows[1].length(),
        );
        let size = dvec2(bounds.width(), bounds.height()) * pixels;
        // `false` for a NaN, which a singular transform leaves.
        if !(size.min_element() as f32 > 0.0 && size.max_element() <= LONGEST) {
            return None;
        }

        let radii = corners.map(|corner| {
            let radii = dvec2(corner.x, corner.y) * pixels;
            if radii.min_element() > 0.0 {
                radii
            } else {
                DVec2::ZERO
            }
        });
        let shift = dvec2(transform.w_axis.x, transform.w_axis.y);
        let centre = bounds.center();
        let centre =
            dvec2(axes[0].dot(shift), axes[1].dot(shift)) + dvec2(centre.x, centre.y) * pixels;

        // The corners are parted along the first axis, then the two of each
        // side along the second, where a side's own radii always fit. So the
        // first axis is the shape's x, or its y where opposite corners reach
        // past each other along x.
        let [top_left, top_right, bottom_right, bottom_left] = radii;
        let along_x = top_left.x.max(bottom_left.x) + top_right.x.max(bottom_right.x);
        let along_y = top_left.y.max(top_right.y) + bottom_left.y.max(bottom_right.y);
        // Radii that meet in the middle of a side pass it by a rounding.
        let part = dvec2(along_x, along_y).cmple(size * (1.0 + 1e-9));
        let (axes, size, centre, radii) = if part.x || !part.y {
            (axes, size, centre, radii)
        } else {
            (
                [axes[1], axes[0]],
                size.yx(),
                centre.yx(),
                [top_left, bottom_left, bottom_right, top_right].map(DVec2::yx),
            )
        };

        // An ellipse's end bends to a radius on the screen that leaning axes
        // draw out one way and squeeze the other.
        let lean = axes[0].dot(axes[1]).abs();
        let squeeze = (1.0 - lean).max(0.0).sqrt() / (1.0 + lean);
        let least_bend = curve.least_bend();
        let mut left_out = 0.0;
        let mut is_near = part.any();
        let radii = radii.map(|radii| {
            if radii.max_element() < least_bend {
                left_out += curve.left_out() * radii.element_product();
                is_near &= lean <= LEAN;
                DVec2::ZERO
            } else {
                let bend = radii.min_element().powi(2) / radii.max_element() * squeeze;
                is_near &= bend >= least_bend;
                radii
            }
        });
        if !is_near {
            return None;
        }
        let half = 0.5 * size * (1.0 - left_out / size.element_product()).sqrt();
        let (first, last) = (centre - half, centre + half);
        let [top_left, top_right, bottom_right, bottom_left] = radii;
        let turn = |from: f64, to: f64| from.midpoint(to) as f32;
        let sides = if hard {
            let [along_first, along_second] =
                [0, 1].map(|at| hard_sides(first[at], last[at], axes[at]));
            [
                [along_first[0], along_second[0]],
                [along_first[1], along_second[1]],
            ]
        } else {
            [first.as_vec2().to_array(), last.as_vec2().to_array()]
        };
        let slot = Self {
            first: sides[0],
            last: sides[1],
            radii_x: radii.map(|corner| corner.x as f32),
            radii_y: radii.map(|corner| corner.y as f32),
            axes: [
                axes[0].x as f32,
                axes[1].x as f32,
                axes[0].y as f32,
                axes[1].y as f32,
            ],
            turn_down: [
                turn(first.y + top_left.y, last.y - bottom_left.y),
                turn(first.y + top_right.y, last.y - bottom_right.y),
            ],
            turn_across: turn(
                first.x + top_left.x.max(bottom_left.x),
                last.x - top_right.x.max(bottom_right.x),
            ),
            kind: Self::ROUNDED
                | if curve == Corners::Superellipse {
                    Self::SUPERELLIPSE
                } else {
                    0
                }
                | if hard { Self::HARD } else { 0 },
        };
        let finite = slot
            .first
            .iter()
            .chain(&slot.last)
            .all(|side| side.is_finite());
        finite.then_some(slot)
    }

    /// Whether this is [`Self::NONE`], whatever blend mode it holds.
    #[inline]
    pub(crate) const fn is_none(&self) -> bool {
        self.kind & Self::ROUNDED == 0
    }

    /// The coordinates of the first side along each axis, in which two shapes
    /// that differ in their place alone differ.
    #[inline]
    pub(crate) const fn first_sides(&self) -> [f32; 2] {
        self.first
    }

    /// The box of a slot whose axes are the screen's, in root pixels.
    #[cfg(test)]
    pub(crate) fn upright_box(&self) -> Rect<f64> {
        assert_eq!(self.axes, [1.0, 0.0, 0.0, 1.0], "an upright slot");
        let [left, top] = self.first.map(f64::from);
        let [right, bottom] = self.last.map(f64::from);
        Rect::from_ltrb(left, top, right, bottom)
    }

    /// This slot for a batch drawn with `key`, whose folded pipeline reads the
    /// mode from it. A key that folds nothing leaves the slot as it is, so an
    /// unclipped batch of it shares the unclipped bind group.
    #[must_use]
    pub(crate) fn for_key(mut self, key: crate::shaders::keys::PipelineKey) -> Self {
        if key.is_alpha_blended() {
            self.kind |=
                crate::shaders::keys::folded_mode_number(key.blend_mode()) << Self::MODE_SHIFT;
        }
        self
    }
}

/// The coordinates a hard shape's sides at `first` and `last` along `axis` are
/// held at, for a shader that counts a centre on a side as inside.
///
/// The centre of a pixel on a side belongs to the shape right of the side, and
/// on a level one to the shape below it, as a scissor and a mask have it
/// ([`held_pixels`](crate::record::clip_chain::held_pixels)). Of the two sides
/// the one that leaves its centres out moves to the next `f32` inward. Both
/// shapes beside a line, under one transform, round it to one `f32` and ask one
/// coordinate of a centre, so exactly one of them holds it, at any angle and as
/// far out as a pixel has one. Along the screen's own axes that coordinate is exact,
/// and rounding the side towards the centres that lie past it keeps the answer
/// of the `f64`, which is a scissor's. Along others it is an `f32` product, and
/// a mask beside the shape may tell a centre within that rounding the other way.
fn hard_sides(first: f64, last: f64, axis: DVec2) -> [f32; 2] {
    /// A slope that leaves the grid of [`on_grid`] by less than a step over a
    /// thousand pixels: a level side.
    const LEVEL: f64 = 1e-9;

    let sides = on_grid(dvec2(first, last));
    let ahead = if axis.x.abs() > LEVEL { axis.x } else { axis.y };
    if ahead > 0.0 {
        // `first <= at` and `at < last`.
        [up(sides.x), -next_past(-up(sides.y))]
    } else {
        // `first < at` and `at <= last`.
        [next_past(down(sides.x)), down(sides.y)]
    }
}

/// The next `f32` past `side` that a shader tells from it: past 0 the first
/// normal one, since a device may flush the subnormal ones to 0.
fn next_past(side: f32) -> f32 {
    if side == 0.0 {
        f32::MIN_POSITIVE
    } else {
        side.next_up()
    }
}

/// The least `f32` that is not less than `at`.
fn up(at: f64) -> f32 {
    let near = at as f32;
    if f64::from(near) < at {
        near.next_up()
    } else {
        near
    }
}

/// The greatest `f32` that is not more than `at`.
fn down(at: f64) -> f32 {
    -up(-at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A side that leans by what a sine rounds off faces where a level one does.
    ///
    /// Red-check: with the slope told by its sign alone, the leaning side opens
    /// the other end.
    #[test]
    fn a_side_that_leans_by_a_rounding_is_level() {
        let level = hard_sides(2.5, 6.5, dvec2(0.0, 1.0));
        assert_eq!(level, [2.5, 6.5_f32.next_down()]);
        let sine = std::f64::consts::PI.sin();
        assert_eq!(hard_sides(2.5, 6.5, dvec2(-sine, 1.0)), level);
        let turned = hard_sides(2.5, 6.5, dvec2(sine, -1.0));
        assert_eq!(turned, [2.5_f32.next_up(), 6.5]);
    }

    /// The open end of a side through the origin is no subnormal, which a
    /// device may read as 0: the centres on the side would be on both ends.
    ///
    /// Red-check: with the next `f32` past 0 taken as it is, the open ends are
    /// 1.4e-45 from it.
    #[test]
    fn a_side_through_the_origin_is_open_by_a_normal_number() {
        let ahead = hard_sides(-6.5, 0.0, dvec2(1.0, 0.0));
        assert_eq!(ahead, [-6.5, -f32::MIN_POSITIVE]);
        let back = hard_sides(0.0, 6.5, dvec2(-1.0, 0.0));
        assert_eq!(back, [f32::MIN_POSITIVE, 6.5]);
    }

    /// A slot holds a box a shader can measure: one whose sides squared stay
    /// within an `f32`, and one with an area. A mask answers for the rest.
    ///
    /// Red-check: with the bound left out, the boxes of 10^19 and of 10^39
    /// have a slot, the second of infinite sides.
    #[test]
    fn a_slot_holds_no_box_its_shader_cannot_measure() {
        for (side, held) in [
            (0.0, false),
            (1.0e-30, true),
            (4.0e18, true),
            (1.0e19, false),
            (1.0e39, false),
        ] {
            let bounds = Rect::from_ltrb(-side / 2.0, -side / 2.0, side / 2.0, side / 2.0);
            for corner in [
                Radius::circular(side / 4.0),
                Radius::elliptical(side / 2.0, side / 4.0),
            ] {
                let rrect = RRect::from_rect_and_radius(bounds, corner);
                let slot = ClipSlot::rrect(rrect, &DMat4::IDENTITY, false);
                assert_eq!(slot.is_some(), held, "a rounded rectangle of {side}");
                let rse =
                    RSuperellipse::from_rect_and_corners(bounds, corner, corner, corner, corner);
                let slot = ClipSlot::rsuperellipse(rse, &DMat4::IDENTITY, false);
                assert_eq!(slot.is_some(), held, "a superellipse of {side}");
            }
        }
    }
}
