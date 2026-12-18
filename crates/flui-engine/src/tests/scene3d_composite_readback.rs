//! A 3D scene composites texel for texel while its transform rests on the device grid,
//! and through the linear, mapped composite while it moves (ADR-0473 §3).

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{Scene, SceneBuilder, TransformLayer};
use flui_painting::{
    Canvas,
    paint::Image,
    scene3d::{
        Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Projection3d, Scene3d,
    },
    styling::Color,
};

use super::scene3d_readback::pixel_at;

/// The scene's size in pixels.
const SIDE: (u32, u32) = (40, 30);

/// A flat quad filling an orthographic view of 40 × 30, textured with a checker of
/// 2-pixel cells: neighbouring columns differ at every cell edge.
fn checker_scene() -> Scene3d {
    let (w, h) = SIDE;
    let texels: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x / 2 + y / 2) % 2 == 0))
        .flat_map(|red| {
            if red {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        })
        .collect();
    let aspect = f64::from(w) / f64::from(h);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the quad's width is a small, exact ratio"
    )]
    let width = (2.0 * aspect) as f32;
    Scene3d::new(Camera3d {
        eye: [0.0, 0.0, 2.5],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        projection: Projection3d::Orthographic {
            half_height: 1.0,
            z_near: 0.1,
            z_far: 10.0,
        },
    })
    .with_msaa_samples(1)
    .with_clear_color(Color::BLACK)
    .with_lights(vec![DirectionalLight3d::new(
        [0.0, 0.0, -1.0],
        [1.0, 1.0, 1.0],
        2.0,
    )])
    .with_instance(MeshInstance3d::new(
        Mesh3d::quad(width, 2.0),
        PbrMaterial::from_color(Color::WHITE, 0.9)
            .base_color_image(Image::from_rgba8(w, h, texels)),
        Matrix4::IDENTITY,
    ))
}

/// A frame drawing `scene` at `dst` under `layer`.
fn frame(scene: &Scene3d, dst: Rect<f64>, layer: TransformLayer) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_scene3d(dst, scene.clone());
    let mut builder = SceneBuilder::new();
    builder.push_transform(layer);
    builder.add_picture(canvas.finish());
    builder.pop();
    builder.build()
}

/// The scene drawn alone at its own size.
fn reference(renderer: &crate::headless::HeadlessRenderer, scene: &Scene3d) -> Vec<u8> {
    let (w, h) = SIDE;
    renderer
        .render_scene(
            &frame(
                scene,
                Rect::from_xywh(0.0, 0.0, f64::from(w), f64::from(h)),
                TransformLayer::at_rest(Matrix4::IDENTITY),
            ),
            SIDE,
        )
        .expect("the reference renders")
}

/// At rest, a scene drawn at a fractional origin is fitted to whole pixels, rendered at
/// the fitted size and composited with nearest sampling: the frame holds its own render
/// texel for texel.
///
/// Red-check: leave the quad off the grid in `record_spatial_draw` and the image is
/// resampled between the pixels, blending neighbouring cells.
#[test]
fn an_axis_aligned_scene_composites_pixel_exact_at_rest() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let scene = checker_scene();
    let alone = reference(&renderer, &scene);
    let (w, h) = SIDE;
    // The edges 10.3, 50.3 and 7.6, 37.6 fit to 10, 50 and 8, 38.
    let size = (64, 48);
    let composited = renderer
        .render_scene(
            &frame(
                &scene,
                Rect::from_xywh(10.3, 7.6, f64::from(w), f64::from(h)),
                TransformLayer::at_rest(Matrix4::IDENTITY),
            ),
            size,
        )
        .expect("the frame renders");
    let mut differing = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let expected = pixel_at(&alone, w, x, y);
            let found = pixel_at(&composited, size.0, x + 10, y + 8);
            if expected != found {
                differing.push((x, y, expected, found));
            }
        }
    }
    assert!(
        differing.is_empty(),
        "{} pixels differ, first {:?}",
        differing.len(),
        differing.first()
    );
}

/// A moving scene stays between the pixels: at half a pixel across, each pixel at a
/// cell edge takes both neighbouring texels.
///
/// Red-check: composite every scene with nearest sampling and an edge pixel takes one
/// texel.
#[test]
fn a_moving_scene_composites_linear() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let scene = checker_scene();
    let (w, h) = SIDE;
    // A moving scale takes the grid off; a moving translation alone keeps it, in
    // whole pixels. The scene renders at its device size, 60 × 45.
    let device = (w * 3 / 2, h * 3 / 2);
    let alone = renderer
        .render_scene(
            &frame(
                &scene,
                Rect::from_xywh(0.0, 0.0, f64::from(device.0), f64::from(device.1)),
                TransformLayer::at_rest(Matrix4::IDENTITY),
            ),
            device,
        )
        .expect("the reference renders");
    let size = (96, 64);
    let composited = renderer
        .render_scene(
            &frame(
                &scene,
                Rect::from_xywh(0.0, 0.0, f64::from(w), f64::from(h)),
                TransformLayer::moving(
                    Matrix4::translation(10.5, 8.0, 0.0) * Matrix4::scaling(1.5, 1.5, 1.0),
                ),
            ),
            size,
        )
        .expect("the frame renders");
    let y = 10;
    let edge = (0..device.0 - 1)
        .find(|&x| {
            pixel_at(&alone, device.0, x, y)[0].abs_diff(pixel_at(&alone, device.0, x + 1, y)[0])
                > 100
        })
        .expect("the reference row crosses a cell edge");
    let (left, right) = (
        pixel_at(&alone, device.0, edge, y),
        pixel_at(&alone, device.0, edge + 1, y),
    );
    // The pixel whose centre falls between those two texels, half a pixel across.
    let blended = pixel_at(&composited, size.0, edge + 11, y + 8);
    let (low, high) = (left[0].min(right[0]), left[0].max(right[0]));
    assert!(
        blended[0] > low + 20 && blended[0] < high - 20,
        "the edge pixel takes both texels: {blended:?} between {left:?} and {right:?}"
    );
}
