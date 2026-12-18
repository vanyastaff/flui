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
pub(crate) const MAX_FILTER_CHAIN_STEPS: usize = 16;

/// The most `Compose` levels one filter nests.
pub(crate) const MAX_FILTER_CHAIN_DEPTH: usize = 8;

/// The largest device sigma a pass packs into its `f32` uniform.
const MAX_DEVICE_SIGMA: f32 = 1_048_576.0;

/// The refusal of a kernel the lengths map turns or shears.
pub(crate) const TURNED_KERNEL: &str =
    "a filter kernel under a rotation or shear needs a directional kernel";

/// Why a filter has no device chain.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChainRefusal {
    /// A value the device passes cannot hold.
    Geometry(GeometryError),
    /// A filter the host draws no pass for: a length that is not finite or
    /// negative, a turned kernel, a sampling without a lowering, a chain
    /// past [`MAX_FILTER_CHAIN_STEPS`] or [`MAX_FILTER_CHAIN_DEPTH`].
    Unsupported(&'static str),
}

impl ChainRefusal {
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
            Self::Geometry(error) => error.into(),
            Self::Unsupported(reason) => Error::UnsupportedBackdropFilter { reason },
        }
    }
}

/// Appends the device passes of `filter` to `out`, in the order they run.
///
/// `lengths` maps the filter's lengths to device pixels before any of its
/// transforms, and `matrix`, the 4x4 column-major map of the filter's space
/// to device pixels, gives each `Transform` leaf its device map.
pub(crate) fn lower_filter_chain<A>(
    filter: &ImageFilter,
    lengths: DMat2,
    matrix: &[f64; 16],
    out: &mut SmallVec<A>,
) -> Result<(), ChainRefusal>
where
    A: smallvec::Array<Item = ImageFilterPass>,
{
    let mut lowering = Lowering { lengths, matrix };
    lowering.leaf_or_compose(filter, 0, out)
}

struct Lowering<'m> {
    /// The lengths map in force at the next leaf.
    lengths: DMat2,
    matrix: &'m [f64; 16],
}

impl Lowering<'_> {
    fn leaf_or_compose<A>(
        &mut self,
        filter: &ImageFilter,
        depth: usize,
        out: &mut SmallVec<A>,
    ) -> Result<(), ChainRefusal>
    where
        A: smallvec::Array<Item = ImageFilterPass>,
    {
        if let ImageFilter::Compose(filters) = filter {
            if depth >= MAX_FILTER_CHAIN_DEPTH {
                return Err(ChainRefusal::Unsupported(
                    "a filter chain nests more than 8 compositions",
                ));
            }
            return filters
                .iter()
                .try_for_each(|filter| self.leaf_or_compose(filter, depth + 1, out));
        }
        if out.len() >= MAX_FILTER_CHAIN_STEPS {
            return Err(ChainRefusal::Unsupported(
                "a filter chain has more than 16 steps",
            ));
        }
        let pass = self.leaf(filter)?;
        out.push(pass);
        Ok(())
    }

    fn leaf(&mut self, filter: &ImageFilter) -> Result<ImageFilterPass, ChainRefusal> {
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
                    ResampleFilter::from_sampling(*sampling).ok_or(ChainRefusal::Unsupported(
                        "a transform image filter has no lowering for this sampling",
                    ))?;
                let map = device_map(transform, self.matrix).map_err(ChainRefusal::Geometry)?;
                // The map sends an output pixel to the input it shows; the
                // content moves by its inverse, and so do later lengths.
                let lengths = map.matrix2.inverse() * self.lengths;
                if !lengths.is_finite() {
                    return Err(ChainRefusal::Geometry(GeometryError::NonFinite {
                        context: "image filter lengths",
                    }));
                }
                self.lengths = lengths;
                ImageFilterPass::Resample { map, filter }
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

/// A length a filter states: finite and not negative.
fn stated_length(value: f64) -> Result<f64, ChainRefusal> {
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(ChainRefusal::Unsupported(
            "a filter length must be finite and nonnegative",
        ))
    }
}

/// `value` packed into a pass's `f32`, refused when packing loses it.
fn packed(value: f64, context: &'static str) -> Result<f32, ChainRefusal> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the packed value is checked against the f64 it came from"
    )]
    let packed = value as f32;
    if !packed.is_finite() || packed > MAX_DEVICE_SIGMA || (value != 0.0 && packed == 0.0) {
        return Err(ChainRefusal::Geometry(GeometryError::Unrepresentable {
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
fn device_sigmas(sigma_x: f64, sigma_y: f64, lengths: DMat2) -> Result<[f32; 2], ChainRefusal> {
    let variance = [
        stated_length(sigma_x)?.powi(2),
        stated_length(sigma_y)?.powi(2),
    ];
    let (column_x, column_y) = (lengths.x_axis, lengths.y_axis);
    let across = column_x.x.powi(2) * variance[0] + column_y.x.powi(2) * variance[1];
    let down = column_x.y.powi(2) * variance[0] + column_y.y.powi(2) * variance[1];
    let mixed = column_x.x * column_x.y * variance[0] + column_y.x * column_y.y * variance[1];
    if !across.is_finite() || !down.is_finite() || !mixed.is_finite() {
        return Err(ChainRefusal::Geometry(GeometryError::Unrepresentable {
            context: "image filter sigma",
        }));
    }
    // Public rotation matrices keep sin/cos roundoff at a quarter turn.
    if mixed.abs() > 16.0 * f64::EPSILON * (across + down) {
        return Err(ChainRefusal::Unsupported(TURNED_KERNEL));
    }
    Ok([
        packed(across.sqrt(), "image filter sigma")?,
        packed(down.sqrt(), "image filter sigma")?,
    ])
}

/// The device radii of a morphology box of half side `radius` under
/// `lengths`: the box stays a box only under a map that keeps or swaps the
/// axes.
fn device_radii(radius: f64, lengths: DMat2) -> Result<[f32; 2], ChainRefusal> {
    let radius = stated_length(radius)?;
    let (column_x, column_y) = (lengths.x_axis, lengths.y_axis);
    let keeps = axis_roundoff(column_x.y, column_x.x) && axis_roundoff(column_y.x, column_y.y);
    let swaps = axis_roundoff(column_x.x, column_x.y) && axis_roundoff(column_y.y, column_y.x);
    if !keeps && !swaps {
        return Err(ChainRefusal::Unsupported(TURNED_KERNEL));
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

    use super::{
        ChainRefusal, MAX_FILTER_CHAIN_DEPTH, MAX_FILTER_CHAIN_STEPS, TURNED_KERNEL,
        lower_filter_chain,
    };
    use crate::record::command_ir::{ImageFilterPass, MorphOp};

    const IDENTITY: [f64; 16] = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ];

    fn lower(filter: &ImageFilter, lengths: DMat2) -> Result<Vec<ImageFilterPass>, ChainRefusal> {
        let mut out: SmallVec<[ImageFilterPass; 4]> = SmallVec::new();
        lower_filter_chain(filter, lengths, &IDENTITY, &mut out)?;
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
        assert_eq!(refused, Err(ChainRefusal::Unsupported(TURNED_KERNEL)));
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
            Err(ChainRefusal::Unsupported(TURNED_KERNEL))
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
        let long = ImageFilter::Compose(vec![ImageFilter::blur(1.0); MAX_FILTER_CHAIN_STEPS + 1]);
        assert!(matches!(
            lower(&long, DMat2::IDENTITY),
            Err(ChainRefusal::Unsupported(_))
        ));
        let full = ImageFilter::Compose(vec![ImageFilter::blur(1.0); MAX_FILTER_CHAIN_STEPS]);
        assert_eq!(
            lower(&full, DMat2::IDENTITY).map(|passes| passes.len()),
            Ok(MAX_FILTER_CHAIN_STEPS)
        );
        let mut deep = ImageFilter::blur(1.0);
        for _ in 0..=MAX_FILTER_CHAIN_DEPTH {
            deep = ImageFilter::Compose(vec![deep]);
        }
        assert!(matches!(
            lower(&deep, DMat2::IDENTITY),
            Err(ChainRefusal::Unsupported(_))
        ));
        for filter in [
            ImageFilter::blur(f64::NAN),
            ImageFilter::dilate(f64::INFINITY),
            ImageFilter::blur_with_tile_mode(-1.0, 1.0, TileMode::Clamp),
        ] {
            assert_eq!(
                lower(&filter, DMat2::IDENTITY),
                Err(ChainRefusal::Unsupported(
                    "a filter length must be finite and nonnegative"
                )),
                "{filter:?}"
            );
        }
    }
}
