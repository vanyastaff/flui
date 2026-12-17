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

/// A near-isotropic sigma past 12 with `Decal` or `Clamp` takes the Dual
/// Kawase pyramid of the shallowest depth from 3 to 5 whose tap offset draws
/// it, with no gap up to the largest sigma depth 5 draws (about 66.4); past
/// that, and for a sigma of 12 or less, axes more than 1.5 apart or a
/// periodic tile mode, no pyramid.
pub fn a_near_isotropic_sigma_past_12_takes_the_shallowest_pyramid_that_draws_it() {
    use flui_painting::paint::TileMode;

    let mut previous = 3;
    for step in 1..=1087_u16 {
        let sigma = 12.0 + f32::from(step) * 0.05;
        for mode in [TileMode::Decal, TileMode::Clamp] {
            let levels = ImageFilter::desired_kawase_levels(sigma, sigma, mode)
                .unwrap_or_else(|| panic!("sigma {sigma} {mode:?} takes a pyramid"));
            let draws = |levels| ImageFilter::kawase_tap_offset(f64::from(sigma), levels).is_some();
            assert!(
                draws(levels) && (3..levels).all(|shallower| !draws(shallower)),
                "sigma {sigma}: depth {levels} is the shallowest that draws it"
            );
            assert!(levels >= previous, "sigma {sigma}: the depth never falls");
            previous = levels;
        }
    }
    for (sigma, levels) in [(16.4, 3), (16.6, 4), (33.0, 4), (33.3, 5), (66.3, 5)] {
        assert_eq!(
            ImageFilter::desired_kawase_levels(sigma, sigma, TileMode::Decal),
            Some(levels),
            "sigma {sigma}"
        );
    }
    for (sigma_x, sigma_y, mode) in [
        (12.0, 12.0, TileMode::Decal),
        (66.5, 66.5, TileMode::Decal),
        (100.0, 100.0, TileMode::Clamp),
        (20.0, 30.1, TileMode::Decal),
        (20.0, 20.0, TileMode::Repeat),
        (20.0, 20.0, TileMode::Mirror),
    ] {
        assert_eq!(
            ImageFilter::desired_kawase_levels(sigma_x, sigma_y, mode),
            None,
            "({sigma_x}, {sigma_y}) {mode:?} takes no pyramid"
        );
    }
}

/// A pyramid of `L` levels draws `sigma` with the tap offset `o` that
/// solves `sigma² = (4^L - 1) / 3 (7/4 o² + 11/10)`, held between 0.35 and
/// 2.6 texels: a sigma the bilinear fetches alone overshoot takes 0.35, one
/// past 2.6 takes no pyramid of that depth, and a depth of 0 or past 15
/// is none.
pub fn a_kawase_tap_offset_solves_the_pyramid_variance_within_its_bounds() {
    for (sigma, levels) in [(13.0_f64, 3_u32), (20.0, 4), (40.0, 5), (5.0, 2)] {
        let offset = ImageFilter::kawase_tap_offset(sigma, levels)
            .unwrap_or_else(|| panic!("sigma {sigma} at depth {levels} has an offset"));
        let scale = (4.0_f64.powi(i32::try_from(levels).expect("a small depth")) - 1.0) / 3.0;
        let drawn = (scale * (7.0 / 4.0 * offset * offset + 11.0 / 10.0)).sqrt();
        assert!(
            (drawn - sigma).abs() <= 1e-9 && (0.35..=2.6).contains(&offset),
            "sigma {sigma} at depth {levels}: offset {offset} draws {drawn}"
        );
    }
    let largest = |levels: i32| {
        let scale = (4.0_f64.powi(levels) - 1.0) / 3.0;
        (scale * (7.0 / 4.0 * 2.6 * 2.6 + 11.0 / 10.0)).sqrt()
    };
    assert!(ImageFilter::kawase_tap_offset(largest(3) - 1e-6, 3).is_some());
    assert_eq!(ImageFilter::kawase_tap_offset(largest(3) + 1e-6, 3), None);
    assert_eq!(ImageFilter::kawase_tap_offset(1.0, 3), Some(0.35));
    assert_eq!(ImageFilter::kawase_tap_offset(13.0, 0), None);
    assert_eq!(ImageFilter::kawase_tap_offset(1e6, 16), None);
}

/// A blur over an input box-filtered to texels `t` pixels wide passes
/// `sigma / t` less the variance the box, `(t² - 1) / 12`, and the bilinear
/// upsampling, `t² / 6`, add, so the three together draw `sigma`; a texel
/// of one pixel or less adds nothing.
pub fn a_halved_input_takes_the_variance_its_resampling_adds() {
    for (sigma, texel) in [
        (12.0_f64, 2.0_f64),
        (40.0, 4.0),
        (100.0, 16.0),
        (300.0, 64.0),
    ] {
        let reduced = ImageFilter::blur_reduced_sigma(sigma, texel);
        let drawn =
            ((texel * reduced).powi(2) + (texel * texel - 1.0) / 12.0 + texel * texel / 6.0).sqrt();
        assert!(
            (drawn - sigma).abs() <= 1e-9,
            "sigma {sigma} over texels {texel}: the pass of {reduced} draws {drawn}"
        );
    }
    assert_eq!(ImageFilter::blur_reduced_sigma(12.0, 1.0), 12.0);
    assert_eq!(ImageFilter::blur_reduced_sigma(12.0, 0.5), 12.0);
}

/// The input is halved the fewest times that bring the pass's kernel within
/// `MAX_BLUR_RADIUS` texels a side, never for a kernel that fits at full
/// resolution, and at most seven times.
pub fn a_blur_halves_its_input_the_fewest_times_its_kernel_needs() {
    use flui_painting::paint::MAX_BLUR_RADIUS;

    let fits = |sigma: f64, levels: u32| {
        let texel = f64::from(1_u32 << levels);
        ImageFilter::blur_kernel_radius(ImageFilter::blur_reduced_sigma(sigma, texel))
            <= f64::from(MAX_BLUR_RADIUS)
    };
    assert_eq!(ImageFilter::blur_downsample_levels(11.8), 0);
    for sigma in [12.0_f64, 20.0, 66.5, 100.0, 300.0, 1000.0] {
        let levels = ImageFilter::blur_downsample_levels(sigma);
        assert!(
            levels >= 1 && fits(sigma, levels) && !fits(sigma, levels - 1),
            "sigma {sigma}: halved {levels} times"
        );
    }
    assert_eq!(ImageFilter::blur_downsample_levels(1e6), 7);
}
