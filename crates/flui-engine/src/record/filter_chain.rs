//! An `ImageFilter` lowered to the device passes a layer filter or a backdrop
//! runs (ADR-0468 §1).
//!
//! A filter is a tree: `Compose` nests, and its leaves run first to last. The
//! lowering walks it once, depth first, and emits one [`ImageFilterPass`] per
//! leaf in device pixels. A leaf's lengths (a blur's sigmas, a morphology's
//! radius) map to the device through the lengths map in force at that leaf:
//! the caller's base map composed with every `Transform` leaf before it, so a
//! blur after a magnifier blurs the magnified content by the magnified
//! amount. A layer filter's base is the identity, since its lengths are
//! device pixels until ADR-0447 §5 is built; a backdrop's is its
//! transform's linear part.
//!
//! A kernel the map does not keep axis-aligned has no device pass yet: a blur
//! whose device covariance is not diagonal, and a morphology whose box the map
//! turns or shears, are refused, never drawn axis-snapped.

use flui_painting::paint::ImageFilter;
use glam::DMat2;
use smallvec::SmallVec;

use crate::{
    error::{Error, GeometryError},
    filters::resample::{ResampleFilter, device_map},
    record::command_ir::{ImageFilterPass, MorphOp, RecordError},
};

/// The most leaves a filter chain lowers to. The chain is the user's: past
/// this it is refused before any plan walks it.
pub(crate) const MAX_STEPS: usize = 16;

/// The most `Compose` levels one filter nests.
pub(crate) const MAX_DEPTH: usize = 8;

/// The refusal of a kernel the lengths map turns or shears.
pub(crate) const TURNED_KERNEL: &str =
    "a filter kernel under a rotation or shear needs a directional kernel";

/// Why a filter has no device chain.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Refusal {
    /// A length the filter states that [`stated_length`] refuses.
    Length(GeometryError),
    /// A device value the passes cannot hold.
    Geometry(GeometryError),
    /// A filter the host draws no pass for: a turned kernel, a sampling
    /// without a lowering, a chain past [`MAX_STEPS`] or [`MAX_DEPTH`].
    Unsupported(&'static str),
}

impl Refusal {
    /// The recording failure of a layer filter refused for this.
    pub(crate) fn into_record_error(self) -> RecordError {
        match self {
            Self::Length(error) | Self::Geometry(error) => RecordError::Geometry(error),
            Self::Unsupported(reason) => RecordError::ImageFilter(reason),
        }
    }

    /// The frame error of a backdrop filter refused for this. A stated
    /// length the host cannot draw is a host floor of the backdrop, as its
    /// sampling and its surface format are.
    pub(crate) fn into_backdrop_error(self) -> Error {
        match self {
            Self::Length(_) => Error::UnsupportedBackdropFilter {
                reason: "a filter length must be finite, nonnegative and an f32",
            },
            Self::Geometry(error) => Error::from(error),
            Self::Unsupported(reason) => Error::UnsupportedBackdropFilter { reason },
        }
    }
}

/// A blur sigma or morphology radius as a filter states it, checked once for
/// a lone layer filter and for every leaf a chain lowers: finite, not
/// negative, and an `f32` that keeps a nonzero value nonzero. A device pass
/// caps what it draws (a morphology at its largest radius, a blur through its
/// reduced route), so no upper bound is refused here.
pub(crate) fn stated_length(value: f64) -> Result<f64, GeometryError> {
    if !value.is_finite() {
        return Err(GeometryError::NonFinite {
            context: "image filter parameter",
        });
    }
    if value < 0.0 {
        return Err(GeometryError::InvalidRadius);
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the packed value is checked against the f64 it came from"
    )]
    let packed = value as f32;
    if !packed.is_finite() || (value > 0.0 && packed == 0.0) {
        return Err(GeometryError::Unrepresentable {
            context: "image filter parameter",
        });
    }
    Ok(value)
}

/// Appends the device passes of `filter` to `out`, in the order they run.
///
/// `lengths` maps the filter's lengths to device pixels before any of its
/// transforms, and `matrix`, the 4x4 column-major map of the filter's space
/// to device pixels, gives each `Transform` leaf its device map.
pub(crate) fn lower<A>(
    filter: &ImageFilter,
    lengths: DMat2,
    matrix: &[f64; 16],
    out: &mut SmallVec<A>,
) -> Result<(), Refusal>
where
    A: smallvec::Array<Item = ImageFilterPass>,
{
    let program_lengths = DMat2::from_cols_array(&[matrix[0], matrix[1], matrix[4], matrix[5]]);
    let mut lowering = Lowering {
        lengths,
        program_lengths,
        matrix,
    };
    lowering.leaf_or_compose(filter, 0, out)
}

struct Lowering<'m> {
    /// The lengths map in force at the next leaf.
    lengths: DMat2,
    /// Node-to-device lengths map for `ImageFilter::Program` (ADR-0447 §5, ADR-0467 §2).
    program_lengths: DMat2,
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

    fn leaf(&mut self, filter: &ImageFilter) -> Result<ImageFilterPass, Refusal> {
        Ok(match filter {
            ImageFilter::Blur {
                sigma_x,
                sigma_y,
                tile_mode,
            } => {
                let [sigma_x, sigma_y] = device_sigmas(*sigma_x, *sigma_y, self.lengths)?;
                ImageFilterPass::Blur {
                    sigma_x,
                    sigma_y,
                    tile_mode: *tile_mode,
                }
            }
            ImageFilter::Dilate { radius } => ImageFilterPass::Morph {
                radius: device_radii(*radius, self.lengths)?,
                op: MorphOp::Dilate,
            },
            ImageFilter::Erode { radius } => ImageFilterPass::Morph {
                radius: device_radii(*radius, self.lengths)?,
                op: MorphOp::Erode,
            },
            ImageFilter::Matrix(matrix) => ImageFilterPass::ColorMatrix(matrix.values),
            ImageFilter::ColorAdjust(adjustment) => {
                ImageFilterPass::ColorMatrix(adjustment.to_color_matrix().values)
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
                let program_lengths = map.matrix2.inverse() * self.program_lengths;
                if !program_lengths.is_finite() {
                    return Err(Refusal::Geometry(GeometryError::NonFinite {
                        context: "image filter lengths",
                    }));
                }
                self.program_lengths = program_lengths;
                ImageFilterPass::Resample { map, filter }
            }
            ImageFilter::Program { shader, reach } => {
                if !shader.is_finite() {
                    return Err(Refusal::Geometry(GeometryError::NonFinite {
                        context: "program image filter shader",
                    }));
                }
                let cols = self.program_lengths.to_cols_array();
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
            #[cfg(debug_assertions)]
            ImageFilter::OverflowIndicator {
                overflow_h,
                overflow_v,
                ..
            } => {
                // Kept as a pass so the indices of its siblings stand.
                tracing::debug!(
                    overflow_h,
                    overflow_v,
                    "an overflow indicator inside a filter chain lowers to an identity pass"
                );
                ImageFilterPass::Identity
            }
        })
    }
}

/// A stated length of a leaf, refused as the leaf's.
fn leaf_length(value: f64) -> Result<f64, Refusal> {
    stated_length(value).map_err(Refusal::Length)
}

/// A device `value` packed into a pass's `f32`, refused when packing loses
/// it: a length the lengths map takes past `f32` or rounds to zero.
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

/// The device sigmas of a Gaussian of `sigma_x` and `sigma_y` under
/// `lengths`.
///
/// The device covariance is `L · diag(σx², σy²) · Lᵀ`. A separable pass draws
/// it exactly when it is diagonal: under a map that keeps or swaps the axes,
/// and for equal sigmas under a rotation with a uniform scale. Anything else
/// needs a directional kernel and is refused.
fn device_sigmas(sigma_x: f64, sigma_y: f64, lengths: DMat2) -> Result<[f32; 2], Refusal> {
    let variance = [leaf_length(sigma_x)?.powi(2), leaf_length(sigma_y)?.powi(2)];
    let (column_x, column_y) = (lengths.x_axis, lengths.y_axis);
    let across = column_x.x.powi(2) * variance[0] + column_y.x.powi(2) * variance[1];
    let down = column_x.y.powi(2) * variance[0] + column_y.y.powi(2) * variance[1];
    let mixed = column_x.x * column_x.y * variance[0] + column_y.x * column_y.y * variance[1];
    if !across.is_finite() || !down.is_finite() || !mixed.is_finite() {
        return Err(Refusal::Geometry(GeometryError::Unrepresentable {
            context: "image filter sigma",
        }));
    }
    // Public rotation matrices keep sin/cos roundoff at a quarter turn.
    if mixed.abs() > 16.0 * f64::EPSILON * (across + down) {
        return Err(Refusal::Unsupported(TURNED_KERNEL));
    }
    Ok([
        packed(across.sqrt(), "image filter sigma")?,
        packed(down.sqrt(), "image filter sigma")?,
    ])
}

/// The device radii of a morphology box of half side `radius` under
/// `lengths`: the box stays a box only under a map that keeps or swaps the
/// axes.
fn device_radii(radius: f64, lengths: DMat2) -> Result<[f32; 2], Refusal> {
    let radius = leaf_length(radius)?;
    let (column_x, column_y) = (lengths.x_axis, lengths.y_axis);
    let keeps = axis_roundoff(column_x.y, column_x.x) && axis_roundoff(column_y.x, column_y.y);
    let swaps = axis_roundoff(column_x.x, column_x.y) && axis_roundoff(column_y.y, column_y.x);
    if !keeps && !swaps {
        return Err(Refusal::Unsupported(TURNED_KERNEL));
    }
    // A row of the map sums what each column sends along its axis.
    let across = radius * (column_x.x.abs() + column_y.x.abs());
    let down = radius * (column_x.y.abs() + column_y.y.abs());
    Ok([
        packed(across, "image filter radius")?,
        packed(down, "image filter radius")?,
    ])
}

/// Whether `off_axis` is only rounding beside `on_axis`. Compared within one
/// column, so a large scale in the other column cannot hide a shear.
fn axis_roundoff(off_axis: f64, on_axis: f64) -> bool {
    off_axis.abs() <= 8.0 * f64::EPSILON * on_axis.abs()
}

#[cfg(test)]
mod tests {
    use flui_painting::paint::{ImageFilter, ImageSampling, ImageTransform, TileMode};
    use glam::DMat2;
    use smallvec::SmallVec;

    use super::{MAX_DEPTH, MAX_STEPS, Refusal, TURNED_KERNEL};
    use crate::{
        error::GeometryError,
        record::command_ir::{ImageFilterPass, MorphOp},
    };

    const IDENTITY: [f64; 16] = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ];

    fn lower(filter: &ImageFilter, lengths: DMat2) -> Result<Vec<ImageFilterPass>, Refusal> {
        let mut out: SmallVec<[ImageFilterPass; 4]> = SmallVec::new();
        super::lower(filter, lengths, &IDENTITY, &mut out)?;
        Ok(out.into_vec())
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
    /// to: `Compose(Transform(scale 2), Blur(4))` draws a device sigma of 8,
    /// on the layer path (base identity) and on the backdrop under a scale
    /// of 3 alike.
    #[test]
    fn compose_transform_then_blur_blurs_by_the_composed_scale_on_the_layer_path() {
        let chain = ImageFilter::Compose(vec![magnify(2.0), ImageFilter::blur(4.0)]);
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
            &ImageFilter::Compose(vec![ImageFilter::blur(4.0), magnify(2.0)]),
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
                ImageFilter::blur_directional(3.0, 4.0),
                ImageFilter::dilate(6.0),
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
        let turned = lower(&ImageFilter::blur_directional(3.0, 4.0), quarter).expect("lowers");
        let ImageFilterPass::Blur {
            sigma_x, sigma_y, ..
        } = turned[0]
        else {
            panic!("a blur lowers to a blur: {turned:?}");
        };
        assert!((sigma_x - 4.0).abs() < 1e-5 && (sigma_y - 3.0).abs() < 1e-5);
    }

    /// An anisotropic blur after a turning transform step is refused; an
    /// isotropic one, whose covariance a turn keeps, lowers to its own sigma.
    #[test]
    fn a_blur_after_a_rotating_transform_step_is_refused_not_axis_snapped() {
        let refused = lower(
            &ImageFilter::Compose(vec![turn(0.3), ImageFilter::blur_directional(4.0, 1.0)]),
            DMat2::IDENTITY,
        );
        assert_eq!(refused, Err(Refusal::Unsupported(TURNED_KERNEL)));
        let round = lower(
            &ImageFilter::Compose(vec![turn(0.3), ImageFilter::blur(4.0)]),
            DMat2::IDENTITY,
        )
        .expect("a round Gaussian is the same under a turn");
        let ImageFilterPass::Blur {
            sigma_x, sigma_y, ..
        } = round[1]
        else {
            panic!("a blur lowers to a blur: {round:?}");
        };
        assert!((sigma_x - 4.0).abs() < 1e-5 && (sigma_y - 4.0).abs() < 1e-5);
    }

    /// A morphology box under a turn is refused as a blur is, and a quarter
    /// turn keeps it a box.
    #[test]
    fn a_morphology_under_a_turn_is_refused_like_a_blur() {
        assert_eq!(
            lower(&ImageFilter::erode(2.0), DMat2::from_angle(0.01)),
            Err(Refusal::Unsupported(TURNED_KERNEL))
        );
        let quarter = lower(
            &ImageFilter::erode(2.0),
            DMat2::from_angle(std::f64::consts::FRAC_PI_2)
                * DMat2::from_diagonal(glam::DVec2::new(3.0, 1.0)),
        )
        .expect("a quarter turn keeps the box");
        let ImageFilterPass::Morph { radius, .. } = quarter[0] else {
            panic!("a morphology lowers to a morphology: {quarter:?}");
        };
        assert!((radius[0] - 2.0).abs() < 1e-5 && (radius[1] - 6.0).abs() < 1e-5);
    }

    /// The chain's length and nesting are bounded before anything walks it,
    /// and a length the user states that is not finite is a host floor.
    #[test]
    fn a_chain_past_its_bounds_or_with_a_nonfinite_length_is_refused() {
        let long = ImageFilter::Compose(vec![ImageFilter::blur(1.0); MAX_STEPS + 1]);
        assert!(matches!(
            lower(&long, DMat2::IDENTITY),
            Err(Refusal::Unsupported(_))
        ));
        let full = ImageFilter::Compose(vec![ImageFilter::blur(1.0); MAX_STEPS]);
        assert_eq!(
            lower(&full, DMat2::IDENTITY).map(|passes| passes.len()),
            Ok(MAX_STEPS)
        );
        let mut deep = ImageFilter::blur(1.0);
        for _ in 0..=MAX_DEPTH {
            deep = ImageFilter::Compose(vec![deep]);
        }
        assert!(matches!(
            lower(&deep, DMat2::IDENTITY),
            Err(Refusal::Unsupported(_))
        ));
        for (filter, error) in [
            (
                ImageFilter::blur(f64::NAN),
                GeometryError::NonFinite {
                    context: "image filter parameter",
                },
            ),
            (
                ImageFilter::dilate(f64::INFINITY),
                GeometryError::NonFinite {
                    context: "image filter parameter",
                },
            ),
            (
                ImageFilter::blur_with_tile_mode(-1.0, 1.0, TileMode::Clamp),
                GeometryError::InvalidRadius,
            ),
            (
                ImageFilter::erode(1e300),
                GeometryError::Unrepresentable {
                    context: "image filter parameter",
                },
            ),
        ] {
            assert_eq!(
                lower(&ImageFilter::Compose(vec![filter.clone()]), DMat2::IDENTITY),
                Err(Refusal::Length(error)),
                "{filter:?}"
            );
        }
    }

    /// A Compose step takes what a lone layer filter takes: a length past
    /// any device cap lowers, and the pass caps what it draws.
    #[test]
    fn a_composed_length_is_held_to_the_lone_filters_rule() {
        let large = ImageFilter::Compose(vec![
            ImageFilter::blur(2_000_000.0),
            ImageFilter::dilate(2_000_000.0),
        ]);
        let passes = lower(&large, DMat2::IDENTITY).expect("a lone filter's lengths lower");
        assert_eq!(
            passes[1],
            ImageFilterPass::Morph {
                radius: [2_000_000.0; 2],
                op: MorphOp::Dilate
            }
        );
    }

    /// A device length the lengths map takes past `f32` or rounds to zero
    /// is refused at packing, though each stated length is an `f32`.
    #[test]
    fn a_device_length_packing_loses_is_refused() {
        let unrepresentable = |context| {
            Err(Refusal::Geometry(GeometryError::Unrepresentable {
                context,
            }))
        };
        assert_eq!(
            lower(
                &ImageFilter::blur(1e38),
                DMat2::from_diagonal(glam::DVec2::splat(10.0))
            ),
            unrepresentable("image filter sigma")
        );
        assert_eq!(
            lower(
                &ImageFilter::blur(1e-30),
                DMat2::from_diagonal(glam::DVec2::splat(1e-20))
            ),
            unrepresentable("image filter sigma")
        );
        assert_eq!(
            lower(
                &ImageFilter::dilate(1e37),
                DMat2::from_diagonal(glam::DVec2::splat(100.0))
            ),
            unrepresentable("image filter radius")
        );
        assert_eq!(
            lower(
                &ImageFilter::dilate(1e-30),
                DMat2::from_diagonal(glam::DVec2::splat(1e-20))
            ),
            unrepresentable("image filter radius")
        );
    }

    /// A shear is refused for a morphology even where the other column's
    /// scale would hide it, and for a blur whose covariance it skews.
    #[test]
    fn a_kernel_under_a_shear_is_refused() {
        let hidden = DMat2::from_cols(glam::DVec2::new(1e15, 0.0), glam::DVec2::new(1.0, 1.0));
        assert_eq!(
            lower(&ImageFilter::dilate(1.0), hidden),
            Err(Refusal::Unsupported(TURNED_KERNEL))
        );
        let skew = DMat2::from_cols(glam::DVec2::new(2.0, 0.0), glam::DVec2::new(0.5, 1.0));
        assert_eq!(
            lower(&ImageFilter::blur(3.0), skew),
            Err(Refusal::Unsupported(TURNED_KERNEL))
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
                ImageFilter::blur_directional(3.0, 1.0),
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
                ImageFilter::blur_directional(3.0, 1.0),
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
            &ImageFilter::Compose(vec![magnify(2.0), magnify(3.0), ImageFilter::dilate(1.0)]),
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
