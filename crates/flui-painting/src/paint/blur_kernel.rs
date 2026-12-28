//! How the renderer draws a Gaussian whose long axis lies off the device's (ADR-0447 §5).

use super::{BlurAxis, DeviceKernel};

/// How the renderer draws a Gaussian blur of the plane: each axis halved as a [`BlurAxis`] says,
/// blurred along the axes, and, where the axes do not hold it, along one oblique line too.
///
/// A Gaussian of covariance `[[a, b], [b, d]]` is one along the x axis, of variance `a - b²/d`,
/// after one along the line `(b/d, 1)`, whose variance down the y axis is `d`, or the same with the
/// axes exchanged (Geusebroek, Smeulders and van de Weijer, "Fast anisotropic Gauss filtering", IEEE
/// Transactions on Image Processing 12(8), 2003). The line runs along the axis of the greater
/// variance, so it moves at most a texel aside for each it takes.
///
/// ```
/// use flui_foundation::geometry::Matrix4;
/// use flui_painting::paint::{BlurKernel, FilterLength, ImageFilter};
///
/// let streak = [FilterLength::new(8.0), FilterLength::ZERO];
/// let turned = Matrix4::rotation_z(std::f64::consts::FRAC_PI_4);
/// let kernel = BlurKernel::of(ImageFilter::device_sigma(streak, &turned));
/// let line = kernel.line().expect("no device axis holds a streak turned by an eighth");
/// assert!(line.direction().iter().all(|along| (along - 1.0).abs() < 1e-9));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurKernel {
    axes: [BlurAxis; 2],
    line: Option<BlurLine>,
    reach: [f64; 2],
}

impl BlurKernel {
    /// The least correlation drawn along a line. The kernel of a smaller one has the stated
    /// deviations along the axes and is turned by less than a pass can show.
    const MIN_CORRELATION: f64 = 1.0 / 512.0;

    /// The part of its length that the halvings of an axis may soften a kernel by across it: a pixel for a
    /// streak of sigma 48.
    const SHARPNESS: f64 = 48.0;

    /// The pixels a blur along a line reaches for each of its sigma, and those past them that its
    /// passes round up to. `a_kernel_reads_within_its_reach` holds both.
    const LINE_REACH: [f64; 2] = [8.25, 8.0];

    /// How the renderer draws `kernel`, the sigmas of a blur on the device.
    #[must_use]
    pub fn of(kernel: DeviceKernel) -> Self {
        Self::of_sigma(kernel.lengths(), kernel.correlation())
    }

    /// The kernel of the blur whose deviations along the device axes are `sigma` and whose
    /// covariance is `correlation` times their product. One past `-1.0..=1.0` is taken as the
    /// nearest of these, and one that is not a number as none.
    #[must_use]
    pub fn of_sigma(sigma: [f64; 2], correlation: f64) -> Self {
        let axes = sigma.map(BlurAxis::of);
        let correlation = correlation.clamp(-1.0, 1.0);
        let is_oblique = correlation.abs() >= Self::MIN_CORRELATION;
        if !is_oblique || axes.iter().any(|axis| axis.sigma() == 0.0) {
            return Self {
                axes,
                line: None,
                reach: axes.map(BlurAxis::reach),
            };
        }
        let sigma = sigma.map(|sigma| sigma.min(BlurAxis::MAX_SIGMA));
        // What lies along the kernel stays sharp across it, so an axis is halved as often as its
        // deviation at one place of the other axis allows. A halving past that softens the kernel
        // across by a small share of its length, and a quarter of the pixels draw it.
        let across = ((1.0 - correlation) * (1.0 + correlation)).sqrt();
        let length = sigma[0].hypot(sigma[1]);
        let halved = [0, 1].map(|axis: usize| {
            let alone = BlurAxis::of(sigma[axis]);
            let softened = length / Self::SHARPNESS * (length / sigma[1 - axis]);
            let sharp = BlurAxis::of(sigma[axis] * across).halvings();
            alone.halved(sharp.max(alone.halvings_within(softened)))
        });
        let left = [0, 1].map(|axis: usize| halved[axis].variance_left(sigma[axis]));
        let texels = halved.map(BlurAxis::texel);
        let covariance = correlation * (sigma[0] / texels[0]) * (sigma[1] / texels[1]);

        let along = usize::from(left[1] >= left[0]);
        let beside = 1 - along;
        // Where a pass reads between texels its fetch blurs them a little, which the line and the
        // axis beside it are narrowed by, as far as that leaves the kernel its slant. How much
        // depends on the line, and settles in a few rounds.
        let mut line = BlurLine {
            direction: [1.0; 2],
            sigma: 0.0,
        };
        let mut fetched = [0.0; 2];
        for _ in 0..4 {
            let variance = (left[along] - fetched[along]).max(covariance.abs());
            line.sigma = variance.sqrt();
            line.direction[beside] = covariance / variance;
            fetched = line.fetched_variance();
        }
        let drawn = (line.sigma * line.direction[beside]).powi(2) + fetched[beside];
        let mut axes = halved.map(|axis| axis.leaving(0.0));
        axes[beside] = halved[beside].leaving((left[beside] - drawn).max(0.0).sqrt());
        let [per_sigma, more] = Self::LINE_REACH;
        Self {
            axes,
            line: Some(line),
            reach: sigma.map(|sigma| (per_sigma * sigma + more).ceil()),
        }
    }

    /// How each device axis is halved and what is blurred along it alone: along x, then along y.
    #[must_use]
    pub const fn axes(self) -> [BlurAxis; 2] {
        self.axes
    }

    /// What is blurred after the axes, along a line that is neither of them; `None` where the axes
    /// hold the kernel.
    #[must_use]
    pub const fn line(self) -> Option<BlurLine> {
        self.line
    }

    /// How far a pixel of the result reads its input along each device axis, and so how far
    /// content spreads, in whole device pixels. Neither falls as the sigma of its axis grows.
    #[must_use]
    pub const fn reach(self) -> [f64; 2] {
        self.reach
    }
}

/// A Gaussian along an oblique line, over the texels the axes are halved to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurLine {
    direction: [f64; 2],
    sigma: f64,
}

/// One pass of a [`BlurLine`]: a Gaussian over places [`stride`](Self::stride) steps of the line
/// apart.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct LineStep {
    /// The steps between the places it weighs.
    pub stride: f64,
    /// Its sigma, in strides.
    pub sigma: f64,
    /// The places it weighs on each side of a texel.
    pub radius: u32,
}

impl BlurLine {
    /// The most passes a line takes.
    pub const MAX_STEPS: usize = 4;

    /// The places a pass weighs on each side of a texel, at most.
    const PLACES: u32 = 5;

    /// The sigma of the widest pass, in its strides: a third of the places on a side.
    const WIDEST: f64 = Self::PLACES as f64 / 3.0;

    /// How much wider each pass past the first makes the blur before it, at most. Its places then
    /// lie no more than 1.75 sigma of that blur apart, and what it blurred summed over places that
    /// far apart is a Gaussian within a third of a percent.
    const GROWTH: f64 = 3.05;

    /// A step of the line in texels, one along an axis and at most one along the other.
    #[must_use]
    pub const fn direction(self) -> [f64; 2] {
        self.direction
    }

    /// The texels past its own that `step` reads along each axis.
    #[must_use]
    pub fn reach_of(self, step: LineStep) -> [f64; 2] {
        self.direction
            .map(|along| (step.stride * f64::from(step.radius) * along.abs()).ceil())
    }

    /// The passes that draw it, in order. A pass weighs a few places, so a line longer than one
    /// holds takes wider passes over the blur of the first, each as much wider as the others.
    pub fn steps(self) -> impl Iterator<Item = LineStep> {
        let longer = self.sigma / Self::WIDEST;
        let wider = (0..Self::MAX_STEPS as i32 - 1)
            .find(|&wider| longer <= Self::GROWTH.powi(wider))
            .unwrap_or(Self::MAX_STEPS as i32 - 1);
        let growth = if wider == 0 {
            1.0
        } else {
            longer.powf(f64::from(wider).recip())
        };
        (0..=wider).map(move |step| {
            if step == 0 {
                let sigma = self.sigma.min(Self::WIDEST);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a whole number of texels, at most PLACES"
                )]
                let radius = (3.0 * sigma).ceil() as u32;
                return LineStep {
                    stride: 1.0,
                    sigma,
                    radius: radius.min(Self::PLACES),
                };
            }
            let before = Self::WIDEST * growth.powi(step - 1);
            let added = before * ((growth - 1.0) * (growth + 1.0)).sqrt();
            LineStep {
                stride: added / Self::WIDEST,
                sigma: Self::WIDEST,
                radius: Self::PLACES,
            }
        })
    }

    /// The variance along each axis that reading between texels adds to the passes: a bilinear
    /// fetch a share `f` past a texel adds `f (1 - f)`.
    fn fetched_variance(self) -> [f64; 2] {
        self.steps().fold([0.0; 2], |variance, step| {
            let weight = |place: u32| (-0.5 * (f64::from(place) / step.sigma).powi(2)).exp();
            let (mut total, mut added) = (1.0, [0.0; 2]);
            for place in 1..=step.radius {
                let both = 2.0 * weight(place);
                total += both;
                for axis in [0, 1] {
                    let at = (f64::from(place) * step.stride * self.direction[axis]).abs();
                    added[axis] += both * at.fract() * (1.0 - at.fract());
                }
            }
            [0, 1].map(|axis| variance[axis] + added[axis] / total)
        })
    }
}
