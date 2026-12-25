//! How the renderer splits a blur's sigma between halvings and a Gaussian.

use flui_painting::paint::BlurAxis;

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
