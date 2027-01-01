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
#[test]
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
#[test]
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
#[test]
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
#[test]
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
    let sigmas = || {
        (0..18)
            .map(|step| 0.1 * 1.65_f64.powi(step))
            .chain([BlurAxis::MAX_SIGMA])
    };
    let correlations = [0.01, 0.1, 0.3, 0.5, 0.7, 0.9, 0.97, 0.999, 0.999_999, 1.0];
    sigmas().flat_map(move |across| {
        sigmas().flat_map(move |down| {
            correlations
                .into_iter()
                .flat_map(move |leans| [([across, down], leans), ([across, down], -leans)])
        })
    })
}

/// The levels, the Gaussian of an axis, the passes along the line and what their fetches blur by
/// reading between texels add up to the covariance asked for, in device pixels. A kernel thinner
/// than its fetches is drawn as thin as they are, and a long one as thin as its halvings leave it, which
/// `a_long_streak_takes_few_fetches` bounds.
#[test]
pub fn the_passes_of_a_kernel_draw_its_covariance() {
    for (sigma, correlation) in kernels() {
        let name = format!("sigma {sigma:?}, correlation {correlation}");
        let kernel = BlurKernel::of_sigma(sigma, correlation);
        let line = kernel.line().expect("a correlation is drawn along a line");
        let [x, y] = line.direction();
        assert!(x.abs() <= 1.0 && y.abs() <= 1.0, "{name}: skips a texel");

        // The second moments of what the passes weigh, each place split between its texels.
        let (mut moments, mut mixed) = ([0.0; 2], 0.0);
        let mut blurred = 0.0_f64;
        for step in line.steps() {
            assert!(
                step.stride <= f64::max(1.0, 1.8 * blurred),
                "{name}: {step:?}"
            );
            blurred = blurred.hypot(step.stride * step.sigma);
            let weight = |place: u32| (-0.5 * (f64::from(place) / step.sigma).powi(2)).exp();
            let places = 1..=step.radius;
            let total = 1.0 + 2.0 * places.clone().map(weight).sum::<f64>();
            let along = (step.stride * step.sigma).powi(2);
            for (axis, lean) in [x, y].into_iter().enumerate() {
                let split = |place: u32| {
                    let share = (f64::from(place) * step.stride * lean.abs()).fract();
                    2.0 * weight(place) / total * share * (1.0 - share)
                };
                moments[axis] += along * lean * lean + places.clone().map(split).sum::<f64>();
            }
            mixed += along * x * y;
        }
        let passes = line.steps().count();
        assert!(passes <= BlurLine::MAX_STEPS, "{name}: {passes} passes");

        let texels = kernel
            .axes()
            .map(|axis| f64::from(1_u32 << axis.halvings()));
        for axis in [0, 1] {
            let square = texels[axis] * texels[axis];
            let own = kernel.axes()[axis].sigma();
            let drawn = 0.5 * (square - 1.0) + square * (own * own + moments[axis]);
            let asked = sigma[axis] * sigma[axis];
            let close = 1e-3 * asked + square / 256.0;
            // A halving past the ones that keep the kernel sharp across it softens it by its own
            // variance, and leaves its axis less to carry the covariance with.
            let past = |axis: usize| {
                let sharp = sigma[axis] * ((1.0 - correlation) * (1.0 + correlation)).sqrt();
                if kernel.axes()[axis].halvings() > BlurAxis::of(sharp).halvings() {
                    0.5 * (texels[axis] * texels[axis] - 1.0)
                } else {
                    0.0
                }
            };
            let other = sigma[1 - axis] * sigma[1 - axis];
            let softened = past(axis) + asked * past(1 - axis) / (other - past(1 - axis));
            let thin = (1.0 - correlation * correlation) * asked < 0.5 * passes as f64 * square;
            let fetched = if thin {
                0.25 * passes as f64 * square
            } else {
                0.0
            };
            assert!(
                (-close..=close + fetched + softened).contains(&(drawn - asked)),
                "{name}: axis {axis} draws a variance of {drawn}, not {asked}: {kernel:?}"
            );
        }
        let mixed = mixed * texels[0] * texels[1];
        let asked = correlation * sigma[0] * sigma[1];
        assert!(
            (mixed - asked).abs() <= 1e-2 * sigma[0] * sigma[1],
            "{name}: a covariance of {mixed}, not {asked}"
        );
    }
}

/// Kernels whose sigmas and correlation lie close together, where the texels an axis is halved to
/// round what its passes read up the most.
fn dense_kernels() -> impl Iterator<Item = ([f64; 2], f64)> {
    let sigmas = || (0..160).map(|step| 1.5 * 1.0376_f64.powi(step));
    let correlations = || (0..60).map(|step| 1.0 - f64::from(step).powi(2) / 3600.0);
    sigmas().flat_map(move |across| {
        sigmas()
            .step_by(2)
            .flat_map(move |down| correlations().map(move |leans| ([across, down], leans)))
    })
}

/// What the passes read, each to the whole texel past its last place, lies within the reach.
#[test]
pub fn a_kernel_reads_within_its_reach() {
    // Two whose passes round up to more than 7.25 sigma.
    let rounded_far = [([172.788, 338.301], 0.785), ([41.285, 42.26], 0.7675)];
    for (sigma, correlation) in kernels().chain(dense_kernels()).chain(rounded_far) {
        let kernel = BlurKernel::of_sigma(sigma, correlation);
        let line = kernel.line().expect("a correlation is drawn along a line");
        for axis in [0, 1] {
            let texel = f64::from(1_u32 << kernel.axes()[axis].halvings());
            let along: f64 = line.steps().map(|step| line.reach_of(step)[axis]).sum();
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

/// A long kernel is halved, so that however thin it is its Gaussians take at most 55 fetches for each
/// pixel they draw, and the halvings of an axis soften it across by at most 1/48 of its length.
#[test]
pub fn a_long_streak_takes_few_fetches() {
    for (sigma, correlation) in kernels().chain(dense_kernels()) {
        let name = format!("sigma {sigma:?}, correlation {correlation}");
        let kernel = BlurKernel::of_sigma(sigma, correlation);
        let line = kernel.line().expect("a correlation is drawn along a line");
        let fetches = |taps: u32| f64::from(2 * taps + 1);
        let axes: f64 = kernel
            .axes()
            .map(BlurAxis::radius)
            .into_iter()
            .filter(|&radius| radius > 0)
            .map(|radius| fetches(radius.div_ceil(2)))
            .sum();
        let along: f64 = line.steps().map(|step| fetches(step.radius)).sum();
        let texels = kernel
            .axes()
            .map(|axis| f64::from(1_u32 << axis.halvings()));
        let weighed = (axes + along) / (texels[0] * texels[1]);
        assert!(weighed <= 55.0, "{name}: {weighed} fetches a pixel");

        let sigma = sigma.map(|sigma| sigma.min(BlurAxis::MAX_SIGMA));
        let length = sigma[0].hypot(sigma[1]);
        for axis in [0, 1] {
            let across = sigma[1 - axis] / length;
            let softened = (0.5 * (texels[axis] * texels[axis] - 1.0)).sqrt() * across;
            let sharp = sigma[axis] * ((1.0 - correlation) * (1.0 + correlation)).sqrt();
            assert!(
                texels[axis] <= f64::from(1_u32 << BlurAxis::of(sharp).halvings())
                    || softened <= length / 48.0 + 1e-9,
                "{name}: axis {axis} is softened by {softened} across"
            );
        }
    }
}

/// A correlation of none, or one with an axis that is not blurred, is drawn along the axes alone.
#[test]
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
