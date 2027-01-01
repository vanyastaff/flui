//! Which filters change no pixel, so that a renderer opens no group for them (ADR-0447 §1).

use flui_painting::paint::{
    BlendMode, ColorAdjustment, ColorFilter, ColorLut, ColorMatrix, FilterAmount, FilterLength,
    FragmentProgram, ImageFilter, ImageSampling, ImageTransform, TileMode, UnitAmount,
};
use flui_painting::styling::Color;

/// The identity with the cell at `at` a little larger.
fn beside_the_identity(at: usize) -> ColorMatrix {
    let mut cells = *ColorMatrix::identity().values();
    cells[at] += 0.01;
    ColorMatrix::new(cells)
}

fn map(cells: [f64; 6], sampling: ImageSampling) -> ImageFilter {
    let [xx, yx, xy, yy, x0, y0] = cells;
    ImageFilter::Transform {
        transform: ImageTransform::try_new(xx, yx, xy, yy, x0, y0).expect("an invertible map"),
        sampling,
    }
}

/// The value of each colour filter that changes nothing, and the ones a step from it.
#[test]
pub(crate) fn a_colour_filter_is_an_identity_at_one_value_of_its_kind() {
    let nothing = Color::rgba(90, 40, 200, 0);
    let faint = Color::rgba(90, 40, 200, 1);
    for mode in [BlendMode::SrcOver, BlendMode::SrcAtop, BlendMode::Multiply] {
        assert!(ColorFilter::mode(nothing, mode).is_identity(), "{mode:?}");
        assert!(!ColorFilter::mode(faint, mode).is_identity(), "{mode:?}");
    }
    for mode in [
        BlendMode::Src,
        BlendMode::Clear,
        BlendMode::SrcIn,
        BlendMode::DstIn,
    ] {
        assert!(!ColorFilter::mode(nothing, mode).is_identity(), "{mode:?}");
    }
    assert!(ColorFilter::mode(Color::GREEN, BlendMode::Dst).is_identity());

    assert!(ColorFilter::Matrix(ColorMatrix::identity()).is_identity());
    for at in 0..20 {
        assert!(!ColorFilter::Matrix(beside_the_identity(at)).is_identity());
    }
    assert!(!ColorFilter::LinearToSrgbGamma.is_identity());
    assert!(!ColorFilter::SrgbToLinearGamma.is_identity());

    // A blend then a matrix is one when both of its steps are.
    let identity = ColorMatrix::identity();
    assert!(ColorFilter::mode_then_matrix(nothing, BlendMode::SrcOver, identity).is_identity());
    assert!(!ColorFilter::mode_then_matrix(faint, BlendMode::SrcOver, identity).is_identity());
    assert!(
        !ColorFilter::mode_then_matrix(nothing, BlendMode::SrcOver, ColorMatrix::invert())
            .is_identity()
    );
}

/// The same of each image filter: a composition is one where all of its stages are, and a table or
/// a program never is, whatever it holds.
#[test]
pub(crate) fn an_image_filter_is_an_identity_at_one_value_of_its_kind() {
    const STILL: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let length = FilterLength::new;
    let amount = FilterAmount::new;
    let unit = UnitAmount::new;

    let mut unchanged = vec![
        ImageFilter::blur(FilterLength::ZERO),
        ImageFilter::dilate(FilterLength::ZERO),
        ImageFilter::erode(FilterLength::ZERO),
        ImageFilter::Matrix(ColorMatrix::identity()),
        map(STILL, ImageSampling::Nearest),
        map(STILL, ImageSampling::Linear),
        ImageFilter::Compose(Vec::new()),
    ];
    let mut changed = vec![
        ImageFilter::blur_directional(length(0.1), FilterLength::ZERO),
        ImageFilter::blur_directional(FilterLength::ZERO, length(0.1)),
        ImageFilter::dilate(length(0.1)),
        ImageFilter::erode(length(0.1)),
        ImageFilter::Matrix(beside_the_identity(7)),
        // A bicubic read weighs the pixels around the one it lands on.
        map(STILL, ImageSampling::MITCHELL),
    ];
    // It draws the edges of its input past them, whatever its sigma.
    for edges in [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror] {
        let still = FilterLength::ZERO;
        changed.push(ImageFilter::blur_with_tile_mode(still, still, edges));
    }
    for at in 0..STILL.len() {
        let mut cells = STILL;
        cells[at] += 0.01;
        changed.push(map(cells, ImageSampling::Linear));
    }
    for (still, beside) in [
        (
            ColorAdjustment::Brightness(amount(0.0)),
            ColorAdjustment::Brightness(amount(0.01)),
        ),
        (
            ColorAdjustment::Contrast(amount(1.0)),
            ColorAdjustment::Contrast(amount(0.0)),
        ),
        (
            ColorAdjustment::Saturation(amount(1.0)),
            ColorAdjustment::Saturation(amount(0.0)),
        ),
        (
            ColorAdjustment::HueRotate(amount(-360.0)),
            ColorAdjustment::HueRotate(amount(1.0)),
        ),
        (
            ColorAdjustment::Grayscale(unit(0.0)),
            ColorAdjustment::Grayscale(unit(1.0)),
        ),
        (
            ColorAdjustment::Sepia(unit(0.0)),
            ColorAdjustment::Sepia(unit(1.0)),
        ),
        (
            ColorAdjustment::Invert(unit(0.0)),
            ColorAdjustment::Invert(unit(1.0)),
        ),
        (
            ColorAdjustment::Opacity(unit(1.0)),
            ColorAdjustment::Opacity(unit(0.0)),
        ),
        (
            ColorAdjustment::Matrix(ColorMatrix::identity()),
            ColorAdjustment::Matrix(beside_the_identity(19)),
        ),
    ] {
        unchanged.push(ImageFilter::ColorAdjust(still));
        changed.push(ImageFilter::ColorAdjust(beside));
    }

    let mut ramp = [0; 1024];
    for (texel, value) in ramp.as_chunks_mut::<4>().0.iter_mut().zip(0_u8..=255) {
        texel.copy_from_slice(&[value, value, value, 255]);
    }
    changed.push(ImageFilter::color_lut(
        ColorLut::try_from_1d_rgba8(ramp).expect("a fresh table"),
    ));
    let copy = FragmentProgram::try_new(
        "copy",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return flui_input(vec2<f32>(0.0)); }",
        0,
    )
    .expect("a valid program");
    changed.push(ImageFilter::try_program(copy.shader(), 0.0, 0.0).expect("a valid reach"));

    for filter in &unchanged {
        assert!(filter.is_identity(), "{filter:?}");
    }
    for filter in &changed {
        assert!(!filter.is_identity(), "{filter:?}");
        let among = ImageFilter::Compose(vec![
            unchanged[0].clone(),
            ImageFilter::Compose(vec![filter.clone()]),
        ]);
        assert!(!among.is_identity(), "{filter:?} in a composition");
    }
    assert!(ImageFilter::Compose(unchanged).is_identity());
}
