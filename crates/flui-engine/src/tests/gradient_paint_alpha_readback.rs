//! The paint's alpha scales a gradient as it scales an image shader and a
//! fragment program: on every gradient kind, in every interpolation space,
//! on the rounded-box route, the path route and the mask-blurred route, under
//! a rotation.
//!
//! The gradient is one colour, so the read pixel is the paint alpha's work
//! alone: opaque blue over the white surface at alpha 128 reads half white,
//! where a route that drops the paint's alpha reads pure blue.

use flui_foundation::geometry::{Offset, Rect};
use flui_layer::SceneBuilder;
use flui_painting::Canvas;
use flui_painting::paint::{BlurStyle, MaskFilter, Paint, Path, Shader, TileMode};
use flui_painting::styling::{Color, ColorRamp, GradientColorSpace};

use crate::headless::HeadlessRenderer;
use crate::tests::blend_oracle::{SIDE, assert_pixel, blend, premultiplied};

/// The gradient's one colour.
const BLUE: Color = Color::rgb(0, 0, 255);

/// The paint: its colour channels are never read under a shader, its alpha
/// is.
const HALF_ALPHA: Color = Color::rgba(255, 0, 0, 128);

fn constant(kind: &str, space: GradientColorSpace) -> Shader {
    let ramp = ColorRamp::from([(0.0, BLUE), (0.4, BLUE), (1.0, BLUE)]).in_color_space(space);
    match kind {
        "linear" => Shader::linear_gradient(
            Offset::new(-20.0, 0.0),
            Offset::new(20.0, 0.0),
            ramp,
            TileMode::Clamp,
        ),
        "radial" => Shader::radial_gradient(
            Offset::ZERO,
            30.0,
            ramp,
            TileMode::Clamp,
            Some(Offset::new(4.0, 0.0)),
            Some(2.0),
        ),
        "sweep" => Shader::sweep_gradient(
            Offset::ZERO,
            ramp,
            TileMode::Clamp,
            0.0,
            std::f64::consts::TAU,
        ),
        other => unreachable!("no gradient kind {other}"),
    }
}

/// The surface after `draw` under a turn of 0.5 radians about its centre.
fn render_rotated(renderer: &HeadlessRenderer, draw: impl FnOnce(&mut Canvas)) -> Vec<u8> {
    let mut canvas = Canvas::new();
    canvas.translate(f64::from(SIDE) / 2.0, f64::from(SIDE) / 2.0);
    canvas.rotate(0.5);
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("the headless capture path must rasterize the scene")
}

fn centre(pixels: &[u8]) -> [u8; 4] {
    let index = (((SIDE / 2) * SIDE + SIDE / 2) * 4) as usize;
    [
        pixels[index],
        pixels[index + 1],
        pixels[index + 2],
        pixels[index + 3],
    ]
}

/// Red-check: pass `1.0` for the opacity in `dispatch_shader`'s call to
/// `Ramps::pack` and a gradient reads pure blue.
/// ```diff
/// src/record/batches/gradients/dispatch.rs
/// -        let Some(ramp) = (target.ramps).pack(shader, opacity, placed.pixels, budget) else {
/// +        let Some(ramp) = (target.ramps).pack(shader, 1.0, placed.pixels, budget) else {
/// ```
#[test]
fn a_gradient_paint_draws_at_its_paint_alpha() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let expected = blend(
        flui_painting::paint::BlendMode::SrcOver,
        premultiplied(BLUE, HALF_ALPHA.alpha_f32()),
        premultiplied(Color::WHITE, 1.0),
    );
    let dropped = blend(
        flui_painting::paint::BlendMode::SrcOver,
        premultiplied(BLUE, 1.0),
        premultiplied(Color::WHITE, 1.0),
    );
    assert_ne!(
        crate::tests::blend_oracle::to_rgba8(expected),
        crate::tests::blend_oracle::to_rgba8(dropped),
        "the oracle tells a kept alpha from a dropped one"
    );
    let square = Rect::from_xywh(-20.0, -20.0, 40.0, 40.0);
    let mut path = Path::new();
    path.move_to(flui_foundation::geometry::Point::new(-20.0, -20.0));
    path.line_to(flui_foundation::geometry::Point::new(20.0, -15.0));
    path.line_to(flui_foundation::geometry::Point::new(0.0, 22.0));
    path.close();
    for kind in ["linear", "radial", "sweep"] {
        for space in [
            GradientColorSpace::Srgb,
            GradientColorSpace::LinearSrgb,
            GradientColorSpace::Oklab,
        ] {
            let paint = Paint::fill(HALF_ALPHA)
                .with_shader(constant(kind, space))
                .with_anti_alias(false);
            for route in ["rect", "path", "mask blur"] {
                let pixels = render_rotated(&renderer, |canvas| match route {
                    "rect" => canvas.draw_rect(square, &paint),
                    "path" => canvas.draw_path(&path, &paint),
                    _ => {
                        let mut blurred = paint.clone();
                        blurred.mask_filter = MaskFilter::blur(BlurStyle::Normal, 1.0);
                        canvas.draw_rect(square, &blurred);
                    }
                });
                assert_pixel(
                    centre(&pixels),
                    expected,
                    &format!(
                        "{kind} {space:?} {route}: the paint's alpha scales the gradient; \
                         pure blue means it was dropped"
                    ),
                );
            }
        }
    }

    // Multi-stop gradient with distinct per-stop alphas: at t = 0.0 (`x = -20`)
    // and t = 1.0 (`x = 20`) each stop's own alpha scales by the paint's alpha.
    let start_stop = Color::rgba(0, 0, 255, 200);
    let end_stop = Color::rgba(0, 180, 0, 120);
    let multi_alpha = Paint::fill(HALF_ALPHA)
        .with_shader(Shader::linear_gradient(
            Offset::new(-16.0, 0.0),
            Offset::new(16.0, 0.0),
            [start_stop, end_stop],
            TileMode::Clamp,
        ))
        .with_anti_alias(false);
    let mut canvas = Canvas::new();
    canvas.translate(f64::from(SIDE) / 2.0, f64::from(SIDE) / 2.0);
    canvas.draw_rect(square, &multi_alpha);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let multi_pixels = renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("multi-stop alpha gradient renders");
    let pixel_at = |pixels: &[u8], x: u32, y: u32| -> [u8; 4] {
        let index = ((y * SIDE + x) * 4) as usize;
        [
            pixels[index],
            pixels[index + 1],
            pixels[index + 2],
            pixels[index + 3],
        ]
    };
    let mid = SIDE / 2;
    assert_pixel(
        pixel_at(&multi_pixels, mid - 18, mid),
        blend(
            flui_painting::paint::BlendMode::SrcOver,
            premultiplied(
                Color::rgb(0, 0, 255),
                start_stop.alpha_f32() * HALF_ALPHA.alpha_f32(),
            ),
            premultiplied(Color::WHITE, 1.0),
        ),
        "first stop alpha multiplies by the paint's alpha",
    );
    assert_pixel(
        pixel_at(&multi_pixels, mid + 18, mid),
        blend(
            flui_painting::paint::BlendMode::SrcOver,
            premultiplied(
                Color::rgb(0, 180, 0),
                end_stop.alpha_f32() * HALF_ALPHA.alpha_f32(),
            ),
            premultiplied(Color::WHITE, 1.0),
        ),
        "last stop alpha multiplies by the paint's alpha",
    );

    // Thin stroke (< 1 px): thin-stroke coverage folds into `paint.color`
    // alpha, so at width 0.5 and HALF_ALPHA the effective alpha at the stroke
    // centre is half of HALF_ALPHA (not HALF_ALPHA and not 0.5 alone).
    let thin_stroke = Paint::stroke(HALF_ALPHA, 0.5)
        .with_shader(constant("linear", GradientColorSpace::default()));
    let mut thin_canvas = Canvas::new();
    thin_canvas.translate(f64::from(SIDE) / 2.0, f64::from(SIDE) / 2.0 + 0.5);
    thin_canvas.draw_line(
        flui_foundation::geometry::Point::new(-20.0, 0.0),
        flui_foundation::geometry::Point::new(20.0, 0.0),
        &thin_stroke,
    );
    let mut thin_builder = SceneBuilder::new();
    thin_builder.add_picture(thin_canvas.finish());
    let thin_pixels = renderer
        .render_scene(&thin_builder.build(), (SIDE, SIDE))
        .expect("thin gradient stroke renders");
    let thin_sample = centre(&thin_pixels);
    // Red and green channels over white at effective alpha ~ 0.5 * (128/255) = 0.251
    // read ~191 (between white 255 and HALF_ALPHA alone ~127).
    assert!(
        (175..=207).contains(&thin_sample[0]) && thin_sample[2] == 255,
        "thin gradient stroke folds sub-pixel width into paint alpha: {thin_sample:?}"
    );
}
