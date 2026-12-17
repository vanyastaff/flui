//! The kernel a Gaussian blur pass draws with.

use flui_painting::paint::ImageFilter;

/// The truncated kernel of [`ImageFilter::blur_kernel_sigma`] over
/// [`ImageFilter::blur_kernel_radius`] taps, sampled at whole texels and
/// normalized as the renderer's pass normalizes it, has the variance of the
/// sigma the pass is given within 1% from sigma 4.5 up, where rounding the
/// radius up keeps little more of the kernel: cut at three of its own sigmas, the
/// kernel of the given sigma itself would draw 1.34% narrower.
pub fn a_gaussian_pass_draws_the_sigma_it_is_given() {
    for sigma in [4.5_f64, 7.0, 11.9, 30.0, 100.0] {
        let kernel_sigma = ImageFilter::blur_kernel_sigma(sigma);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a radius of at most 306 taps"
        )]
        let radius = ImageFilter::blur_kernel_radius(sigma) as i32;
        let (mut weights, mut moment) = (0.0, 0.0);
        for tap in -radius..=radius {
            let at = f64::from(tap);
            let weight = (-0.5 * at * at / (kernel_sigma * kernel_sigma)).exp();
            weights += weight;
            moment += weight * at * at;
        }
        let drawn = (moment / weights).sqrt();
        assert!(
            (drawn / sigma - 1.0).abs() <= 0.01,
            "sigma {sigma}: the pass draws {drawn:.4} with {radius} taps a side"
        );
    }
}

/// A sigma that is not positive reads no taps.
pub fn a_sigma_that_is_not_positive_has_no_kernel() {
    for sigma in [0.0, -1.0, f64::NAN] {
        assert_eq!(
            ImageFilter::blur_kernel_radius(sigma),
            0.0,
            "sigma {sigma} reads no taps"
        );
    }
}
