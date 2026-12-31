//! The shape a draw carries in its clip slot, a box of round or square corners,
//! in the form its shader reads (`shaders/include/clip_shape.wgsl`, ADR-0489).

use bytemuck::{Pod, Zeroable};
use flui_foundation::geometry::{RRect, RSuperellipse, Radius, Rect};
use glam::{DMat4, DVec2, Vec2Swizzles, dvec2};

use crate::record::{clip_contour::on_grid, ink::PixelBox, pixel_shift::PixelShift};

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
    /// clip; above [`Self::MODE_SHIFT`] the number a weighted pipeline reads for a
    /// path batch's blend mode (ADR-0527 §2).
    kind: u32,
    /// The middle of the shape, a box in which it covers each pixel whole: a point lies
    /// there where its coordinates times the first two numbers, moved by the last two,
    /// are both less than 1 from 0. Every point lies in that of [`Self::NONE`].
    middle: [f32; 4],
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

    /// How far into its box, in parts of it, a corner reaches on both axes alike.
    const fn depth(self) -> f64 {
        match self {
            Self::Ellipse => 1.0 - std::f64::consts::FRAC_1_SQRT_2,
            // `1 - 2^(-1/4)`.
            Self::Superellipse => 0.159_103_584_746_285_47,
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

/// What a slot is read for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// The part of each pixel the shape covers.
    Coverage,
    /// Whether the shape holds the centre of a pixel.
    Centre,
    /// How far a point lies from the edge and which way, by the line the shape comes nearest to:
    /// that is told of a corner of any bend.
    Edge,
}

impl Reading {
    const fn of_clip(hard: bool) -> Self {
        if hard { Self::Centre } else { Self::Coverage }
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
        middle: [0.0; 4],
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
            Reading::of_clip(hard),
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
            Reading::of_clip(hard),
        )
    }

    /// The edge of a pane of glass over `bounds` with these radii from the top left clockwise,
    /// none past half of a side (`shaders/texture_lens.wgsl`). `None` for a box without area, for a
    /// transform that keeps none, and for a box no `f32` holds.
    pub(crate) fn pane(
        bounds: Rect<f64>,
        corners: [Radius<f64>; 4],
        is_superellipse: bool,
        transform: &DMat4,
    ) -> Option<Self> {
        let curve = if is_superellipse {
            Corners::Superellipse
        } else {
            Corners::Ellipse
        };
        Self::placed(bounds, corners, curve, transform, Reading::Edge)
    }

    /// The shader cuts a pixel by one line (`clipShapeCoverage`), which a
    /// corner that bends to much less than a pixel is not. Such a corner is
    /// drawn square, and the box as much smaller as its corners leave out, so
    /// a shape within a pixel keeps its area. Three shapes are far from what
    /// that leaves, and have no slot to cut by:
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
        reading: Reading,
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
        if !is_near && reading != Reading::Edge {
            return None;
        }
        let half = 0.5 * size * (1.0 - left_out / size.element_product()).sqrt();
        let (first, last) = (centre - half, centre + half);
        let [top_left, top_right, bottom_right, bottom_left] = radii;
        let turn = |from: f64, to: f64| from.midpoint(to) as f32;
        let hard = reading == Reading::Centre;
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
            middle: middle(first, last, radii, curve),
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

    /// Whether it tells the centres of pixels, not the part of each it covers.
    pub(crate) const fn is_hard(&self) -> bool {
        self.kind & Self::HARD != 0
    }

    /// The shape `by` further right and down, each side within the rounding of an `f32`. A hard one tells a centre
    /// on its side by that rounding, so it is not moved.
    #[must_use]
    pub(crate) fn shifted(self, by: PixelShift) -> Self {
        debug_assert!(!self.is_hard(), "BUG: a hard shape is not moved");
        if self.is_none() {
            return self;
        }
        let [right, down] = by.parts();
        let [across_x, down_x, across_y, down_y] = self.axes;
        // How far it goes along each of its axes.
        let along = [
            across_x * right + across_y * down,
            down_x * right + down_y * down,
        ];
        let moved = |sides: [f32; 2]| [sides[0] + along[0], sides[1] + along[1]];
        let [scale_x, scale_y, offset_x, offset_y] = self.middle;
        Self {
            first: moved(self.first),
            last: moved(self.last),
            turn_down: self.turn_down.map(|turn| turn + along[1]),
            turn_across: self.turn_across + along[0],
            middle: [
                scale_x,
                scale_y,
                offset_x - along[0] * scale_x,
                offset_y - along[1] * scale_y,
            ],
            ..self
        }
    }

    /// Whether the shape covers each pixel of `drawn`, a box of whole pixels, so
    /// that it cuts nothing drawn within: a rounded box is convex, so it holds
    /// a box whose corners it holds. `false` for a box with an edge that is not finite.
    pub(crate) fn holds(&self, drawn: PixelBox) -> bool {
        let PixelBox {
            left,
            top,
            right,
            bottom,
        } = drawn;
        self.has_in_its_middle(drawn)
            || [[left, top], [right, top], [right, bottom], [left, bottom]]
                .into_iter()
                .all(|corner| self.holds_point(corner))
    }

    /// A box of `drawn`, one of whole pixels, that the shape covers whole: all of it where the
    /// shape [`holds`](Self::holds) it, else, of an upright shape, what lies between the middles
    /// of the corners' curves. `None` where there is none or it is not told.
    pub(crate) fn part_held(&self, drawn: PixelBox) -> Option<PixelBox> {
        if self.holds(drawn) {
            return Some(drawn);
        }
        if self.axes != [1.0, 0.0, 0.0, 1.0] {
            return None;
        }
        let inset = |radii: [f32; 4]| {
            radii.into_iter().fold(0.0, f32::max) * (1.0 - std::f32::consts::FRAC_1_SQRT_2)
        };
        let (inset_x, inset_y) = (inset(self.radii_x), inset(self.radii_y));
        let between = PixelBox {
            left: self.first[0] + inset_x,
            top: self.first[1] + inset_y,
            right: self.last[0] - inset_x,
            bottom: self.last[1] - inset_y,
        };
        let part = between.rounded_in().cut_to(drawn);
        (!part.is_empty() && self.holds(part)).then_some(part)
    }

    /// Whether the whole of `drawn` lies in [`Self::middle`], as most draws under a clip do: asked
    /// first, since it takes a sixth of what the four corners do.
    fn has_in_its_middle(&self, drawn: PixelBox) -> bool {
        let centre = [
            f32::midpoint(drawn.left, drawn.right),
            f32::midpoint(drawn.top, drawn.bottom),
        ];
        let half = [
            (drawn.right - drawn.left) * 0.5,
            (drawn.bottom - drawn.top) * 0.5,
        ];
        let [across_x, down_x, across_y, down_y] = self.axes;
        let [scale_x, scale_y, offset_x, offset_y] = self.middle;
        let is_within = |by_x: f32, by_y: f32, scale: f32, offset: f32| {
            let at = (by_x * centre[0] + by_y * centre[1]) * scale + offset;
            let reach = ((by_x * half[0]).abs() + (by_y * half[1]).abs()) * scale;
            // A NaN is not within.
            at.abs() + reach < 1.0
        };
        is_within(across_x, across_y, scale_x, offset_x)
            && is_within(down_x, down_y, scale_y, offset_y)
    }

    /// Whether `point` of the root lies in the shape, told as
    /// `clipShapeCoverage` tells it.
    fn holds_point(&self, [x, y]: [f32; 2]) -> bool {
        /// A row as wide as the clip it is in may pass its side by the
        /// rounding of its place, which leaves a pixel one level short.
        const PAST_A_SIDE: f32 = 1.0 / 256.0;

        let [across_x, down_x, across_y, down_y] = self.axes;
        let at = [across_x * x + across_y * y, down_x * x + down_y * y];
        let within_first = [at[0] - self.first[0], at[1] - self.first[1]];
        let within_last = [self.last[0] - at[0], self.last[1] - at[1]];
        // A NaN is within no side.
        let is_within = [within_first, within_last]
            .into_iter()
            .flatten()
            .all(|within| within >= -PAST_A_SIDE);
        if !is_within {
            return false;
        }
        let is_last = at[0] > self.turn_across;
        let is_below = at[1] > self.turn_down[usize::from(is_last)];
        // Clockwise from the corner of both first sides.
        let corner = match (is_last, is_below) {
            (false, false) => 0,
            (true, false) => 1,
            (true, true) => 2,
            (false, true) => 3,
        };
        let radii = [self.radii_x[corner], self.radii_y[corner]];
        let past = [
            radii[0]
                - if is_last {
                    within_last[0]
                } else {
                    within_first[0]
                },
            radii[1]
                - if is_below {
                    within_last[1]
                } else {
                    within_first[1]
                },
        ];
        if radii[0] <= 0.0 || past[0] <= 0.0 || past[1] <= 0.0 {
            return true;
        }
        let [across, down] = [past[0] / radii[0], past[1] / radii[1]].map(|part| part * part);
        if self.kind & Self::SUPERELLIPSE == 0 {
            across + down <= 1.0
        } else {
            across * across + down * down <= 1.0
        }
    }

    /// The coordinates of the first side along each axis, in which two shapes
    /// that differ in their place alone differ.
    #[inline]
    pub(crate) const fn first_sides(&self) -> [f32; 2] {
        self.first
    }

    /// Half of the shape's shorter side, in pixels.
    pub(crate) fn half_across(&self) -> f64 {
        let across = f64::from(self.last[0]) - f64::from(self.first[0]);
        let down = f64::from(self.last[1]) - f64::from(self.first[1]);
        0.5 * across.min(down)
    }

    /// The box of a slot whose axes are the screen's, in root pixels.
    #[cfg(test)]
    pub(crate) fn upright_box(&self) -> Rect<f64> {
        assert_eq!(self.axes, [1.0, 0.0, 0.0, 1.0], "an upright slot");
        let [left, top] = self.first.map(f64::from);
        let [right, bottom] = self.last.map(f64::from);
        Rect::from_ltrb(left, top, right, bottom)
    }

    /// This slot for a batch drawn with `key`, whose weighted pipeline reads the
    /// mode from it. A key of a pipeline of one blend source leaves the slot as it is, so an
    /// unclipped batch of it shares the unclipped bind group.
    #[must_use]
    pub(crate) fn for_key(mut self, key: crate::shaders::keys::PipelineKey) -> Self {
        if key.is_alpha_blended() {
            self.kind |=
                crate::shaders::keys::weighted_mode_number(key.blend_mode()) << Self::MODE_SHIFT;
        }
        self
    }
}

/// [`ClipSlot::middle`] of the box from `first` to `last`: the largest of the one that
/// reaches under the curve of each corner and the two that pass between the corners.
///
/// No point lies in that of a shape too small to have one.
fn middle(
    first: DVec2,
    last: DVec2,
    [top_left, top_right, bottom_right, bottom_left]: [DVec2; 4],
    curve: Corners,
) -> [f32; 4] {
    /// What a draw's interpolated place may be off by.
    const ROUNDED_OFF: f64 = 0.5;
    /// From a side to the centre of a pixel it cannot reach.
    const EDGE: f64 = std::f64::consts::FRAC_1_SQRT_2 + ROUNDED_OFF + 0.05;
    /// Past every pixel of a target, so that a shape of any size keeps its middle to a
    /// hundredth of a pixel.
    const FARTHEST: f64 = 32_768.0;

    let at_first = dvec2(top_left.x.max(bottom_left.x), top_left.y.max(top_right.y));
    let at_last = dvec2(
        top_right.x.max(bottom_right.x),
        bottom_left.y.max(bottom_right.y),
    );
    let between = |axis: DVec2| {
        [at_first, at_last].map(|corners| ((corners + ROUNDED_OFF) * axis).max(DVec2::splat(EDGE)))
    };
    let under = [at_first, at_last].map(|corners| corners * curve.depth() + EDGE);
    let (from, to) = [under, between(DVec2::X), between(DVec2::Y)]
        .map(|[in_first, in_last]| {
            (
                (first + in_first).max(DVec2::splat(-FARTHEST)),
                (last - in_last).min(DVec2::splat(FARTHEST)),
            )
        })
        .into_iter()
        .max_by(|a, b| {
            let area = |(from, to): &(DVec2, DVec2)| (to - from).max(DVec2::ZERO).element_product();
            area(a).total_cmp(&area(b))
        })
        .unwrap_or_default();
    let size = to - from;
    if size.min_element() <= 0.0 {
        return [0.0, 0.0, 2.0, 2.0];
    }
    let (scale, offset) = (2.0 / size, -(from + to) / size);
    [scale.x, scale.y, offset.x, offset.y].map(|part| part as f32)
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
    /// Red-check: with the slope told by its sign alone, the leaning side opens the
    /// other end.
    /// ```diff
    /// src/record/clip_slot.rs
    /// -    let ahead = if axis.x.abs() > LEVEL { axis.x } else { axis.y };
    /// +    let ahead = if axis.x != 0.0 { axis.x } else { axis.y };
    /// ```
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
    /// ```diff
    /// src/record/clip_slot.rs
    ///  fn next_past(side: f32) -> f32 {
    /// -    if side == 0.0 {
    /// +    if false {
    /// ```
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
    /// Red-check: with the bound left out, the box of 10^19 has a slot.
    /// ```diff
    /// src/record/clip_slot.rs
    /// -        if !(size.min_element() as f32 > 0.0 && size.max_element() <= LONGEST) {
    /// +        if !(size.min_element() as f32 > 0.0) {
    /// ```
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

    /// The middle of a shape holds no pixel the shape cuts, however round its corners are and
    /// however it is turned, squeezed and leant, and holds most of what the shape covers: a
    /// shape of 48 pixels a side or more has at least half of itself there.
    ///
    /// The pixels are asked a quarter of one off, as an interpolated place may be.
    ///
    /// Red-check: with corners a third as deep, a middle that reaches under a corner
    /// holds pixels the curve cuts; without the boxes between the corners, a pill has
    /// too little of itself there.
    /// ```diff
    /// src/record/clip_slot.rs
    /// -    let under = [at_first, at_last].map(|corners| corners * curve.depth() + EDGE);
    /// +    let under = [at_first, at_last].map(|corners| corners * (curve.depth() / 3.0) + EDGE);
    /// ```
    /// ```diff
    /// src/record/clip_slot.rs
    /// -    let (from, to) = [under, between(DVec2::X), between(DVec2::Y)]
    /// +    let (from, to) = [under]
    /// ```
    #[test]
    fn the_middle_of_a_shape_holds_whole_pixels_and_most_of_it() {
        use crate::tests::support::Numbers;
        use flui_foundation::geometry::Point;
        use glam::{dmat2, dvec3};

        let is_in_middle = |slot: &ClipSlot, x: f64, y: f64| {
            let [across_x, down_x, across_y, down_y] = slot.axes.map(f64::from);
            let at = [across_x * x + across_y * y, down_x * x + down_y * y];
            let [scale_x, scale_y, offset_x, offset_y] = slot.middle.map(f64::from);
            (at[0] * scale_x + offset_x).abs() < 1.0 && (at[1] * scale_y + offset_y).abs() < 1.0
        };
        let mut least_part = f64::INFINITY;
        for seed in 1..=1500 {
            let mut random = Numbers::new(seed);
            let mut real = |bound: u32| f64::from(random.below(bound * 16)) / 16.0;
            let half = [4.0 + real(28), 4.0 + real(28)];
            let bounds = Rect::from_ltrb(-half[0], -half[1], half[0], half[1]);
            let round = Radius::circular(real(40));
            let corners = if real(2) < 1.0 {
                [round; 4]
            } else {
                [(); 4].map(|()| Radius::elliptical(real(24), real(24)))
            };
            let [tl, tr, br, bl] = corners;
            let squircle = real(2) < 0.5;
            let (turn, lean) = if real(2) < 1.0 {
                (0.0, 0.0)
            } else {
                (real(6), real(1) * 0.2)
            };
            let linear = dmat2(dvec2(1.0, 0.0), dvec2(lean, 1.0));
            let linear = glam::DMat2::from_angle(turn) * linear;
            let transform = DMat4::from_translation(dvec3(40.0 + real(1), 40.0 + real(1), 0.0))
                * DMat4::from_mat3(glam::DMat3::from_mat2(linear));
            let rounded = RRect::from_rect_and_corners(bounds, tl, tr, br, bl).normalized();
            let curved = RSuperellipse::from_rect_and_corners(bounds, tl, tr, br, bl).normalized();
            let slot = if squircle {
                ClipSlot::rsuperellipse(curved, &transform, false)
            } else {
                ClipSlot::rrect(rounded, &transform, false)
            };
            let Some(slot) = slot else {
                continue;
            };
            let to_local = transform.inverse();
            let has = |x: f64, y: f64| {
                let at = to_local.transform_point3(dvec3(x, y, 0.0));
                let at = Point::new(at.x, at.y);
                if squircle {
                    curved.contains(at)
                } else {
                    rounded.contains(at)
                }
            };
            let (mut covered, mut in_middle) = (0, 0);
            for (x, y) in (0..80).flat_map(|y| (0..80).map(move |x| (x, y))) {
                let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                covered += u32::from(has(x, y));
                in_middle += u32::from(is_in_middle(&slot, x, y));
                let is_told = [(0.25, 0.0), (-0.25, 0.0), (0.0, 0.25), (0.0, -0.25)]
                    .iter()
                    .any(|(off_x, off_y)| is_in_middle(&slot, x + off_x, y + off_y));
                let is_whole = || {
                    [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]
                        .iter()
                        .all(|(to_x, to_y)| has(x + to_x, y + to_y))
                };
                assert!(
                    !is_told || is_whole(),
                    "seed {seed}: the pixel at {x}, {y} is cut by {rounded:?} turned {turn}, \
                     leant {lean}, squircle {squircle}"
                );
            }
            if half.iter().all(|&half| half >= 24.0) {
                least_part = least_part.min(f64::from(in_middle) / f64::from(covered));
            }
        }
        assert!(least_part >= 0.5, "a middle of {least_part} of its shape");

        // A card of 400 by 300, a pill and a circle.
        for (width, height, radius, part) in [
            (400.0, 300.0, 16.0, 0.93),
            (400.0, 40.0, 20.0, 0.84),
            (96.0, 96.0, 48.0, 0.46),
        ] {
            let bounds = Rect::from_ltrb(0.0, 0.0, width, height);
            let shape = RRect::from_rect_circular(bounds, radius);
            let slot = ClipSlot::rrect(shape, &DMat4::IDENTITY, false).expect("it has a slot");
            let [across, down, ..] = slot.middle.map(f64::from);
            let held = 4.0 / (across * down) / (width * height);
            assert!(
                held >= part,
                "{held} of a box of {width} by {height}, corners of {radius}"
            );
        }
        assert!(
            is_in_middle(&ClipSlot::NONE, 1e6, -1e6),
            "no clip cuts nothing"
        );
    }

    /// A shape that goes on for any number of pixels past the screen has a middle that ends within
    /// the sides in view, by the shader's own `f32`, and holds what lies far from them.
    ///
    /// Red-check: without `FARTHEST` the offset of a shape of 10^9 pixels is rounded by
    /// tens of them: the middle passes a side of one here, and leaves out pixels far
    /// from the sides of the others.
    /// ```diff
    /// src/record/clip_slot.rs
    /// -                (first + in_first).max(DVec2::splat(-FARTHEST)),
    /// -                (last - in_last).min(DVec2::splat(FARTHEST)),
    /// +                first + in_first,
    /// +                last - in_last,
    /// ```
    #[test]
    fn the_middle_of_a_shape_of_any_size_ends_within_the_sides_in_view() {
        use flui_foundation::geometry::Point;

        for far in [2.9e9, 3.3e8, 4.7e6, 1.0e4] {
            for bounds in [
                Rect::from_ltrb(20.25, 30.5, 0.35 * far, far),
                Rect::from_ltrb(-far, -0.7 * far, 60.25, 50.5),
            ] {
                let shape = RRect::from_rect_circular(bounds, 9.0);
                let slot = ClipSlot::rrect(shape, &DMat4::IDENTITY, false).expect("it has a slot");
                let [scale_x, scale_y, offset_x, offset_y] = slot.middle;
                let mut in_middle = 0;
                for (x, y) in (0..80).flat_map(|y: u16| (0..80).map(move |x: u16| (x, y))) {
                    let place = [
                        (f32::from(x) + 0.5) * scale_x + offset_x,
                        (f32::from(y) + 0.5) * scale_y + offset_y,
                    ];
                    if place.iter().all(|along| along.abs() < 1.0) {
                        in_middle += 1;
                        let is_whole = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].iter().all(
                            |(to_x, to_y)| {
                                shape.contains(Point::new(f64::from(x) + to_x, f64::from(y) + to_y))
                            },
                        );
                        assert!(is_whole, "the pixel at {x}, {y} is cut by {bounds:?}");
                    }
                }
                assert!(in_middle >= 2000, "{in_middle} pixels of {bounds:?}");
            }
        }
    }

    /// A shape moved by whole pixels is the one recorded there, whatever its corners are and however it is turned.
    ///
    /// Red-check: leave where the corners begin, or the middle, behind, or move it along the axes of the screen.
    /// ```diff
    /// src/record/clip_slot.rs
    /// -turn_down: self.turn_down.map(|turn| turn + along[1]),
    /// ```
    /// ```diff
    /// src/record/clip_slot.rs
    /// -turn_across: self.turn_across + along[0],
    /// ```
    /// ```diff
    /// src/record/clip_slot.rs
    /// -offset_x - along[0] * scale_x,
    /// +offset_x,
    /// ```
    /// ```diff
    /// src/record/clip_slot.rs
    /// -down_x * right + down_y * down,
    /// +down,
    /// ```
    #[test]
    fn a_shape_moves_by_whole_pixels() {
        use crate::tests::support::Numbers;

        let mut told = 0;
        for seed in 1..=2000 {
            let mut random = Numbers::new(seed);
            let mut real = |bound: u32| f64::from(random.below(bound * 16)) / 16.0;
            let bounds = Rect::from_ltrb(0.0, 0.0, 20.0 + real(60), 20.0 + real(60));
            let [tl, tr, br, bl] = [(); 4].map(|()| Radius::elliptical(real(12), real(12)));
            let turn = if real(2) < 1.0 { 0.0 } else { real(6) };
            let squircle = real(2) < 0.5;
            let by = [real(300).floor() - 150.0, real(300).floor() - 150.0];
            let at = [real(99), real(99)];
            let slot = |[x, y]: [f64; 2]| {
                let place =
                    DMat4::from_translation(glam::dvec3(x, y, 0.0)) * DMat4::from_rotation_z(turn);
                if squircle {
                    let shape = RSuperellipse::from_rect_and_corners(bounds, tl, tr, br, bl);
                    ClipSlot::rsuperellipse(shape, &place, false)
                } else {
                    let shape = RRect::from_rect_and_corners(bounds, tl, tr, br, bl);
                    ClipSlot::rrect(shape, &place, false)
                }
            };
            let (Some(shift), Some(here), Some(there)) = (
                PixelShift::by(by.map(|by| by as i64)),
                slot(at),
                slot([at[0] + by[0], at[1] + by[1]]),
            ) else {
                continue;
            };
            let moved = here.shifted(shift);
            assert_eq!(moved.kind, there.kind);
            let numbers = |slot: ClipSlot| bytemuck::cast::<ClipSlot, [f32; 24]>(slot);
            for (at, (one, other)) in std::iter::zip(numbers(moved), numbers(there)).enumerate() {
                assert!(
                    one == other || (one - other).abs() <= 1e-3,
                    "seed {seed}, number {at}: {one} for {other}\n{moved:?}\n{there:?}"
                );
            }
            told += 1;
        }
        assert!(told > 300, "{told} shapes");
    }

    #[test]
    fn a_shape_tells_the_part_of_a_box_it_covers() {
        let slot = |radii: [Radius; 4], turn: f64| {
            let bounds = Rect::from_ltrb(0.0, 0.0, 40.0, 60.0);
            let [tl, tr, br, bl] = radii;
            let shape = RRect::from_rect_and_corners(bounds, tl, tr, br, bl);
            ClipSlot::rrect(shape, &DMat4::from_rotation_z(turn), false).expect("a slot")
        };
        // Of the largest corner, 10 by 20, 2.93 and 5.86 pixels lie outside.
        let mut radii = [Radius::elliptical(4.0, 4.0); 4];
        radii[2] = Radius::elliptical(10.0, 20.0);
        let upright = slot(radii, 0.0);
        let boxed = |edges: [f32; 4]| PixelBox::from(edges);
        for (drawn, part) in [
            ([10.0, 20.0, 30.0, 30.0], Some([10.0, 20.0, 30.0, 30.0])),
            ([-5.0, -5.0, 45.0, 65.0], Some([3.0, 6.0, 37.0, 54.0])),
            ([-5.0, 20.0, 20.0, 30.0], Some([3.0, 20.0, 20.0, 30.0])),
            ([50.0, 20.0, 60.0, 30.0], None),
        ] {
            assert_eq!(
                upright.part_held(boxed(drawn)),
                part.map(boxed),
                "{drawn:?}"
            );
        }
        let turned = slot(radii, 0.3);
        assert_eq!(turned.part_held(boxed([-30.0, -5.0, 45.0, 75.0])), None);
    }

    /// A shape holds a box of pixels exactly where it holds each point of it, whatever its
    /// corners are and however it is turned: told against the shape itself, at the points a
    /// tenth of a pixel inside the box and as far outside it.
    ///
    /// Red-check: without the corners a box in one is held; with both corners of a
    /// side parted at one height, or the last ones measured from the first side, boxes
    /// beside them are told wrong.
    /// ```diff
    /// src/record/clip_slot.rs
    /// -        if radii[0] <= 0.0 || past[0] <= 0.0 || past[1] <= 0.0 {
    /// +        if true {
    /// ```
    /// ```diff
    /// src/record/clip_slot.rs
    /// -        let is_below = at[1] > self.turn_down[usize::from(is_last)];
    /// +        let is_below = at[1] > self.turn_down[0];
    /// ```
    /// ```diff
    /// src/record/clip_slot.rs
    /// -                    within_last[0]
    /// +                    within_first[0]
    /// ```
    #[test]
    fn a_shape_holds_a_box_it_covers_whole_and_no_other() {
        use crate::tests::support::Numbers;
        use flui_foundation::geometry::Point;

        const NEAR: f64 = 0.1;
        let mut told = [0_u32; 2];
        for seed in 1..=4000 {
            let mut random = Numbers::new(seed);
            let mut real = |bound: u32| f64::from(random.below(bound * 16)) / 16.0;
            let size = [20.0 + real(60), 20.0 + real(60)];
            let bounds =
                Rect::from_ltrb(-size[0] / 2.0, -size[1] / 2.0, size[0] / 2.0, size[1] / 2.0);
            let corners = [(); 4].map(|()| Radius::elliptical(real(24), real(24)));
            let squircle = real(2) < 0.5;
            let turn = if real(2) < 1.0 { 0.0 } else { real(6) };
            let transform = DMat4::from_translation(glam::dvec3(50.0 + real(1), 50.0, 0.0))
                * DMat4::from_rotation_z(turn);
            let [tl, tr, br, bl] = corners;
            let rounded = RRect::from_rect_and_corners(bounds, tl, tr, br, bl).normalized();
            let curved = RSuperellipse::from_rect_and_corners(bounds, tl, tr, br, bl).normalized();
            let slot = if squircle {
                ClipSlot::rsuperellipse(curved, &transform, false)
            } else {
                ClipSlot::rrect(rounded, &transform, false)
            };
            let Some(slot) = slot else {
                continue;
            };
            let to_local = transform.inverse();
            let has = |x: f64, y: f64| {
                let at = to_local.transform_point3(glam::dvec3(x, y, 0.0));
                let at = Point::new(at.x, at.y);
                if squircle {
                    curved.contains(at)
                } else {
                    rounded.contains(at)
                }
            };
            for _ in 0..24 {
                let [left, top] = [real(80).floor() + 10.0, real(80).floor() + 10.0];
                let [right, bottom] = [left + 1.0 + real(30).floor(), top + 1.0 + real(30).floor()];
                let holds = |by: f64| {
                    let (left, top) = (left + by, top + by);
                    let (right, bottom) = (right - by, bottom - by);
                    (0..=32).map(|at| f64::from(at) / 32.0).all(|at| {
                        let (x, y) = (left + (right - left) * at, top + (bottom - top) * at);
                        has(x, top) && has(x, bottom) && has(left, y) && has(right, y)
                    })
                };
                let drawn = [left, top, right, bottom].map(|edge| edge as f32);
                let held = slot.holds(PixelBox::from(drawn));
                assert!(
                    if held { holds(NEAR) } else { !holds(-NEAR) },
                    "seed {seed}: {drawn:?} held {held} by {rounded:?} turned {turn}, squircle {squircle}"
                );
                told[usize::from(held)] += 1;
            }
        }
        assert!(
            told.iter().all(|&told| told > 5000),
            "both answers: {told:?}"
        );
        let card = RRect::from_rect_circular(Rect::from_ltrb(0.0, 0.0, 40.0, 40.0), 8.0);
        let slot = ClipSlot::rrect(card, &DMat4::IDENTITY, false).expect("a card has a slot");
        assert!(
            slot.holds(PixelBox::from([0.0, 8.0, 40.0, 32.0])),
            "a row as wide as the card"
        );
        assert!(
            !slot.holds(PixelBox::from([0.0, 0.0, 40.0, 32.0])),
            "one in its corners"
        );
        assert!(!slot.holds(PixelBox::from([0.0, 8.0, f32::INFINITY, 32.0])));
        assert!(!slot.holds(PixelBox::from([f32::NAN; 4])));
    }
}
