//! GPU readback of `ColorFilter::Mode` for every blend mode against the CPU
//! oracle [`Color::blend`], with translucent filter and destination colors so
//! that straight and premultiplied values differ.
//!
//! Both users of the shader's `filter_mode` are drawn: a color-filter layer
//! (`shaders/effects/color_chain.wgsl` or the quad that shows the layer) and a filtered image draw
//! (`filters::image_source`). The filtered result is composited over a
//! backdrop that is black on the left half and white on the right half. Over
//! black the pixel is the filter's premultiplied color; over white it adds
//! `1 - alpha`, so the two samples pin the color and the alpha of the output.

use flui_foundation::geometry::Rect;
use flui_layer::{Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{BlendMode, ColorFilter, ColorMatrix, FilterQuality, Image, ImageRange, Paint},
    styling::Color,
};

use crate::{headless::HeadlessRenderer, tests::blend_oracle::premultiplied};

/// Side of the square capture.
const SIDE: u32 = 16;
/// The filter color: the source of the blend.
const FILTER: Color = Color::rgba(230, 90, 40, 140);
/// The filtered content: the destination of the blend.
const CONTENT: Color = Color::rgba(51, 153, 204, 160);
/// Per-channel tolerance on the `Rgba16Float` readback, in unit range. It
/// absorbs the oracle's 8-bit result and the content's 8-bit or half-float
/// storage.
const TOLERANCE: f32 = 2.5 / 255.0;

/// The whole capture.
fn whole() -> Rect<f64> {
    let side = f64::from(SIDE);
    Rect::from_xywh(0.0, 0.0, side, side)
}

/// `content` over a backdrop black on the left half and white on the right.
fn over_black_and_white(content: impl FnOnce(&mut SceneBuilder)) -> Scene {
    let side = f64::from(SIDE);
    let mut builder = SceneBuilder::new();
    let mut backdrop = Canvas::new();
    backdrop.draw_rect(
        Rect::from_xywh(0.0, 0.0, side / 2.0, side),
        &Paint::fill(Color::BLACK),
    );
    backdrop.draw_rect(
        Rect::from_xywh(side / 2.0, 0.0, side / 2.0, side),
        &Paint::fill(Color::WHITE),
    );
    builder.add_picture(backdrop.finish());
    content(&mut builder);
    builder.build()
}

/// A color-filter layer of `filter` over what `draw` paints.
fn filtered_layer(filter: ColorFilter, draw: impl FnOnce(&mut Canvas)) -> Scene {
    over_black_and_white(|builder| {
        builder.push_color_filter(filter);
        let mut canvas = Canvas::new();
        draw(&mut canvas);
        builder.add_picture(canvas.finish());
        builder.pop();
    })
}

/// An image draw of `content` through `filter`.
fn filtered_image(content: Color, filter: ColorFilter) -> Scene {
    over_black_and_white(|builder| {
        let mut canvas = Canvas::new();
        canvas.draw_image_filtered(
            Image::solid_color(SIDE, SIDE, content),
            whole(),
            filter,
            None,
        );
        builder.add_picture(canvas.finish());
    })
}

/// The pixel at the middle of the black half and of the white half.
fn black_and_white_samples(renderer: &HeadlessRenderer, scene: &Scene) -> ([f32; 4], [f32; 4]) {
    let pixels = renderer
        .render_scene_rgba16f(scene, (SIDE, SIDE))
        .expect("a filtered scene renders");
    let row = (SIDE / 2) as usize * SIDE as usize;
    (
        pixels[row + (SIDE / 4) as usize],
        pixels[row + (3 * SIDE / 4) as usize],
    )
}

fn assert_near(actual: [f32; 4], expected: [f32; 4], what: &str) {
    for channel in 0..4 {
        assert!(
            (actual[channel] - expected[channel]).abs() <= TOLERANCE,
            "{what}: channel {channel} is {actual:?}, expected {expected:?}"
        );
    }
}

/// The samples of a scene whose filtered pixel is `blended`.
fn assert_blended(samples: ([f32; 4], [f32; 4]), blended: Color, path: &str) {
    let (over_black, over_white) = samples;
    let [r, g, b, a] = premultiplied(blended, 1.0);
    assert_near(over_black, [r, g, b, 1.0], &format!("{path} over black"));
    let rest = 1.0 - a;
    assert_near(
        over_white,
        [r + rest, g + rest, b + rest, 1.0],
        &format!("{path} over white"),
    );
}

#[test]
fn a_mode_filter_matches_the_cpu_blend_for_every_mode() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut checked = 0;
    // The rest are where a formula changes its branch or would divide by nothing: channels at
    // either end, channels alike, and a half.
    let ends = Color::rgb(255, 0, 128);
    let other_ends = Color::rgb(0, 255, 128);
    let flat = Color::rgb(90, 90, 90);
    let two_alike = Color::rgb(200, 200, 30);
    for (color, content) in [
        (FILTER, CONTENT),
        (ends, other_ends),
        (ends, two_alike),
        (Color::WHITE, ends),
        (Color::BLACK, ends),
        (flat, two_alike),
        (two_alike, flat),
        (two_alike, Color::WHITE),
        (two_alike, Color::BLACK),
    ] {
        for mode in crate::shaders::ALL_BLEND_MODES {
            let filter = ColorFilter::Mode {
                color,
                blend_mode: mode,
            };
            let blended = color.blend(content, mode);
            let what = |path| format!("{path} {color:?} {mode:?} {content:?}");
            let layer = filtered_layer(filter, |canvas| {
                canvas.draw_rect(whole(), &Paint::fill(content));
            });
            let samples = black_and_white_samples(&renderer, &layer);
            assert_blended(samples, blended, &what("layer"));
            let samples = black_and_white_samples(&renderer, &filtered_image(content, filter));
            assert_blended(samples, blended, &what("image"));
            checked += 1;
        }
    }
    assert_eq!(checked, 9 * 29, "every blend mode is drawn");
}

/// A filtered layer whose content is above 1.0 on an `Rgba16Float` target:
/// `Modulate` by opaque white keeps the content, and the filter clamps it to
/// the unit range like every other mode.
#[test]
fn a_modulate_filter_clamps_an_extended_range_destination() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let content = Color::rgba(192, 160, 64, 255);
    let filter = ColorFilter::Mode {
        color: Color::WHITE,
        blend_mode: BlendMode::Modulate,
    };
    let scene = filtered_layer(filter, |canvas| {
        // Twice the content through Plus: red and green above 1.0.
        canvas.draw_rect(whole(), &Paint::fill(content));
        canvas.draw_rect(
            whole(),
            &Paint::fill(content).with_blend_mode(BlendMode::Plus),
        );
    });
    let (over_black, _) = black_and_white_samples(&renderer, &scene);
    assert_near(
        over_black,
        [1.0, 1.0, 128.0 / 255.0, 1.0],
        "Modulate by white over a destination above 1.0",
    );
}

/// `Canvas::draw_image_filtered` draws what a filter layer over the image draws, for filters
/// that are not linear in a premultiplied colour and at every quality: the filter reads the
/// interpolated sample, not each texel, whether the sampler reads the image or, for one of
/// straight half floats, the shader's walk does.
///
/// Red-check: filter each texel in `texture_walked.wgsl` before it is weighed, and the straight
/// image differs.
/// ```diff
/// src/shaders/texture_walked.wgsl
/// -    return vec4<f32>(straight.rgb * straight.a, straight.a);
/// +    return filterSampledImage(vec4<f32>(straight.rgb * straight.a, straight.a));
/// ```
/// Filter each fetch of `texture_sampled.wgsl` and the others do.
/// ```diff
/// src/shaders/texture_sampled.wgsl
/// -    return textureSampleLevel(texture_view, texture_sampler, at, f32(level));
/// +    return filterSampledImage(textureSampleLevel(texture_view, texture_sampler, at, f32(level)));
/// ```
#[test]
fn a_filtered_image_is_what_the_filter_layer_over_it_draws() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    #[rustfmt::skip]
    let alpha_from_red = ColorMatrix::new([
        0.0, 1.0, 0.0, 0.0, 0.1,
        0.0, 0.0, 1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 0.0, 0.0,
        0.6, 0.0, 0.0, 0.0, 0.4,
    ]);
    let filters = [
        ColorFilter::Matrix(alpha_from_red),
        ColorFilter::SrgbToLinearGamma,
        ColorFilter::LinearToSrgbGamma,
        ColorFilter::Mode {
            color: FILTER,
            blend_mode: BlendMode::ColorBurn,
        },
        ColorFilter::mode_then_matrix(FILTER, BlendMode::ColorBurn, alpha_from_red),
    ];
    let texels = |glass| -> Vec<u8> {
        (0..5 * 5)
            .flat_map(|at| {
                if at % 3 == 0 {
                    [230, 40, 90, 255]
                } else {
                    [20, 200, 250, glass]
                }
            })
            .collect()
    };
    let bytes = |glass| Image::from_rgba8(5, 5, texels(glass));
    let ranged = bytes(140)
        .try_with_range(ImageRange::Hdr)
        .expect("decoded pixels take a range");
    for (kind, image) in [
        ("translucent", bytes(140)),
        ("opaque", bytes(255)),
        ("translucent with a range", ranged),
        (
            "straight",
            crate::tests::support::half_float_image(5, 5, &texels(140)),
        ),
    ] {
        for filter in filters {
            for quality in [
                FilterQuality::None,
                FilterQuality::Low,
                FilterQuality::Medium,
                FilterQuality::High,
            ] {
                let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
                let layer = filtered_layer(filter, |canvas| {
                    canvas.draw_image(image.clone(), whole(), Some(&paint));
                });
                let direct = over_black_and_white(|builder| {
                    let mut canvas = Canvas::new();
                    let image = image.clone();
                    canvas.draw_image_filtered(image, whole(), filter, Some(&paint));
                    builder.add_picture(canvas.finish());
                });
                let [layer, direct] = [&layer, &direct].map(|scene| {
                    renderer
                        .render_scene_rgba16f(scene, (SIDE, SIDE))
                        .expect("a filtered scene renders")
                });
                for (at, (actual, expected)) in direct.into_iter().zip(layer).enumerate() {
                    assert_near(
                        actual,
                        expected,
                        &format!("{kind}, {filter:?}, {quality:?}, pixel {at}"),
                    );
                }
            }
        }
    }
}
