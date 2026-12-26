//! How far a filter draws past its input, whatever maps its space to the surface (ADR-0447 §6).

use super::{FilterLength, ImageFilter, TileMode};

/// How far a filter draws past its input: two lengths of the filter's own space, which the map
/// above it takes to the surface with the input, and device pixels, which no map above it scales.
///
/// It holds under any affine map: the input, moved by the filter's magnifiers where it has any, grown
/// by the lengths, mapped, and then grown by the pixels, covers all a renderer shows of the filter
/// there: a blur off the device's axes reads further ([`BlurKernel::reach`](super::BlurKernel::reach)),
/// and what it draws past five sigma is under a level of 255. A magnifier moves its input about its own
/// centre, which the reach does not say.
///
/// ```
/// use flui_painting::paint::{FilterLength, ImageFilter};
///
/// let blur = ImageFilter::blur_directional(FilterLength::new(4.0), FilterLength::ZERO);
/// let reach = blur.local_reach().expect("a blur with decal edges has a bound");
/// assert_eq!((reach.lengths(), reach.pixels()), ([20.0, 0.0], 1.0));
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalReach {
    lengths: [f64; 2],
    pixels: f64,
    magnification: f64,
}

impl LocalReach {
    /// The reach of a filter with no stage.
    const NOTHING: Self = Self {
        lengths: [0.0; 2],
        pixels: 0.0,
        magnification: 1.0,
    };

    /// The length along x and along y, in the filter's own space.
    #[must_use]
    pub const fn lengths(self) -> [f64; 2] {
        self.lengths
    }

    /// The device pixels its stages add past those lengths.
    #[must_use]
    pub const fn pixels(self) -> f64 {
        self.pixels
    }

    /// The factor its magnifiers scale what they take by: a length or a pixel the input already
    /// reaches past its own bounds is that many of it in the output.
    #[must_use]
    pub const fn magnification(self) -> f64 {
        self.magnification
    }

    /// The step the reach is on, which bounds it on every side.
    #[must_use]
    pub fn step(self) -> ReachStep {
        let [x, y] = self.lengths;
        ReachStep {
            length: power_of_two_above((x + y).max(ReachStep::SHORTEST)),
            pixels: power_of_two_above(self.pixels.max(1.0)),
        }
    }

    /// Grown by a kernel that reaches `[x, y]` in the space of the magnified input.
    fn grown(self, [x, y]: [f64; 2]) -> Self {
        let scale = self.magnification;
        Self {
            lengths: [self.lengths[0] + scale * x, self.lengths[1] + scale * y],
            pixels: self.pixels + 1.0,
            ..self
        }
    }

    /// The reach of the stages so far with `stage` after them.
    fn after(self, stage: &ImageFilter) -> Option<Self> {
        let reach = match stage {
            ImageFilter::Blur {
                sigma_x,
                sigma_y,
                tile_mode: TileMode::Decal,
            } => self.grown(
                [*sigma_x, *sigma_y].map(|sigma| ImageFilter::BLUR_REACH_PER_SIGMA * sigma.get()),
            ),
            // It fills all that is asked of it past its input.
            ImageFilter::Blur { .. } => return None,
            ImageFilter::Dilate { radius } | ImageFilter::Erode { radius } => {
                self.grown([*radius; 2].map(FilterLength::get))
            }
            // It draws inside the device box around its input (ADR-0467 §2), which under a turn
            // holds pixels the input's own box does not.
            ImageFilter::Program { .. } => self.grown([0.0; 2]),
            ImageFilter::Transform {
                transform,
                sampling,
            } => match transform.inverse_coefficients() {
                // The source is whole device pixels: one the input covers in part is read whole,
                // at most a pixel past it, and the read goes past its sample point by the
                // sampling's own reach.
                [shrunk, 0.0, 0.0, along_y, _, _] if shrunk == along_y && shrunk > 0.0 => Self {
                    lengths: self.lengths.map(|length| length / shrunk),
                    pixels: (self.pixels + 1.0 + sampling.reach()) / shrunk + 1.0,
                    magnification: self.magnification / shrunk,
                },
                _ => return None,
            },
            ImageFilter::Matrix(_) | ImageFilter::ColorAdjust(_) | ImageFilter::ColorLut(_) => self,
            ImageFilter::Compose(stages) => {
                return stages.iter().try_fold(self, Self::after);
            }
        };
        let [x, y] = reach.lengths;
        let finite = [x, y, reach.pixels, reach.magnification]
            .iter()
            .all(|number| number.is_finite());
        // Shrunk past what an `f64` holds, nothing is left to scale.
        (finite && reach.magnification > 0.0).then_some(reach)
    }
}

/// A bound of a [`LocalReach`] on every side and under any turn, in steps, so that a length that
/// animates seldom leaves the one it is on.
///
/// The sum of the two lengths, 16 at least, and the pixels, one at least, are each rounded up to a
/// power of two. The sum bounds the reach under a turn, where the box around a turned rectangle of
/// the two lengths, turned back, reaches past either of them.
///
/// ```
/// use flui_painting::paint::{FilterLength, ImageFilter};
///
/// let step = |sigma| {
///     let reach = ImageFilter::blur(FilterLength::new(sigma)).local_reach();
///     reach.expect("a blur with decal edges has a bound").step()
/// };
/// // Lengths of 20 and 20 are on the step of 64 units, with a pixel of two edges.
/// assert_eq!(step(4.0).margin(0.5), 65.0);
/// assert_eq!(step(4.0), step(6.0));
/// assert_ne!(step(4.0), step(7.0));
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReachStep {
    length: f64,
    pixels: f64,
}

impl ReachStep {
    /// The least sum of lengths a step holds: a blur that ends at zero leaves it seldom.
    const SHORTEST: f64 = 16.0;

    /// The bound in the filter's units, where a device pixel is `edge` of them: the length, and
    /// two of `edge` for each of the pixels, since a pixel turned back reaches past its side. Not
    /// finite where the step or the edge has no measure.
    #[must_use]
    pub fn margin(self, edge: f64) -> f64 {
        self.length + 2.0 * edge * self.pixels
    }
}

/// The least power of two that is not under `length`, which is one at least: infinity past the
/// greatest one an `f64` holds.
fn power_of_two_above(length: f64) -> f64 {
    const FRACTION: u64 = (1 << (f64::MANTISSA_DIGITS - 1)) - 1;
    let bits = length.to_bits();
    if bits & FRACTION == 0 {
        length
    } else {
        // The next exponent, with no fraction: past the last one it reads as infinity.
        f64::from_bits((bits | FRACTION) + 1)
    }
}

impl ImageFilter {
    /// The lengths of its sigma a renderer's blur along the device's axes reaches at most, a device pixel aside:
    /// [`BlurAxis::reach`](super::BlurAxis::reach) of a sigma is within that many of it and one
    /// more pixel, since a kernel is rounded up to whole pixels.
    pub const BLUR_REACH_PER_SIGMA: f64 = 5.0;

    /// How far this filter draws past its input, moved by its magnifiers.
    ///
    /// `None` for one that no length bounds: a filter with a transform that is not a uniform scale,
    /// with a blur whose tile mode is not [`TileMode::Decal`], which fills all that is asked of it, or
    /// with magnifiers past what an `f64` holds.
    #[must_use]
    pub fn local_reach(&self) -> Option<LocalReach> {
        LocalReach::NOTHING.after(self)
    }
}
