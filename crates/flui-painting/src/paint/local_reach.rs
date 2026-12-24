//! How far a filter draws past its input, whatever maps its space to the surface (ADR-0447 §6).

use super::{FilterLength, ImageFilter, TileMode};

/// How far a filter draws past its input: two lengths of the filter's own space, which the map
/// above it takes to the surface with the input, and device pixels, which no map above it scales.
///
/// It holds under any affine map: the input, moved by the filter's magnifiers where it has any, grown
/// by the lengths, mapped, and then grown by the pixels, covers all a renderer draws of the filter
/// there. A magnifier moves its input about its own centre, which the reach does not say.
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

impl ImageFilter {
    /// The lengths of its sigma a renderer's blur reaches at most, a device pixel aside:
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
