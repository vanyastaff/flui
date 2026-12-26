//! How the renderer splits a blur's sigma between halvings and a Gaussian.

use flui_painting::paint::{BlurAxis, BlurKernel, BlurLine};

/// Sigmas from a tenth of a pixel to past the largest drawn, a thousandth
/// apart in ratio.
fn sigmas() -> impl Iterator<Item = f64> {
    std::iter::successors(Some(0.1_f64), |sigma| Some(sigma * 1.001))
        .take_while(|&sigma| sigma < 2.0 * BlurAxis::MAX_SIGMA)
}

/// The levels and the Gaussian of every sigma add up to it: a level that
/// starts from a texel of `t` device pixels adds `1.5 t²` of variance, the
/// Gaussian its own in the last level's texels.
pub fn the_levels_and_the_gaussian_draw_the_sigma_asked_for() {
    for sigma in sigmas() {
        let axis = BlurAxis::of(sigma);
        let texel = |level: u32| f64::from(1_u32 << level);
        let levels: f64 = (0..axis.halvings())
            .map(|level| 1.5 * texel(level).powi(2))
            .sum();
        let gaussian = (axis.sigma() * texel(axis.halvings())).powi(2);
        let drawn = (levels + gaussian).sqrt();
        let asked = sigma.min(BlurAxis::MAX_SIGMA);
        assert!(
            (drawn / asked - 1.0).abs() < 1e-6,
            "sigma {sigma}: {axis:?} draws {drawn}"
        );
    }
}

/// An axis is halved the most times that leave its Gaussian a sigma of a
/// texel and a half, so the first halving comes at `sqrt(10.5)`, and the
/// Gaussian of every sigma reads at most `MAX_RADIUS` texels a side.
pub fn a_blur_is_halved_while_a_texel_and_a_half_of_sigma_is_left() {
    let mut halvings = 0;
    for sigma in sigmas() {
        let axis = BlurAxis::of(sigma);
        assert!(
            axis.halvings() >= halvings,
            "sigma {sigma}: halvings never fall"
        );
        halvings = axis.halvings();
        assert!(
            halvings == 0 || axis.sigma() >= 1.5,
            "sigma {sigma}: {axis:?} was halved too often"
        );
        assert!(
            axis.sigma() < 10.5_f64.sqrt() + 1e-9,
            "sigma {sigma}: {axis:?} could be halved again"
        );
        assert!(
            axis.radius() <= BlurAxis::MAX_RADIUS && f64::from(axis.radius()) >= 3.0 * axis.sigma(),
            "sigma {sigma}: {axis:?} reads {} texels",
            axis.radius()
        );
    }
    assert_eq!(halvings, BlurAxis::MAX_HALVINGS);
    let first = 10.5_f64.sqrt();
    assert_eq!(BlurAxis::of(first - 1e-3).halvings(), 0);
    assert_eq!(BlurAxis::of(first + 1e-3).halvings(), 1);
}

/// A sigma that is not positive, or too small to move a pixel by half a
/// level of 255, blurs nothing, and one past `MAX_SIGMA` is drawn as it.
pub fn a_sigma_outside_the_drawn_range_is_none_or_the_largest() {
    for sigma in [0.0, -1.0, 0.06, f64::NAN, f64::NEG_INFINITY] {
        let axis = BlurAxis::of(sigma);
        assert_eq!(
            (axis.halvings(), axis.sigma(), axis.radius(), axis.reach()),
            (0, 0.0, 0, 0.0),
            "sigma {sigma}"
        );
    }
    let largest = BlurAxis::of(BlurAxis::MAX_SIGMA);
    for sigma in [BlurAxis::MAX_SIGMA + 1.0, 1e6, f64::MAX, f64::INFINITY] {
        assert_eq!(BlurAxis::of(sigma), largest, "sigma {sigma}");
    }
}

/// The reach never falls as sigma grows and stays within `5 sigma + 1`.
pub fn a_reach_grows_with_sigma_within_five_of_it() {
    let mut reach = 0.0;
    for sigma in sigmas() {
        let axis = BlurAxis::of(sigma);
        assert!(axis.reach() >= reach, "sigma {sigma}: the reach fell");
        reach = axis.reach();
        assert!(
            reach >= 3.0 * sigma.min(BlurAxis::MAX_SIGMA) && reach <= 5.0 * sigma + 1.0,
            "sigma {sigma}: reach {reach}"
        );
    }
}

/// Kernels of every shape: each axis's sigma from under a pixel to the largest drawn, and every
/// correlation, down to that of a streak.
fn kernels() -> impl Iterator<Item = ([f64; 2], f64)> {
    let sigmas = || (0..18).map(|step| 0.1 * 1.65_f64.powi(step));
    let correlations = [0.01, 0.1, 0.3, 0.5, 0.7, 0.9, 0.97, 0.999, 0.999_999, 1.0];
    sigmas().flat_map(move |across| {
        sigmas().flat_map(move |down| {
            correlations
                .into_iter()
                .flat_map(move |leans| [([across, down], leans), ([across, down], -leans)])
        })
    })
}

/// The levels, the Gaussian of an axis and the passes along the line add up to the covariance
/// asked for, in device pixels.
pub fn the_passes_of_a_kernel_draw_its_covariance() {
    for (sigma, correlation) in kernels() {
        let kernel = BlurKernel::of_sigma(sigma, correlation);
        let line = kernel.line().expect("a correlation is drawn along a line");
        let texels = kernel
            .axes()
            .map(|axis| f64::from(1_u32 << axis.halvings()));
        let along: f64 = line
            .steps()
            .map(|step| (step.stride * step.sigma).powi(2))
            .sum();
        let [x, y] = [0, 1].map(|axis| {
            let levels = 0.5 * (texels[axis] * texels[axis] - 1.0);
            let passes =
                kernel.axes()[axis].sigma().powi(2) + along * line.direction()[axis].powi(2);
            levels + passes * texels[axis] * texels[axis]
        });
        let mixed = along * line.direction()[0] * line.direction()[1] * texels[0] * texels[1];
        let name = format!("sigma {sigma:?}, correlation {correlation}: {kernel:?}");
        // A deviation too small to draw is left out: a 16th of a texel.
        for (drawn, asked, texel) in [(x, sigma[0], texels[0]), (y, sigma[1], texels[1])] {
            let left = asked * asked - drawn;
            assert!(left > -1e-6 * asked * asked, "{name}: draws {drawn}");
            assert!(
                left <= (texel / 16.0).powi(2) + 1e-6 * asked * asked,
                "{name}: {drawn}"
            );
        }
        let asked = correlation * sigma[0] * sigma[1];
        assert!(
            (mixed - asked).abs() <= 1e-9 * sigma[0] * sigma[1],
            "{name}: {mixed}"
        );
        // The line never skips a texel, and each of its passes weighs places the blur before it
        // joins.
        assert!(
            line.direction().iter().all(|along| along.abs() <= 1.0),
            "{name}"
        );
        let mut blurred = 0.0_f64;
        for step in line.steps() {
            assert!(step.radius <= BlurAxis::MAX_RADIUS, "{name}: {step:?}");
            assert!(
                step.stride <= f64::max(1.0, 1.75 * blurred + 1e-9),
                "{name}: {step:?}"
            );
            blurred = blurred.hypot(step.stride * step.sigma);
        }
        assert!(line.steps().count() <= BlurLine::MAX_STEPS, "{name}");
    }
}

/// What the passes read, each to the whole texel past its last place, lies within the reach.
pub fn a_kernel_reads_within_its_reach() {
    for (sigma, correlation) in kernels() {
        let kernel = BlurKernel::of_sigma(sigma, correlation);
        let line = kernel.line().expect("a correlation is drawn along a line");
        for axis in [0, 1] {
            let texel = f64::from(1_u32 << kernel.axes()[axis].halvings());
            let along: f64 = line
                .steps()
                .map(|step| {
                    (step.stride * f64::from(step.radius) * line.direction()[axis].abs()).ceil()
                })
                .sum();
            let read =
                texel * (f64::from(kernel.axes()[axis].radius()) + along) + 3.0 * (texel - 1.0);
            assert!(
                read <= kernel.reach()[axis],
                "sigma {sigma:?}, correlation {correlation}: reads {read} of {:?}",
                kernel.reach()
            );
        }
    }
}

/// A correlation of none, or one with an axis that is not blurred, is drawn along the axes alone.
pub fn a_kernel_the_axes_hold_takes_no_line() {
    for (sigma, correlation) in [
        ([20.0, 3.0], 0.0),
        ([20.0, 3.0], 1e-4),
        ([20.0, 3.0], f64::NAN),
        ([20.0, 0.0], 1.0),
        ([0.0, 0.0], 1.0),
    ] {
        let kernel = BlurKernel::of_sigma(sigma, correlation);
        assert_eq!(kernel.line(), None, "{sigma:?} {correlation}");
        assert_eq!(kernel.axes(), sigma.map(BlurAxis::of));
        assert_eq!(
            kernel.reach(),
            sigma.map(|sigma| BlurAxis::of(sigma).reach())
        );
    }
}
