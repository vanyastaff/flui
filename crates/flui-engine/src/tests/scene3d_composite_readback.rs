//! A 3D scene composites texel for texel while its transform keeps the device grid, at
//! rest or sliding by a pure translation, and through the linear, mapped composite under
//! a moving scale, rotation or shear, or past the size limit (ADR-0473 §3). A kept image
//! composites what its render drew (ADR-0473 §1).

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{Scene, SceneBuilder, TransformLayer};
use flui_painting::{
    Canvas,
    paint::Image,
    scene3d::{Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
    styling::Color,
};

use super::scene3d_readback::pixel_at;
use crate::headless::HeadlessRenderer;

/// The scene's size in pixels.
const SIDE: (u32, u32) = (40, 30);

fn orthographic() -> Scene3d {
    Scene3d::new(
        Camera3d::orthographic([0.0, 0.0, 2.5], [0.0, 0.0, 0.0], 1.0).with_clip_planes(0.1, 10.0),
    )
    .with_msaa_samples(1)
    .with_clear_color(Color::BLACK)
    .with_lights(vec![DirectionalLight3d::new(
        [0.0, 0.0, -1.0],
        [1.0, 1.0, 1.0],
        2.0,
    )])
}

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
    orthographic().with_instance(MeshInstance3d::new(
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

/// The scene drawn alone at `size`, logical and device pixels alike.
fn alone(renderer: &HeadlessRenderer, scene: &Scene3d, size: (u32, u32)) -> Vec<u8> {
    renderer
        .render_scene(
            &frame(
                scene,
                Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
                TransformLayer::at_rest(Matrix4::IDENTITY),
            ),
            size,
        )
        .expect("the reference renders")
}

/// The pixels of `composited`, a frame `width` wide, that differ from `reference`, a
/// render of `size`, placed at `at`.
fn differing(
    reference: &[u8],
    size: (u32, u32),
    composited: &[u8],
    width: u32,
    at: (u32, u32),
) -> Vec<(u32, u32, [u8; 4], [u8; 4])> {
    let mut differing = Vec::new();
    for y in 0..size.1 {
        for x in 0..size.0 {
            let expected = pixel_at(reference, size.0, x, y);
            let found = pixel_at(composited, width, x + at.0, y + at.1);
            if expected != found {
                differing.push((x, y, expected, found));
            }
        }
    }
    differing
}

/// At rest, a scene drawn at a fractional origin is fitted to whole pixels, rendered at
/// the fitted size and composited with nearest sampling: the frame holds its own render
/// texel for texel.
///
/// Red-check: leave the quad off the grid in `DeviceQuad::of` and the image is
/// resampled between the pixels, blending neighbouring cells.
/// ```diff
/// src/painter/scene3d/quad.rs
///              .fit_device_edges(dst)
/// +            .filter(|_| false)
/// ```
#[test]
fn an_axis_aligned_scene_composites_pixel_exact_at_rest() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let scene = checker_scene();
    let reference = alone(&renderer, &scene, SIDE);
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
    let differing = differing(&reference, SIDE, &composited, size.0, (10, 8));
    assert!(
        differing.is_empty(),
        "{} pixels differ, first {:?}",
        differing.len(),
        differing.first()
    );
}

/// Under a device scale of 1.5 at rest, a scene at a fractional origin fits to whole
/// device pixels and renders at the fitted size: 40 × 30 logical pixels at 15.45, 11.4
/// fit to the 60 × 45 device pixels at 15, 11, which hold the scene's render at that
/// size texel for texel.
///
/// Red-check: leave the quad off the grid in `DeviceQuad::of` and the image is
/// resampled between the pixels.
/// ```diff
/// src/painter/scene3d/quad.rs
///              .fit_device_edges(dst)
/// +            .filter(|_| false)
/// ```
#[test]
fn a_scene_under_a_device_scale_composites_pixel_exact_at_rest() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let scene = checker_scene();
    let device = (60, 45);
    let reference = alone(&renderer, &scene, device);
    let (w, h) = SIDE;
    let size = (96, 72);
    let composited = renderer
        .render_scene(
            &frame(
                &scene,
                Rect::from_xywh(10.3, 7.6, f64::from(w), f64::from(h)),
                TransformLayer::at_rest(Matrix4::scaling(1.5, 1.5, 1.0)),
            ),
            size,
        )
        .expect("the frame renders");
    let differing = differing(&reference, device, &composited, size.0, (15, 11));
    assert!(
        differing.is_empty(),
        "{} pixels differ, first {:?}",
        differing.len(),
        differing.first()
    );
}

/// A scene sliding by a pure translation keeps the grid: the translation of 10.3, 7.6
/// moves it by whole pixels, 10, 8, and it composites texel for texel, sharp in every
/// frame of the slide.
///
/// Red-check: take the grid off under a moving translation in `Ctm::concat`, and the
/// sliding scene is resampled at its fractional offset.
/// ```diff
/// src/record/ctm.rs
/// -                if let Some(translation) = ScaleOffset::translation_of(matrix) {
/// +                if let Some(translation) = ScaleOffset::translation_of(matrix).filter(|_| false) {
/// ```
#[test]
fn a_sliding_scene_composites_pixel_exact() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let scene = checker_scene();
    let reference = alone(&renderer, &scene, SIDE);
    let (w, h) = SIDE;
    let size = (64, 48);
    let composited = renderer
        .render_scene(
            &frame(
                &scene,
                Rect::from_xywh(0.0, 0.0, f64::from(w), f64::from(h)),
                TransformLayer::moving(Matrix4::translation(10.3, 7.6, 0.0)),
            ),
            size,
        )
        .expect("the frame renders");
    let differing = differing(&reference, SIDE, &composited, size.0, (10, 8));
    assert!(
        differing.is_empty(),
        "{} pixels differ, first {:?}",
        differing.len(),
        differing.first()
    );
}

/// A scene under a moving scale stays between the pixels: at half a pixel across, each
/// pixel at a cell edge takes both neighbouring texels.
///
/// Red-check: read its picture texel by texel, and an edge pixel takes one.
/// ```diff
/// src/replay/flush/external_images.rs
/// -            between_texels: self.is_bent || self.holds.is_none_or(|holds| holds.is_reduced()),
/// +            between_texels: self.is_bent || self.holds.is_some_and(|holds| holds.is_reduced()),
/// ```
#[test]
fn a_scene_under_a_moving_scale_composites_linear() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let scene = checker_scene();
    let (w, h) = SIDE;
    // A moving scale takes the grid off. The scene renders at its device size, 60 × 45.
    let device = (w * 3 / 2, h * 3 / 2);
    let reference = alone(&renderer, &scene, device);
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
            pixel_at(&reference, device.0, x, y)[0]
                .abs_diff(pixel_at(&reference, device.0, x + 1, y)[0])
                > 100
        })
        .expect("the reference row crosses a cell edge");
    let (left, right) = (
        pixel_at(&reference, device.0, edge, y),
        pixel_at(&reference, device.0, edge + 1, y),
    );
    // The pixel whose centre falls between those two texels, half a pixel across.
    let blended = pixel_at(&composited, size.0, edge + 11, y + 8);
    let (low, high) = (left[0].min(right[0]), left[0].max(right[0]));
    assert!(
        blended[0] > low + 20 && blended[0] < high - 20,
        "the edge pixel takes both texels: {blended:?} between {left:?} and {right:?}"
    );
}

/// A scene wider than the size limit renders at the limit and is magnified onto its
/// fitted quad: the magnification is linear, so a pixel at a stripe's hard edge takes
/// both of its neighbouring texels.
///
/// Red-check: let a quad past the limit count as fitted in `DeviceQuad::of` and
/// the magnified image is sampled nearest, every pixel one texel.
/// ```diff
/// src/painter/scene3d/quad.rs
/// -            .filter(|device| device.width() <= max_side && device.height() <= max_side);
/// +            .filter(|_| true);
/// ```
#[test]
fn a_scene_past_the_size_limit_composites_linear() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = (5000, 4);
    if renderer.max_texture_dimension() < size.0 {
        return;
    }
    // Sixteen red stripes on black across an orthographic view 2500 units wide.
    let half_width = 1.0 * f64::from(size.0) / f64::from(size.1);
    let stripe = half_width / 16.0;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a stripe's width is a small, finite number of world units"
    )]
    let mesh = Mesh3d::quad((stripe * 0.6) as f32, 2.0);
    let scene = (0..16_u32).fold(orthographic(), |scene, index| {
        let x = -half_width + stripe * (2.0 * f64::from(index) + 1.0);
        scene.with_instance(MeshInstance3d::new(
            mesh.clone(),
            PbrMaterial::from_color(Color::RED, 0.9),
            Matrix4::translation(x, 0.0, 0.0),
        ))
    });
    let composited = renderer
        .render_scene(
            &frame(
                &scene,
                Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
                TransformLayer::at_rest(Matrix4::IDENTITY),
            ),
            size,
        )
        .expect("the frame renders");
    let row: Vec<u8> = (0..size.0)
        .map(|x| pixel_at(&composited, size.0, x, 2)[0])
        .collect();
    let (low, high) = (
        row.iter().copied().min().unwrap_or(0),
        row.iter().copied().max().unwrap_or(0),
    );
    assert!(high > low + 100, "the row holds stripes: {low}..{high}");
    let blended = row
        .iter()
        .filter(|red| **red > low + 20 && **red < high - 20)
        .count();
    assert!(
        blended > 0,
        "an edge pixel takes both texels: none between {low} and {high}"
    );
}

/// A kept image composites what its render drew: the third frame of a still scene runs
/// no 3D pass and matches the first, which rendered.
///
/// Red-check: resolve the admitting render into a pooled texture rather than the kept
/// one, and the hit composites an image nothing drew.
/// ```diff
/// src/replay/scene3d/pbr.rs
/// -            Some(view) => ResolvedImage::Kept(view),
/// +            Some(_) => ResolvedImage::Pooled(resources.layer_texture_pool_mut().acquire(
/// +                width,
/// +                height,
/// +                surface_format,
/// +            )),
/// ```
#[test]
fn a_kept_image_composites_what_its_render_drew() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let scene = checker_scene();
    let size = (64, 48);
    let draw = || {
        let (w, h) = SIDE;
        renderer
            .render_scene(
                &frame(
                    &scene,
                    Rect::from_xywh(10.0, 8.0, f64::from(w), f64::from(h)),
                    TransformLayer::at_rest(Matrix4::IDENTITY),
                ),
                size,
            )
            .expect("the frame renders")
    };
    let rendered = draw();
    let _admitted = draw();
    let before = renderer.context().scene3d_passes_prepared();
    let kept = draw();
    let passes = renderer.context().scene3d_passes_prepared() - before;
    assert_eq!(passes, 0, "the third frame composites the kept image");
    let differing = differing(&rendered, size, &kept, size.0, (0, 0));
    assert!(
        differing.is_empty(),
        "{} pixels differ, first {:?}",
        differing.len(),
        differing.first()
    );
}

/// An image drawn at one sample because the memory ledger refused the scene's
/// four is not kept: once there is room the still scene is drawn at four
/// (ADR-0542 §3).
///
/// Red-check: leave `targets.samples() == asked` out of what makes a render
/// complete in `prepare_scene3d` and the last frame composites the jagged
/// image of the second.
/// ```diff
/// src/replay/scene3d/pbr.rs
/// -            && targets.samples() == asked;
/// +            && asked == asked;
/// ```
#[test]
fn an_image_drawn_at_fewer_samples_than_asked_is_not_kept() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = (64_u32, 48_u32);
    let turned = Matrix4::rotation_z(0.3);
    let scene = |samples| {
        orthographic()
            .with_msaa_samples(samples)
            .with_instance(MeshInstance3d::new(
                Mesh3d::quad(1.0, 1.0),
                PbrMaterial::from_color(Color::WHITE, 0.9),
                turned,
            ))
    };
    let still = scene(4);
    let draw = |scene: &Scene3d| alone(&renderer, scene, size);
    let jagged = draw(&scene(1));
    // Four samples of colour and depth are 32 bytes a pixel, past the hard
    // limit of four budgets of seven; the image is four of them.
    let pixels = u64::from(size.0 * size.1);
    renderer
        .set_memory_budget(Some(7 * pixels))
        .expect("between captures");
    for frame in 0..2 {
        assert!(draw(&still) == jagged, "frame {frame}: drawn at one sample");
    }
    renderer.set_memory_budget(None).expect("between captures");

    let before = renderer.context().scene3d_passes_prepared();
    let smooth = draw(&still);
    let passes = renderer.context().scene3d_passes_prepared() - before;
    assert_eq!(passes, 1, "the scene is drawn again");
    assert!(smooth != jagged, "at four samples");
}
