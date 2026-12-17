//! GPU readback of `ColorFilter::Mode` for every blend mode against the CPU
//! oracle [`Color::blend`], with translucent filter and destination colors so
//! that straight and premultiplied values differ.
//!
//! Both users of the shader's `filter_mode` are drawn: a color-filter layer
//! (`filters::mode`) and a decoded image filtered per tap
//! (`filters::image_source`). The filtered result is composited over a
//! backdrop that is black on the left half and white on the right half. Over
//! black the pixel is the filter's premultiplied color; over white it adds
//! `1 - alpha`, so the two samples pin the color and the alpha of the output.

use flui_foundation::geometry::Rect;
use flui_layer::{Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{BlendMode, ColorFilter, Image, Paint},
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

/// A decoded image of [`CONTENT`] filtered per tap by `filter`.
fn filtered_image(filter: ColorFilter) -> Scene {
    over_black_and_white(|builder| {
        let mut canvas = Canvas::new();
        canvas.draw_image_filtered(
            Image::solid_color(SIDE, SIDE, CONTENT),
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

/// The samples of a scene whose filtered pixel is `FILTER.blend(CONTENT, mode)`.
fn assert_blended(samples: ([f32; 4], [f32; 4]), mode: BlendMode, path: &str) {
    let (over_black, over_white) = samples;
    let [r, g, b, a] = premultiplied(FILTER.blend(CONTENT, mode), 1.0);
    assert_near(
        over_black,
        [r, g, b, 1.0],
        &format!("{path} {mode:?} over black"),
    );
    let rest = 1.0 - a;
    assert_near(
        over_white,
        [r + rest, g + rest, b + rest, 1.0],
        &format!("{path} {mode:?} over white"),
    );
}

#[test]
fn a_mode_filter_matches_the_cpu_blend_for_every_mode() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut checked = 0;
    for mode in crate::shaders::ALL_BLEND_MODES {
        let filter = ColorFilter::Mode {
            color: FILTER,
            blend_mode: mode,
        };
        let layer = filtered_layer(filter, |canvas| {
            canvas.draw_rect(whole(), &Paint::fill(CONTENT));
        });
        assert_blended(black_and_white_samples(&renderer, &layer), mode, "layer");
        let image = filtered_image(filter);
        assert_blended(black_and_white_samples(&renderer, &image), mode, "image");
        checked += 1;
    }
    assert_eq!(checked, 29, "every blend mode is drawn");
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
