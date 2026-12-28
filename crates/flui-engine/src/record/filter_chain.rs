//! An `ImageFilter` lowered to the device passes a layer filter or a backdrop
//! runs (ADR-0468 §1).
//!
//! A filter is a tree: `Compose` nests, and its leaves run first to last. The
//! lowering walks it once, depth first, and emits one [`ImageFilterPass`] per
//! leaf in device pixels. A leaf's lengths (a blur's sigmas, a morphology's
//! radius, a program's reach) are its node's, and map to the device through
//! the lengths map in force at that leaf: the linear part of the map of the
//! filter's space composed with every `Transform` leaf before it, so a blur
//! after a magnifier blurs the magnified content by the magnified amount.
//!
//! A pass filters along the device axes, a blur's also along an oblique line,
//! so a blur is drawn as the map takes it. A morphology whose square the map
//! turns or shears off the axes is drawn by the box around it
//! ([`ImageFilter::device_radius`]), so no length and no transform refuses a
//! kernel. The answer says when one is ([`DrawnKernels`]).

use flui_foundation::geometry::Matrix4;
use flui_painting::paint::{
    BlurAxis, DeviceKernel, FilterLength, ImageFilter, MAX_MORPHOLOGY_RADIUS,
};
use glam::DMat2;
use smallvec::SmallVec;

use crate::{
    error::{Error, GeometryError},
    record::command_ir::{ImageFilterPass, MorphOp, RecordError},
    record::resample::{ResampleFilter, device_map},
};

/// The most leaves a filter chain lowers to. The chain is the user's: past
/// this it is refused before any plan walks it.
pub(crate) const MAX_STEPS: usize = 16;

/// The most `Compose` levels one filter nests.
pub(crate) const MAX_DEPTH: usize = 8;

/// Why a filter has no device chain.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Refusal {
    /// A device value the passes cannot hold.
    Geometry(GeometryError),
    /// A filter the host draws no pass for: a sampling without a lowering, a
    /// chain past [`MAX_STEPS`] or [`MAX_DEPTH`].
    Unsupported(&'static str),
}

impl Refusal {
    /// The recording failure of a layer filter refused for this.
    pub(crate) fn into_record_error(self) -> RecordError {
        match self {
            Self::Geometry(error) => RecordError::Geometry(error),
            Self::Unsupported(reason) => RecordError::ImageFilter(reason),
        }
    }

    /// The frame error of a backdrop filter refused for this.
    pub(crate) fn into_backdrop_error(self) -> Error {
        match self {
            Self::Geometry(error) => Error::from(error),
            Self::Unsupported(reason) => Error::UnsupportedBackdropFilter { reason },
        }
    }
}

/// How the morphologies of a lowered filter are drawn; a blur is always drawn as
/// it is stated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum DrawnKernels {
    /// Each as it is stated, or the filter holds none.
    Stated,
    /// One of them, the first the device axes do not hold, by the one whose
    /// box bounds it (ADR-0447 §5).
    Bounding {
        /// Its radius, in the filter's own space.
        stated: f64,
        /// The radii drawn, in device pixels.
        drawn: [f64; 2],
    },
}

/// Appends the device passes of `filter` to `out`, in the order they run.
///
/// `matrix`, the 4x4 column-major map of the filter's space to device pixels,
/// maps the filter's lengths by its linear part before any of its transforms,
/// and gives each `Transform` leaf its device map.
pub(crate) fn lower<A>(
    filter: &ImageFilter,
    matrix: &[f64; 16],
    out: &mut SmallVec<A>,
) -> Result<DrawnKernels, Refusal>
where
    A: smallvec::Array<Item = ImageFilterPass>,
{
    let mut lowering = Lowering {
        lengths: DMat2::from_cols_array(&[matrix[0], matrix[1], matrix[4], matrix[5]]),
        kernels: DrawnKernels::Stated,
        matrix,
    };
    lowering.leaf_or_compose(filter, 0, out)?;
    Ok(lowering.kernels)
}

struct Lowering<'m> {
    /// The lengths map in force at the next leaf.
    lengths: DMat2,
    /// How the kernels of the leaves so far are drawn.
    kernels: DrawnKernels,
    matrix: &'m [f64; 16],
}

impl Lowering<'_> {
    fn leaf_or_compose<A>(
        &mut self,
        filter: &ImageFilter,
        depth: usize,
        out: &mut SmallVec<A>,
    ) -> Result<(), Refusal>
    where
        A: smallvec::Array<Item = ImageFilterPass>,
    {
        if let ImageFilter::Compose(filters) = filter {
            if depth >= MAX_DEPTH {
                return Err(Refusal::Unsupported(
                    "a filter chain nests more than 8 compositions",
                ));
            }
            return filters
                .iter()
                .try_for_each(|filter| self.leaf_or_compose(filter, depth + 1, out));
        }
        if out.len() >= MAX_STEPS {
            return Err(Refusal::Unsupported(
                "a filter chain has more than 16 steps",
            ));
        }
        let pass = self.leaf(filter)?;
        out.push(pass);
        Ok(())
    }

    /// The half sides of the box a morphology of `radius` draws.
    fn device_radii(&mut self, radius: FilterLength) -> [f32; 2] {
        let kernel = ImageFilter::device_radius(radius, &length_map(self.lengths));
        if !kernel.is_exact() && self.kernels == DrawnKernels::Stated {
            self.kernels = DrawnKernels::Bounding {
                stated: radius.get(),
                drawn: kernel.lengths(),
            };
        }
        pass_lengths(kernel, MAX_MORPHOLOGY_RADIUS)
    }

    fn leaf(&mut self, filter: &ImageFilter) -> Result<ImageFilterPass, Refusal> {
        Ok(match filter {
            ImageFilter::Blur {
                sigma_x,
                sigma_y,
                tile_mode,
            } => {
                let kernel =
                    ImageFilter::device_sigma([*sigma_x, *sigma_y], &length_map(self.lengths));
                let [sigma_x, sigma_y] = pass_lengths(kernel, BlurAxis::MAX_SIGMA);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "a share of one, which an f32 holds to a ten millionth"
                )]
                let correlation = kernel.correlation() as f32;
                ImageFilterPass::Blur {
                    sigma_x,
                    sigma_y,
                    correlation,
                    tile_mode: *tile_mode,
                }
            }
            ImageFilter::Dilate { radius } => ImageFilterPass::Morph {
                radius: self.device_radii(*radius),
                op: MorphOp::Dilate,
            },
            ImageFilter::Erode { radius } => ImageFilterPass::Morph {
                radius: self.device_radii(*radius),
                op: MorphOp::Erode,
            },
            ImageFilter::Matrix(matrix) => ImageFilterPass::ColorMatrix(*matrix),
            ImageFilter::ColorAdjust(adjustment) => {
                ImageFilterPass::ColorMatrix(adjustment.to_color_matrix())
            }
            ImageFilter::ColorLut(lut) => ImageFilterPass::Lut(lut.clone()),
            ImageFilter::Transform {
                transform,
                sampling,
            } => {
                let filter =
                    ResampleFilter::from_sampling(*sampling).ok_or(Refusal::Unsupported(
                        "a transform image filter has no lowering for this sampling",
                    ))?;
                let map = device_map(transform, self.matrix).map_err(Refusal::Geometry)?;
                // The map sends an output pixel to the input it shows; the
                // content moves by its inverse, and so do later lengths.
                let lengths = map.matrix2.inverse() * self.lengths;
                if !lengths.is_finite() {
                    return Err(Refusal::Geometry(GeometryError::NonFinite {
                        context: "image filter lengths",
                    }));
                }
                self.lengths = lengths;
                ImageFilterPass::Resample { map, filter }
            }
            ImageFilter::Program { shader, reach } => {
                if !shader.is_finite() {
                    return Err(Refusal::Geometry(GeometryError::NonFinite {
                        context: "program image filter shader",
                    }));
                }
                let cols = self.lengths.to_cols_array();
                let (rx, ry) = reach
                    .mapped_device_reach(cols[0], cols[1], cols[2], cols[3])
                    .ok_or(Refusal::Geometry(GeometryError::NonFinite {
                        context: "program image filter reach",
                    }))?;
                let reach = [
                    packed(rx, "program image filter reach")?,
                    packed(ry, "program image filter reach")?,
                ];
                let node_to_device = glam::DAffine2::from_cols_array(&[
                    self.matrix[0],
                    self.matrix[1],
                    self.matrix[4],
                    self.matrix[5],
                    self.matrix[12],
                    self.matrix[13],
                ]);
                let det = node_to_device.matrix2.determinant();
                let device_to_node = if det.is_finite() && det.abs() > 1e-12 {
                    node_to_device.inverse()
                } else {
                    glam::DAffine2::IDENTITY
                };
                ImageFilterPass::Program(Box::new(crate::record::command_ir::ProgramFilterPass {
                    shader: shader.clone(),
                    reach,
                    device_to_node,
                }))
            }
            // A composition reaches only `leaf_or_compose`.
            ImageFilter::Compose(_) => {
                unreachable!("BUG: a composition is walked, not lowered as a leaf")
            }
        })
    }
}

/// A device `value` packed into a pass's `f32`, refused when packing loses
/// it.
fn packed(value: f64, context: &'static str) -> Result<f32, Refusal> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the packed value is checked against the f64 it came from"
    )]
    let packed = value as f32;
    if !packed.is_finite() || (value != 0.0 && packed == 0.0) {
        return Err(Refusal::Geometry(GeometryError::Unrepresentable {
            context,
        }));
    }
    Ok(packed)
}

/// The lengths of `kernel` as a pass holds them. One past `greatest`, which a
/// pass draws as `greatest`, is that already here, and one too small for an
/// `f32` is zero, which filters nothing: a value at the end of an animation
/// refuses no layer.
pub(crate) fn pass_lengths(kernel: DeviceKernel, greatest: f64) -> [f32; 2] {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "each length is at most `greatest`, a small whole number"
    )]
    kernel.lengths().map(|length| length.min(greatest) as f32)
}

/// `lengths` as the map `ImageFilter::device_sigma` and `device_radius` read.
fn length_map(lengths: DMat2) -> Matrix4 {
    let mut cells = [0.0; 16];
    [cells[0], cells[1], cells[4], cells[5]] = lengths.to_cols_array();
    [cells[10], cells[15]] = [1.0; 2];
    Matrix4::from(cells)
}

#[cfg(test)]
mod tests {
    use flui_painting::paint::{
        BlurAxis, FilterLength, FragmentProgram, ImageFilter, ImageSampling, ImageTransform,
        MAX_MORPHOLOGY_RADIUS,
    };
    use glam::DMat2;
    use smallvec::SmallVec;

    use super::{DrawnKernels, MAX_DEPTH, MAX_STEPS, Refusal};
    use crate::error::GeometryError;
    use crate::record::command_ir::{ImageFilterPass, MorphOp};

    /// The passes of `filter` under a map of its space whose linear part is
    /// `lengths`.
    fn lower(filter: &ImageFilter, lengths: DMat2) -> Result<Vec<ImageFilterPass>, Refusal> {
        lowered(filter, lengths).map(|(passes, _)| passes)
    }

    fn lowered(
        filter: &ImageFilter,
        lengths: DMat2,
    ) -> Result<(Vec<ImageFilterPass>, DrawnKernels), Refusal> {
        let mut out: SmallVec<[ImageFilterPass; 4]> = SmallVec::new();
        let kernels = super::lower(filter, &super::length_map(lengths).m, &mut out)?;
        Ok((out.into_vec(), kernels))
    }

    fn length(length: f64) -> FilterLength {
        FilterLength::new(length)
    }

    fn blur(sigma: f64) -> ImageFilter {
        ImageFilter::blur(length(sigma))
    }

    fn magnify(scale: f64) -> ImageFilter {
        ImageFilter::Transform {
            transform: ImageTransform::try_new(scale, 0.0, 0.0, scale, 0.0, 0.0)
                .expect("an invertible scale"),
            sampling: ImageSampling::Linear,
        }
    }

    fn turn(angle: f64) -> ImageFilter {
        let (sin, cos) = angle.sin_cos();
        ImageFilter::Transform {
            transform: ImageTransform::try_new(cos, sin, -sin, cos, 0.0, 0.0)
                .expect("an invertible rotation"),
            sampling: ImageSampling::Linear,
        }
    }

    /// A blur after a transform step blurs by the lengths that step maps
    /// to: `Compose(Transform(scale 2), Blur(4))` draws a device sigma of 8
    /// in a space that is the surface's, and of 24 in one a scale of 3 maps
    /// there.
    #[test]
    fn compose_transform_then_blur_blurs_by_the_composed_scale_on_the_layer_path() {
        let chain = ImageFilter::Compose(vec![magnify(2.0), blur(4.0)]);
        let layer = lower(&chain, DMat2::IDENTITY).expect("a layer chain lowers");
        assert!(
            matches!(layer[1], ImageFilterPass::Blur { sigma_x, sigma_y, .. }
                if sigma_x == 8.0 && sigma_y == 8.0),
            "{layer:?}"
        );
        let backdrop =
            lower(&chain, DMat2::from_diagonal(glam::DVec2::new(3.0, 3.0))).expect("lowers");
        assert!(
            matches!(backdrop[1], ImageFilterPass::Blur { sigma_x, sigma_y, .. }
                if sigma_x == 24.0 && sigma_y == 24.0),
            "{backdrop:?}"
        );
        // A blur before the transform keeps the base lengths.
        let before = lower(
            &ImageFilter::Compose(vec![blur(4.0), magnify(2.0)]),
            DMat2::IDENTITY,
        )
        .expect("lowers");
        assert!(
            matches!(before[0], ImageFilterPass::Blur { sigma_x, .. } if sigma_x == 4.0),
            "{before:?}"
        );
    }

    /// Non-uniform lengths stretch each axis of a blur and a morphology on
    /// its own; a quarter turn swaps them.
    #[test]
    fn a_kernel_takes_each_axis_of_its_lengths_map() {
        let stretch = DMat2::from_diagonal(glam::DVec2::new(2.0, 0.5));
        let passes = lower(
            &ImageFilter::Compose(vec![
                ImageFilter::blur_directional(length(3.0), length(4.0)),
                ImageFilter::dilate(length(6.0)),
            ]),
            stretch,
        )
        .expect("lowers");
        assert!(
            matches!(passes[0], ImageFilterPass::Blur { sigma_x, sigma_y, .. }
                if sigma_x == 6.0 && sigma_y == 2.0),
            "{passes:?}"
        );
        assert_eq!(
            passes[1],
            ImageFilterPass::Morph {
                radius: [12.0, 3.0],
                op: MorphOp::Dilate
            }
        );
        let quarter = DMat2::from_angle(std::f64::consts::FRAC_PI_2);
        let turned = lower(
            &ImageFilter::blur_directional(length(3.0), length(4.0)),
            quarter,
        )
        .expect("lowers");
        let ImageFilterPass::Blur {
            sigma_x, sigma_y, ..
        } = turned[0]
        else {
            panic!("a blur lowers to a blur: {turned:?}");
        };
        assert!((sigma_x - 4.0).abs() < 1e-5 && (sigma_y - 3.0).abs() < 1e-5);
    }

    /// A streak after an eighth of a turn has equal sigmas on the device axes, which
    /// go wholly together; an isotropic blur, whose covariance a turn
    /// keeps, has its own sigma and no slant.
    #[test]
    fn a_blur_after_a_rotating_transform_step_keeps_its_slant() {
        let turned = lower(
            &ImageFilter::Compose(vec![
                turn(std::f64::consts::FRAC_PI_4),
                ImageFilter::blur_directional(length(4.0), length(0.0)),
            ]),
            DMat2::IDENTITY,
        )
        .expect("a turned kernel is drawn");
        let ImageFilterPass::Blur {
            sigma_x,
            sigma_y,
            correlation,
            ..
        } = turned[1]
        else {
            panic!("a blur lowers to a blur: {turned:?}");
        };
        let half = 4.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!((sigma_x - half).abs() < 1e-5 && (sigma_y - half).abs() < 1e-5);
        assert!((correlation - 1.0).abs() < 1e-6, "{correlation}");
        let round = lower(
            &ImageFilter::Compose(vec![turn(0.3), blur(4.0)]),
            DMat2::IDENTITY,
        )
        .expect("a round Gaussian is the same under a turn");
        let ImageFilterPass::Blur {
            sigma_x,
            sigma_y,
            correlation,
            ..
        } = round[1]
        else {
            panic!("a blur lowers to a blur: {round:?}");
        };
        assert!((sigma_x - 4.0).abs() < 1e-5 && (sigma_y - 4.0).abs() < 1e-5);
        assert_eq!(correlation, 0.0);
    }

    /// A morphology under a turn draws the box around its turned square, and
    /// under a quarter turn that is the square itself.
    #[test]
    fn a_morphology_under_a_turn_draws_the_box_around_it() {
        let radii = |lengths| {
            let passes = lower(&ImageFilter::erode(length(2.0)), lengths).expect("lowers");
            let ImageFilterPass::Morph { radius, .. } = passes[0] else {
                panic!("a morphology lowers to a morphology: {passes:?}");
            };
            radius
        };
        let turned = radii(DMat2::from_angle(std::f64::consts::FRAC_PI_4));
        let half = 2.0 * std::f32::consts::SQRT_2;
        assert!((turned[0] - half).abs() < 1e-5 && (turned[1] - half).abs() < 1e-5);
        let quarter = radii(
            DMat2::from_angle(std::f64::consts::FRAC_PI_2)
                * DMat2::from_diagonal(glam::DVec2::new(3.0, 1.0)),
        );
        assert!((quarter[0] - 2.0).abs() < 1e-5 && (quarter[1] - 6.0).abs() < 1e-5);
    }

    /// The chain's length and nesting are bounded before anything walks it.
    #[test]
    fn a_chain_past_its_bounds_is_refused() {
        let long = ImageFilter::Compose(vec![blur(1.0); MAX_STEPS + 1]);
        assert!(matches!(
            lower(&long, DMat2::IDENTITY),
            Err(Refusal::Unsupported(_))
        ));
        let full = ImageFilter::Compose(vec![blur(1.0); MAX_STEPS]);
        assert_eq!(
            lower(&full, DMat2::IDENTITY).map(|passes| passes.len()),
            Ok(MAX_STEPS)
        );
        let mut deep = blur(1.0);
        for _ in 0..=MAX_DEPTH {
            deep = ImageFilter::Compose(vec![deep]);
        }
        assert!(matches!(
            lower(&deep, DMat2::IDENTITY),
            Err(Refusal::Unsupported(_))
        ));
    }

    /// No length refuses a filter: one past the greatest a pass draws, an
    /// `f32` or an `f64` is that greatest, stated or once its map scales it,
    /// and one too small for an `f32` filters nothing.
    #[test]
    fn a_length_past_what_a_pass_draws_is_the_greatest_it_draws() {
        const GREATEST: ([f32; 2], [f32; 2]) = (
            [BlurAxis::MAX_SIGMA as f32; 2],
            [MAX_MORPHOLOGY_RADIUS as f32; 2],
        );
        for (stated, scale, drawn) in [
            (2_000_000.0, 1.0, GREATEST),
            (1e300, 1.0, GREATEST),
            (f64::MAX, 10.0, GREATEST),
            (1e37, 100.0, GREATEST),
            (1e-30, 1e-20, ([0.0; 2], [0.0; 2])),
            (f64::MIN_POSITIVE, 1.0, ([0.0; 2], [0.0; 2])),
        ] {
            let passes = lower(
                &ImageFilter::Compose(vec![blur(stated), ImageFilter::dilate(length(stated))]),
                DMat2::from_diagonal(glam::DVec2::splat(scale)),
            )
            .expect("no length refuses a filter");
            assert!(
                matches!(passes[0], ImageFilterPass::Blur { sigma_x, sigma_y, .. }
                    if [sigma_x, sigma_y] == drawn.0),
                "{stated} by {scale}: {passes:?}"
            );
            assert_eq!(
                passes[1],
                ImageFilterPass::Morph {
                    radius: drawn.1,
                    op: MorphOp::Dilate
                },
                "{stated} by {scale}"
            );
        }
    }

    /// A program reads as far as its reach maps to, so a reach no `f32` holds
    /// has no length to stand for it: past the greatest, or lost to zero.
    #[test]
    fn a_program_reach_packing_loses_is_refused() {
        let program = FragmentProgram::try_new(
            "flat",
            "fn flui_fragment(_at: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
                return vec4<f32>(1.0);
            }",
            0,
        )
        .expect("a valid program");
        let filter =
            ImageFilter::try_program(program.shader(), 8.0, 2.0).expect("a reach within bounds");
        let reach_under = |scale: f64| {
            let passes = lower(&filter, DMat2::from_diagonal(glam::DVec2::splat(scale)))?;
            match passes.as_slice() {
                [ImageFilterPass::Program(pass)] => Ok(pass.reach),
                other => panic!("a program lowers to one pass, not {other:?}"),
            }
        };
        assert_eq!(reach_under(2.0), Ok([16.0, 4.0]));
        for scale in [1e40, 1e-60] {
            assert_eq!(
                reach_under(scale),
                Err(Refusal::Geometry(GeometryError::Unrepresentable {
                    context: "program image filter reach"
                })),
                "{scale}"
            );
        }
    }

    /// Each device length takes in the shear beside its axis, and a blur keeps
    /// how the axes go together.
    #[test]
    fn a_kernel_under_a_shear_takes_the_shear_in() {
        let skew = DMat2::from_cols(glam::DVec2::new(2.0, 0.0), glam::DVec2::new(1.5, 1.0));
        let passes = lower(
            &ImageFilter::Compose(vec![blur(2.0), ImageFilter::dilate(length(2.0))]),
            skew,
        )
        .expect("a sheared kernel is drawn");
        assert!(
            matches!(passes[0], ImageFilterPass::Blur { sigma_x, sigma_y, correlation, .. }
                if sigma_x == 5.0 && sigma_y == 2.0 && (correlation - 0.6).abs() < 1e-6),
            "{passes:?}"
        );
        assert_eq!(
            passes[1],
            ImageFilterPass::Morph {
                radius: [7.0, 2.0],
                op: MorphOp::Dilate
            }
        );
    }

    /// The answer names the first kernel of a chain that the device axes do
    /// not hold, as it is stated in the filter's space and as it is drawn, and
    /// no kernel that is drawn as it is stated: an uneven scale takes each
    /// axis by its own, and a turn keeps an even blur.
    #[test]
    fn a_chain_says_which_morphology_is_drawn_by_the_box_around_it() {
        let kernels = |filter: &ImageFilter, lengths| lowered(filter, lengths).expect("lowers").1;
        let uneven = DMat2::from_diagonal(glam::DVec2::new(2.0, 0.5));
        let quarter = DMat2::from_angle(std::f64::consts::FRAC_PI_2);
        let turned = DMat2::from_angle(0.3);
        let skew = DMat2::from_cols(glam::DVec2::new(2.0, 0.0), glam::DVec2::new(1.5, 1.0));
        let square = ImageFilter::dilate(length(3.0));
        let streak = ImageFilter::blur_directional(length(4.0), length(1.0));
        for (filter, lengths) in [
            (&blur(4.0), uneven),
            (&square, uneven),
            (&streak, uneven),
            (&streak, quarter),
            (&square, quarter),
            (&blur(4.0), turned),
            (&blur(4.0), skew),
            (&streak, turned),
            (&ImageFilter::Compose(Vec::new()), skew),
        ] {
            assert_eq!(
                kernels(filter, lengths),
                DrawnKernels::Stated,
                "{filter:?} under {lengths:?}"
            );
        }
        let skewed = [3.5 * 3.0, 3.0];
        for filter in [
            square.clone(),
            ImageFilter::Compose(vec![square.clone(), blur(2.0)]),
            ImageFilter::Compose(vec![blur(2.0), square.clone()]),
            ImageFilter::Compose(vec![square.clone(), ImageFilter::dilate(length(4.0))]),
        ] {
            assert_eq!(
                kernels(&filter, skew),
                DrawnKernels::Bounding {
                    stated: 3.0,
                    drawn: skewed
                },
                "{filter:?}"
            );
        }
        let after = ImageFilter::Compose(vec![ImageFilter::dilate(length(2.0)), turn(0.3), square]);
        let DrawnKernels::Bounding { stated, .. } = kernels(&after, DMat2::IDENTITY) else {
            panic!("a square after a turn is not drawn as stated");
        };
        assert!(
            (stated - 3.0).abs() < f64::EPSILON,
            "the exact kernel before it is not named"
        );
    }

    /// Lengths compose in the order the steps run: a turn then an unequal
    /// scale is not the scale then the turn, and two moving steps both act.
    #[test]
    fn transform_steps_compose_lengths_in_their_order() {
        let stretch = ImageFilter::Transform {
            transform: ImageTransform::try_new(2.0, 0.0, 0.0, 1.0, 0.0, 0.0)
                .expect("an invertible stretch"),
            sampling: ImageSampling::Linear,
        };
        let quarter = turn(std::f64::consts::FRAC_PI_2);
        // The content map of `[turn, stretch]` is stretch · turn: the blur's
        // x axis turns onto y, and its y axis onto x, where the stretch
        // doubles it.
        let turned_first = lower(
            &ImageFilter::Compose(vec![
                quarter.clone(),
                stretch.clone(),
                ImageFilter::blur_directional(length(3.0), length(1.0)),
            ]),
            DMat2::IDENTITY,
        )
        .expect("lowers");
        let ImageFilterPass::Blur {
            sigma_x, sigma_y, ..
        } = turned_first[2]
        else {
            panic!("a blur lowers to a blur: {turned_first:?}");
        };
        assert!(
            (sigma_x - 2.0).abs() < 1e-4 && (sigma_y - 3.0).abs() < 1e-4,
            "{sigma_x} {sigma_y}"
        );
        // `[stretch, turn]` is turn · stretch: the doubled x axis turns
        // onto y.
        let stretched_first = lower(
            &ImageFilter::Compose(vec![
                stretch,
                quarter,
                ImageFilter::blur_directional(length(3.0), length(1.0)),
            ]),
            DMat2::IDENTITY,
        )
        .expect("lowers");
        let ImageFilterPass::Blur {
            sigma_x, sigma_y, ..
        } = stretched_first[2]
        else {
            panic!("a blur lowers to a blur: {stretched_first:?}");
        };
        assert!(
            (sigma_x - 1.0).abs() < 1e-4 && (sigma_y - 6.0).abs() < 1e-4,
            "{sigma_x} {sigma_y}"
        );
        // Two magnifiers multiply.
        let twice = lower(
            &ImageFilter::Compose(vec![
                magnify(2.0),
                magnify(3.0),
                ImageFilter::dilate(length(1.0)),
            ]),
            DMat2::IDENTITY,
        )
        .expect("lowers");
        assert_eq!(
            twice[2],
            ImageFilterPass::Morph {
                radius: [6.0, 6.0],
                op: MorphOp::Dilate
            }
        );
    }
}
