//! How the renderer draws one axis of a Gaussian blur (ADR-0506 §1).

/// How the renderer draws a Gaussian of some sigma along one axis: it halves
/// its input [`halvings`](Self::halvings) times, blurs that by the
/// [`sigma`](Self::sigma) left and doubles the result back.
///
/// The engine plans its passes from it, and the paint walk and the damage
/// closure take how far a blur reads and writes from
/// [`reach`](Self::reach), so none of them holds a rule of its own.
///
/// ```
/// use flui_painting::paint::BlurAxis;
///
/// let narrow = BlurAxis::of(2.0);
/// assert_eq!((narrow.halvings(), narrow.radius()), (0, 6));
///
/// let wide = BlurAxis::of(20.0);
/// assert_eq!(wide.halvings(), 3);
/// assert!(wide.reach() < 5.0 * 20.0 + 1.0);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurAxis {
    halvings: u32,
    sigma: f64,
}

impl BlurAxis {
    /// The most texels the Gaussian reads on each side of a pixel.
    pub const MAX_RADIUS: u32 = 10;

    /// The most times an axis is halved.
    pub const MAX_HALVINGS: u32 = 8;

    /// The largest sigma the renderer draws, in device pixels: a larger one,
    /// as content zoomed under its filter asks for, is drawn as this one. Along
    /// the axes it reads 2301 pixels to each side, so the input of a blur over a window
    /// of 3500 fits a texture of 8192. [`MAX_HALVINGS`](Self::MAX_HALVINGS)
    /// halvings leave it a kernel within [`MAX_RADIUS`](Self::MAX_RADIUS).
    pub const MAX_SIGMA: f64 = 540.0;

    /// The least sigma the renderer draws: a smaller one gives a pixel's
    /// neighbours under half a level of 255 and leaves the axis sharp.
    const MIN_SIGMA: f64 = 1.0 / 16.0;

    /// The variance, in the texels it starts from, that halving an axis and
    /// doubling it back adds: 3/4 for the `[1 3 3 1] / 8` of the halving and
    /// 3/4 for the `[3 1] / 4` of the doubling.
    const LEVEL_VARIANCE: f64 = 1.5;

    /// The least sigma left after a halving, in the halved texels. A step
    /// blurred by less shows which side of a texel it lies on.
    const MIN_SIGMA_LEFT: f64 = 1.5;

    /// The axis of a blur of `sigma` device pixels. A sigma that is not
    /// positive, NaN included, blurs nothing.
    #[must_use]
    pub fn of(sigma: f64) -> Self {
        // A pass carries its sigma as an `f32`, and a plan made from that
        // must be the one made from the `f64` it came from.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the rounding to the renderer's precision is the point"
        )]
        let sigma = sigma as f32;
        if sigma.is_nan() || f64::from(sigma) < Self::MIN_SIGMA {
            return Self {
                halvings: 0,
                sigma: 0.0,
            };
        }
        let sigma = f64::from(sigma).min(Self::MAX_SIGMA);
        let least = Self::MIN_SIGMA_LEFT * Self::MIN_SIGMA_LEFT;
        let mut variance = sigma * sigma;
        let mut halvings = 0;
        while halvings < Self::MAX_HALVINGS {
            let left = (variance - Self::LEVEL_VARIANCE) / 4.0;
            if left < least {
                break;
            }
            variance = left;
            halvings += 1;
        }
        Self {
            halvings,
            sigma: variance.sqrt(),
        }
    }

    /// The device pixels a texel covers once the axis is halved.
    pub(super) fn texel(self) -> f64 {
        f64::from(1_u32 << self.halvings)
    }

    /// The halvings of this axis that give each pixel of the result a deviation of at most `most`
    /// device pixels of their own.
    pub(super) fn halvings_within(self, most: f64) -> u32 {
        let added =
            |halvings: u32| (Self::LEVEL_VARIANCE / 3.0) * (4.0_f64.powi(halvings as i32) - 1.0);
        (1..=self.halvings)
            .take_while(|&halvings| added(halvings) <= most * most)
            .last()
            .unwrap_or(0)
    }

    /// The axis halved `halvings` times.
    pub(super) fn halved(self, halvings: u32) -> Self {
        Self { halvings, ..self }
    }

    /// The variance the levels leave to be drawn of a blur of `sigma` device pixels, in the
    /// texels the axis is halved to.
    pub(super) fn variance_left(self, sigma: f64) -> f64 {
        (0..self.halvings).fold(sigma * sigma, |variance, _| {
            (variance - Self::LEVEL_VARIANCE) / 4.0
        })
    }

    /// The axis halved as this one, with a Gaussian of `sigma` of its texels after.
    pub(super) fn leaving(self, sigma: f64) -> Self {
        Self {
            sigma: if sigma < Self::MIN_SIGMA { 0.0 } else { sigma },
            ..self
        }
    }

    /// How many times the axis is halved.
    #[must_use]
    pub fn halvings(self) -> u32 {
        self.halvings
    }

    /// The sigma of the Gaussian over the halved input, in its texels; zero
    /// for an axis that is not blurred.
    #[must_use]
    pub fn sigma(self) -> f64 {
        self.sigma
    }

    /// The texels the Gaussian reads on each side of a pixel: three of its
    /// sigma, rounded up.
    #[must_use]
    pub fn radius(self) -> u32 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a sigma left is under a third of MAX_RADIUS"
        )]
        let radius = (3.0 * self.sigma).ceil() as u32;
        radius.min(Self::MAX_RADIUS)
    }

    /// How far a pixel of the result reads its input, and so how far content
    /// spreads, in whole device pixels. It never falls as sigma grows and is
    /// at most `5 sigma + 1`.
    #[must_use]
    pub fn reach(self) -> f64 {
        let texel = 1_u32 << self.halvings;
        // A level reads a texel and a half of its own past what the level
        // under it reads, on the way down and again on the way up.
        f64::from(texel * self.radius() + 3 * (texel - 1))
    }
}
