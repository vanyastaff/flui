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

    /// The pixels a blur along a line reaches for each of its sigma, and those past them that its
    /// passes round up to. `a_kernel_reads_within_its_reach` holds both.
    const LINE_REACH: [f64; 2] = [7.25, 8.0];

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
        // deviation at one place of the other axis allows.
        let across = ((1.0 - correlation) * (1.0 + correlation)).sqrt();
        let halved = sigma.map(|sigma| BlurAxis::of(sigma * across));
        let left = [0, 1].map(|axis: usize| halved[axis].variance_left(sigma[axis]));
        let texels = halved.map(BlurAxis::texel);
        let covariance = correlation * (sigma[0] / texels[0]) * (sigma[1] / texels[1]);

        let along = usize::from(left[1] >= left[0]);
        let beside = 1 - along;
        let lean = covariance / left[along];
        let mut direction = [1.0; 2];
        direction[beside] = lean;
        let mut axes = halved.map(|axis| axis.leaving(0.0));
        axes[beside] = halved[beside].leaving((left[beside] - covariance * lean).max(0.0).sqrt());
        let [per_sigma, more] = Self::LINE_REACH;
        Self {
            axes,
            line: Some(BlurLine {
                direction,
                sigma: left[along].sqrt(),
            }),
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
    pub const MAX_STEPS: usize = 6;

    /// The places a pass past the first weighs on each side.
    const STRIDES: u32 = 5;

    /// How much wider each pass past the first makes the blur before it.
    const GROWTH: f64 = 3.05;

    /// The stride of a pass past the first, in the sigma of the blur before it: places that far apart
    /// on what it blurred sum to a Gaussian within a third of a percent.
    const STRIDE_PER_SIGMA: f64 = 1.75;

    /// A step of the line in texels, one along an axis and at most one along the other.
    #[must_use]
    pub const fn direction(self) -> [f64; 2] {
        self.direction
    }

    /// The passes that draw it, in order. A pass weighs a few places, so a line longer than one
    /// holds takes a wider pass over the blur of the one before it.
    pub fn steps(self) -> impl Iterator<Item = LineStep> {
        let first = f64::from(BlurAxis::MAX_RADIUS) / 3.0;
        let wider = (0..Self::MAX_STEPS as i32 - 1)
            .find(|&wider| self.sigma <= first * Self::GROWTH.powi(wider))
            .unwrap_or(Self::MAX_STEPS as i32 - 1);
        (0..=wider).map(move |step| {
            let sigma = self.sigma / Self::GROWTH.powi(wider - step);
            if step == 0 {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a whole number of texels, cut to MAX_RADIUS"
                )]
                let radius = ((3.0 * sigma).ceil() as u32).min(BlurAxis::MAX_RADIUS);
                return LineStep {
                    stride: 1.0,
                    sigma,
                    radius,
                };
            }
            let before = sigma / Self::GROWTH;
            let stride = Self::STRIDE_PER_SIGMA * before;
            LineStep {
                stride,
                sigma: (sigma * sigma - before * before).sqrt() / stride,
                radius: Self::STRIDES,
            }
        })
    }
}
