//! GPU readbacks of 3D surfaces no light reaches, against the colours they are of (ADR-0608).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{Image, Paint},
    scene3d::{
        AlphaMode, DirectionalLight3d, EnvironmentLight3d, Mesh3d, MeshInstance3d, PbrMaterial,
        PointLight3d,
    },
    styling::Color,
};

use super::scene3d_readback::{
    front_orthographic, pixel_at, render_16x16_on_srgb, render_160x100, unlit,
};

/// The middle of a wall of `material`, black behind it, in a scene `lit` or not.
fn middle(
    renderer: &crate::headless::HeadlessRenderer,
    material: PbrMaterial,
    lit: bool,
) -> [u8; 4] {
    let wall = MeshInstance3d::new(Mesh3d::quad(3.2, 2.0), material, Matrix4::IDENTITY);
    let mut scene = unlit(front_orthographic()).with_instance(wall);
    if lit {
        let sun = DirectionalLight3d::new([0.0, 0.0, -1.0], [1.0, 0.5, 0.2], 4.0);
        let lamp = PointLight3d::new([0.0, 0.0, 1.0], [0.2, 0.5, 1.0], 9.0);
        scene = scene.with_lights(vec![sun]).punctual_light(lamp);
        scene = scene.with_environment(EnvironmentLight3d::new([0.6; 3], [0.2; 3], 1.0));
    }
    pixel_at(&render_160x100(renderer, scene), 160, 80, 50)
}

/// A surface no light reaches shows its own colour, that of the same colour drawn in the plane: in the dark and
/// under every light, of a colour or of an image, opaque, cut out and blended.
///
/// Red-check: the tone map fits the colour to a screen
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        return vec4<f32>(encodedForTarget(base_linear, base_linear) * alpha, alpha);
/// +        return vec4<f32>(encodedForTarget(base_linear, acesFilmic(base_linear)) * alpha, alpha);
/// ```
///
/// Red-check: the surface is lit as any other
/// ```diff
/// src/replay/scene3d/materials.rs
/// -        (true, _) => 2.0,
/// +        (true, _) => 1.0,
/// ```
#[test]
fn an_unlit_surface_shows_its_own_colour() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let colors = [[220, 90, 30], [255, 255, 255], [0, 0, 0], [12, 200, 131]];
    for rgb @ [red, green, blue] in colors {
        let color = PbrMaterial::from_color(Color::rgb(red, green, blue), 0.3);
        let image = Image::from_rgba8(1, 1, vec![red, green, blue, 255]);
        let image = PbrMaterial::from_color(Color::WHITE, 0.3).base_color_image(image);
        for (what, material) in [("colour", color), ("image", image)] {
            // What a surface without light has no use for.
            let material = material.emissive([1.0; 3]).metallic(0.7).unlit(true);
            for (mode, alpha) in [
                (AlphaMode::Painted, 1.0),
                (AlphaMode::Opaque, 1.0),
                (AlphaMode::Cutout { cutoff: 0.5 }, 1.0),
                (AlphaMode::Blend, 0.5),
            ] {
                let mut material = material.clone().alpha_mode(mode);
                material.base_color[3] = alpha;
                for lit in [false, true] {
                    let is = middle(&renderer, material.clone(), lit);
                    let expected = rgb.map(|channel| f32::from(channel) * alpha);
                    let apart = (0..3).map(|at| (f32::from(is[at]) - expected[at]).abs());
                    let apart = apart.fold(0.0, f32::max);
                    assert!(
                        apart <= 1.5,
                        "{what} {rgb:?}, {mode:?}, lit: {lit}: {is:?}, not {expected:?}"
                    );
                }
            }
        }
    }
}

/// An interface on such a surface has its colours too, and so have both on a target that encodes `sRGB` itself and
/// on one of a wide range.
///
/// Red-check: a colour is encoded twice where the target does it
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        return shown;
/// +        return linearToSrgb(shown);
/// ```
///
/// Red-check: a target of a wide range stores a colour as light
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        return image_srgb_encode(linear);
/// +        return linear;
/// ```
///
/// Red-check: an interface is taken for light where the target is of a wide range
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let needs_srgb_decode = in.pbr_params.w > 0.5;
/// +    let needs_srgb_decode = in.pbr_params.w > 0.5 && (in.pbr_params.w < 1.5 || scene_u.camera_pos.w < 0.5);
/// ```
#[test]
fn an_unlit_surface_shows_its_colour_on_every_target() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rgb = [220.0, 90.0, 30.0];
    let color = Color::rgb(220, 90, 30);
    let screen = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
    let mut interface = Canvas::new();
    interface.draw_rect(screen, &Paint::fill(color));
    let interface = PbrMaterial::default()
        .try_live_2d_surface(Arc::new(interface.finish()), 16, 16, Color::WHITE)
        .expect("one surface deep");
    for (what, material) in [
        ("colour", PbrMaterial::from_color(color, 0.5)),
        ("interface", interface),
    ] {
        let material = material.unlit(true);
        let assert_shown = |target: &str, is: [f32; 4]| {
            let near = |(is, level): (f32, f32)| (is * 255.0 - level).abs() <= 1.5;
            assert!(
                is.into_iter().zip(rgb).all(near),
                "{what} on {target}: {is:?}"
            );
        };
        let bytes = |pixel: [u8; 4]| pixel.map(|channel| f32::from(channel) / 255.0);
        let plain = middle(&renderer, material.clone(), true);
        assert_shown("Rgba8Unorm", bytes(plain));

        let wall = MeshInstance3d::new(Mesh3d::quad(3.2, 2.0), material, Matrix4::IDENTITY);
        let scene = unlit(front_orthographic()).with_instance(wall);
        let encoded = render_16x16_on_srgb(scene.clone());
        assert_shown("Rgba8UnormSrgb", bytes(pixel_at(&encoded, 16, 8, 8)));

        let mut canvas = Canvas::new();
        canvas.draw_scene3d(screen, scene);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let wide = renderer.render_scene_rgba16f(&builder.build(), (16, 16));
        assert_shown("Rgba16Float", wide.expect("the frame is drawn")[8 * 16 + 8]);
    }
}
