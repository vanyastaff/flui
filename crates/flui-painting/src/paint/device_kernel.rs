//! What a filter's lengths come to on the device (ADR-0447 §5).

use flui_foundation::geometry::Matrix4;

use super::{FilterLength, ImageFilter};

/// What a kernel comes to on the device: a blur's sigmas or a morphology's radii, in device pixels.
///
/// The lengths are the kernel's along each device axis. Where the map turns or shears it off those
/// axes, a blur is drawn as stated from them and its [`correlation`](Self::correlation)
/// ([`BlurKernel`](super::BlurKernel)), and a morphology is drawn by the box around it, which no
/// pixel the stated one reaches lies outside.
///
/// ```
/// use flui_foundation::geometry::Matrix4;
/// use flui_painting::paint::{FilterLength, ImageFilter};
///
/// let sigma = FilterLength::new(4.0);
/// let stretched = ImageFilter::device_sigma([sigma; 2], &Matrix4::scaling(3.0, 1.0, 1.0));
/// assert_eq!(stretched.lengths(), [12.0, 4.0]);
/// assert!(stretched.is_exact());
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceKernel {
    lengths: [f64; 2],
    correlation: f64,
    exact: bool,
}

impl DeviceKernel {
    /// The sigma, or the radius, along the device's x axis and along its y axis. One the map takes
    /// past an `f64` is infinite.
    #[must_use]
    pub const fn lengths(self) -> [f64; 2] {
        self.lengths
    }

    /// The covariance of a blur's x and y on the device over the product of its sigmas, in
    /// `-1.0..=1.0`: zero where the device axes hold it, and for a morphology.
    #[must_use]
    pub const fn correlation(self) -> f64 {
        self.correlation
    }

    /// Whether the lengths alone are the stated kernel under the map: the device axes hold it.
    #[must_use]
    pub const fn is_exact(self) -> bool {
        self.exact
    }
}

/// The steps a step along x and one along y of a filter's space are on the device: the columns of
/// the linear part of `map`.
fn steps(map: &Matrix4) -> [[f64; 2]; 2] {
    let cells = map.to_col_major_array();
    [[cells[0], cells[1]], [cells[4], cells[5]]]
}

/// `length` of the steps that are `cell` device pixels each: none of them for a zero length, under a
/// map with an infinite cell too.
fn stepped(length: FilterLength, cell: f64) -> f64 {
    if length == FilterLength::ZERO {
        0.0
    } else {
        length.get() * cell
    }
}

impl ImageFilter {
    /// The kernel of a blur stated as `sigma` in a space `map` takes to the surface.
    ///
    /// The covariance of the blur on the device is `M · diag(σx², σy²) · Mᵀ` for the linear part
    /// `M` of the map, and the lengths are the roots of its diagonal. It is exact where the rest of
    /// the covariance is zero: under a map that keeps the axes or turns them by quarters, and for
    /// one sigma under any turn of an even scale.
    #[must_use]
    pub fn device_sigma(sigma: [FilterLength; 2], map: &Matrix4) -> DeviceKernel {
        let steps = steps(map);
        // Each sigma's own step on the device; their squares would overflow before they do.
        let [of_x, of_y] = [0, 1].map(|at| steps[at].map(|cell| stepped(sigma[at], cell)));
        let lengths = [0, 1].map(|axis| of_x[axis].hypot(of_y[axis]));
        // What is left of the covariance off its diagonal, beside the greatest variance, before
        // anything is multiplied. A turn's sine and cosine leave roundoff at a quarter turn.
        let greatest = lengths[0].max(lengths[1]);
        let beside = |[across, down]: [f64; 2]| (across / greatest) * (down / greatest);
        let mixed = beside(of_x) + beside(of_y);
        let exact = greatest == 0.0 || mixed.abs() <= 16.0 * f64::EPSILON;
        let within = |[across, down]: [f64; 2]| (across / lengths[0]) * (down / lengths[1]);
        // A length past an `f64` leaves no measure of how the axes go together.
        let correlation = within(of_x) + within(of_y);
        DeviceKernel {
            lengths,
            correlation: if exact || !correlation.is_finite() {
                0.0
            } else {
                correlation.clamp(-1.0, 1.0)
            },
            exact,
        }
    }

    /// The kernel of a dilation or an erosion of `radius` in a space `map` takes to the surface: the
    /// half sides of the box around the parallelogram its square is there. It is exact where the
    /// parallelogram fills that box: under a map that keeps the axes or turns them by quarters.
    #[must_use]
    pub fn device_radius(radius: FilterLength, map: &Matrix4) -> DeviceKernel {
        let [of_x, of_y] = steps(map);
        // Each step's share of the box's half sides, so that no scale hides the shear of the other
        // axis; a map onto one device axis leaves a segment, its own box. A turn's sine and cosine
        // leave roundoff at a quarter turn.
        let halves = [0, 1].map(|axis| of_x[axis].abs() + of_y[axis].abs());
        let filled = (of_x[0] / halves[0]) * (of_y[1] / halves[1])
            - (of_x[1] / halves[1]) * (of_y[0] / halves[0]);
        DeviceKernel {
            lengths: [0, 1]
                .map(|axis| stepped(radius, of_x[axis].abs()) + stepped(radius, of_y[axis].abs())),
            correlation: 0.0,
            exact: radius == FilterLength::ZERO
                || halves.contains(&0.0)
                || filled.abs() >= 1.0 - 16.0 * f64::EPSILON,
        }
    }
}
