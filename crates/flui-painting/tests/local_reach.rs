//! How far a filter draws past its input, in lengths of its own space and device pixels
//! (ADR-0447 §6).

use flui_foundation::geometry::{Matrix4, Point};
use flui_painting::paint::{
    BlurAxis, ColorAdjustment, ColorMatrix, FilterAmount, FilterLength, FragmentProgram,
    ImageFilter, ImageSampling, ImageTransform, TileMode,
};
use proptest::prelude::*;

fn blur(x: f64, y: f64) -> ImageFilter {
    ImageFilter::blur_directional(FilterLength::new(x), FilterLength::new(y))
}

fn magnify(scale: f64) -> ImageFilter {
    ImageFilter::try_magnify(Point::ZERO, scale).expect("a finite positive scale")
}

fn scaled(x: f64, y: f64, sampling: ImageSampling) -> ImageFilter {
    ImageFilter::Transform {
        transform: ImageTransform::try_new(x, 0.0, 0.0, y, 3.0, 4.0).expect("an invertible scale"),
        sampling,
    }
}

fn program(reach: f64) -> ImageFilter {
    let program = FragmentProgram::try_new(
        "still",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return flui_input(vec2<f32>(0.0)); }",
        0,
    )
    .expect("a valid program");
    ImageFilter::try_program(program.shader(), reach, reach).expect("a valid reach")
}

/// Every sigma a renderer draws reaches at most [`ImageFilter::BLUR_REACH_PER_SIGMA`] of itself and
/// a pixel, one it draws narrower than stated included, and the bound is not loose: some sigma
/// reaches past nine tenths of it.
#[test]
pub(crate) fn the_linear_bound_covers_the_renderer_reach_at_every_sigma() {
    let mut tightest = 0.0_f64;
    // Sigmas a ten-thousandth apart in ratio, from one the renderer draws sharp to past the largest
    // it draws, with the ends of its range among them.
    let mut sigma = 1.0 / 64.0;
    let mut checked = 0_u32;
    while sigma < 2.0 * BlurAxis::MAX_SIGMA {
        for sigma in [sigma, sigma.round().max(1.0)] {
            let reach = BlurAxis::of(sigma).reach();
            let bound = ImageFilter::BLUR_REACH_PER_SIGMA * sigma + 1.0;
            assert!(
                reach <= bound,
                "a sigma of {sigma} reaches {reach}, past {bound}"
            );
            tightest = tightest.max(reach / bound);
        }
        sigma *= 1.0001;
        checked += 1;
    }
    assert!(checked > 100_000, "{checked} sigmas");
    assert!(tightest > 0.9, "the closest reach is {tightest} of it");
}

/// Each stage adds to the reach what it draws past its own input, a kernel after a magnifier by the
/// magnified lengths, and a magnifier scales what the stages before it reached.
#[test]
pub(crate) fn a_composition_folds_the_reach_of_its_stages() {
    let grey = ImageFilter::Matrix(ColorMatrix::grayscale());
    let lighter = ImageFilter::ColorAdjust(ColorAdjustment::Brightness(FilterAmount::new(0.5)));
    let table: [(&str, ImageFilter, [f64; 2], f64, f64); 14] = [
        ("a blur", blur(4.0, 1.0), [20.0, 5.0], 1.0, 1.0),
        (
            "a dilation",
            ImageFilter::dilate(FilterLength::new(3.0)),
            [3.0; 2],
            1.0,
            1.0,
        ),
        (
            "an erosion",
            ImageFilter::erode(FilterLength::new(3.0)),
            [3.0; 2],
            1.0,
            1.0,
        ),
        ("a colour matrix", grey.clone(), [0.0; 2], 0.0, 1.0),
        ("a lighter one", lighter.clone(), [0.0; 2], 0.0, 1.0),
        ("a program", program(40.0), [0.0; 2], 1.0, 1.0),
        // The input's cut pixel, half a pixel of a bilinear read, twice, and a pixel past that.
        ("a magnifier", magnify(2.0), [0.0; 2], 4.0, 2.0),
        (
            "a nearest one",
            scaled(2.0, 2.0, ImageSampling::Nearest),
            [0.0; 2],
            3.0,
            2.0,
        ),
        (
            "a bicubic one",
            scaled(0.5, 0.5, ImageSampling::CATMULL_ROM),
            [0.0; 2],
            2.5,
            0.5,
        ),
        (
            "nothing",
            ImageFilter::Compose(Vec::new()),
            [0.0; 2],
            0.0,
            1.0,
        ),
        (
            "two kernels and a colour",
            ImageFilter::Compose(vec![
                blur(4.0, 1.0),
                grey,
                ImageFilter::dilate(FilterLength::new(3.0)),
                lighter,
            ]),
            [23.0, 8.0],
            2.0,
            1.0,
        ),
        (
            "a kernel, then a magnifier",
            ImageFilter::Compose(vec![blur(4.0, 1.0), magnify(2.0)]),
            [40.0, 10.0],
            6.0,
            2.0,
        ),
        (
            "a magnifier, then a kernel",
            ImageFilter::Compose(vec![magnify(2.0), blur(4.0, 1.0)]),
            [40.0, 10.0],
            5.0,
            2.0,
        ),
        (
            "a kernel between two magnifiers, one of them nested",
            ImageFilter::Compose(vec![
                magnify(2.0),
                ImageFilter::Compose(vec![blur(1.0, 1.0), magnify(3.0)]),
                ImageFilter::dilate(FilterLength::new(1.0)),
            ]),
            [36.0; 2],
            // (4 + 1), then 3 times it with a pixel and a half and one past, then the dilation's.
            3.0 * (5.0 + 1.5) + 1.0 + 1.0,
            6.0,
        ),
    ];
    for (filter_of, filter, lengths, pixels, magnification) in table {
        let reach = filter.local_reach().expect("a filter a length bounds");
        assert_eq!(
            (reach.lengths(), reach.pixels(), reach.magnification()),
            (lengths, pixels, magnification),
            "{filter_of}"
        );
    }
}

/// A transform that is not a uniform scale, a blur that fills all it is asked for and magnifiers
/// past what an `f64` holds have no reach a length says, alone and among other stages.
#[test]
pub(crate) fn a_filter_no_length_bounds_has_no_reach() {
    let huge = || magnify(1e150);
    let mut unbounded: Vec<(String, ImageFilter)> = vec![
        ("stretched".into(), scaled(2.0, 1.0, ImageSampling::Linear)),
        ("mirrored".into(), scaled(-1.0, -1.0, ImageSampling::Linear)),
        (
            "turned".into(),
            ImageFilter::Transform {
                transform: ImageTransform::try_new(0.0, 1.0, -1.0, 0.0, 0.0, 0.0)
                    .expect("a quarter turn"),
                sampling: ImageSampling::Linear,
            },
        ),
        (
            "magnified past an f64".into(),
            ImageFilter::Compose(vec![huge(), huge(), huge()]),
        ),
        (
            "shrunk after a reach past an f64".into(),
            ImageFilter::Compose(vec![huge(), blur(1e200, 0.0), magnify(1e-150)]),
        ),
    ];
    for tile_mode in [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror] {
        let sigma = FilterLength::new(2.0);
        unbounded.push((
            format!("{tile_mode:?}"),
            ImageFilter::blur_with_tile_mode(sigma, sigma, tile_mode),
        ));
    }
    for (name, filter) in unbounded {
        assert_eq!(filter.local_reach(), None, "{name}");
        let among = ImageFilter::Compose(vec![blur(1.0, 1.0), filter, magnify(0.5)]);
        assert_eq!(among.local_reach(), None, "{name} among others");
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// What a point shows through a blur and a dilation, each as far as the renderer reaches with a kernel on
    /// the device's axes, is mapped back to within the margin of the step along either axis.
    fn the_margin_holds(
        degrees in 0.0..360.0_f64,
        scale in 0.05..8.0_f64,
        sigma in [0.0..60.0_f64, 0.0..60.0_f64],
        radius in 0.0..40.0_f64,
    ) {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let map = Matrix4::new(
            cos * scale, sin * scale, 0.0, 0.0, //
            -sin * scale, cos * scale, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        );
        let radius = FilterLength::new(radius);
        let blurred = ImageFilter::device_sigma(sigma.map(FilterLength::new), &map)
            .lengths()
            .map(|sigma| BlurAxis::of(sigma).reach());
        let dilated = ImageFilter::device_radius(radius, &map).lengths().map(f64::ceil);

        let blur = blur(sigma[0], sigma[1]);
        let dilation = ImageFilter::dilate(radius);
        let both = ImageFilter::Compose(vec![blur.clone(), dilation.clone()]);
        let sum = [blurred[0] + dilated[0], blurred[1] + dilated[1]];
        for (filter, [across, down]) in [(blur, blurred), (dilation, dilated), (both, sum)] {
            let reach = filter.local_reach().expect("a filter a length bounds");
            let margin = reach.step().margin(1.0 / scale);
            let back = [
                (cos.abs() * across + sin.abs() * down) / scale,
                (sin.abs() * across + cos.abs() * down) / scale,
            ];
            for back in back {
                prop_assert!(back <= margin, "{back} past {margin} of {filter:?}");
            }
            let [x, y] = reach.lengths();
            prop_assert!(reach.step().margin(0.0) <= 2.0 * (x + y).max(8.0));
        }
    }
}

#[test]
pub(crate) fn the_margin_covers_the_drawn_kernel_under_any_turn() {
    the_margin_holds();
}
