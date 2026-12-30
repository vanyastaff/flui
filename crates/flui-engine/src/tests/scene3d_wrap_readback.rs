//! GPU readbacks of what the textures of a 3D material show past their sides, and from near (ADR-0609).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{
    Canvas,
    paint::{Image, Paint},
    scene3d::{AlphaMode, Mesh3d, MeshInstance3d, PbrMaterial, TextureWrap, Vertex3d},
    styling::Color,
};

use super::scene3d_readback::{front_orthographic, pixel_at, render_160x100, unlit};

/// The frame of a wall over the whole of the view, whose coordinates go from the first to the last of `reach` along
/// both of its sides. An opaque `material` of white gives off what its glow map says, whatever the light.
fn wall(
    renderer: &crate::headless::HeadlessRenderer,
    reach: [f32; 2],
    material: PbrMaterial,
) -> Vec<u8> {
    let quad = Mesh3d::quad(3.2, 2.0);
    let moved = quad.vertices().iter().map(|vertex| {
        let uv = vertex.uv.map(|at| reach[0] + (reach[1] - reach[0]) * at);
        Vertex3d::new(vertex.position, vertex.normal, vertex.tangent, uv)
    });
    let mesh = Mesh3d::try_new(moved.collect(), quad.indices().to_vec()).expect("a quad");
    let wall = MeshInstance3d::new(mesh, material, Matrix4::IDENTITY);
    render_160x100(renderer, unlit(front_orthographic()).with_instance(wall))
}

fn glowing(image: Image) -> PbrMaterial {
    let black = PbrMaterial::from_color(Color::BLACK, 1.0).alpha_mode(AlphaMode::Opaque);
    black.emissive([1.0; 3]).emissive_map(image)
}

/// The first of the channels red, green and blue that is the brightest of `pixel`.
fn brightest(pixel: [u8; 4]) -> char {
    let [red, green, blue, _] = pixel;
    match red.max(green).max(blue) {
        most if most == red => 'r',
        most if most == green => 'g',
        _ => 'b',
    }
}

/// Past its sides a texture is there again, turned round, or goes on in its last texels, along each axis as that one
/// says.
///
/// Red-check: a texture always repeats
/// ```diff
/// src/replay/scene3d/materials.rs
/// -                wrap: material.effective_wrap(),
/// +                wrap: [flui_painting::scene3d::TextureWrap::Repeat; 2],
/// ```
///
/// Red-check: the axes take the place of one another
/// ```diff
/// src/replay/scene3d/bindings.rs
/// -            address_mode_u: along_u,
/// +            address_mode_u: along_v,
/// ```
///
/// Red-check: two ways of reading share a sampler
/// ```diff
/// src/replay/scene3d/bindings.rs
/// -        (along_u * 3 + along_v) * 2 + usize::from(self.pixelated)
/// +        along_u * 6 + usize::from(self.pixelated)
/// ```
#[test]
fn a_texture_goes_on_past_its_sides_as_its_material_says() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Red, green and blue from the left, and from the top.
    let of = |channel: usize| {
        let mut texel = [0, 0, 0, 255];
        texel[channel] = 255;
        texel
    };
    let along_u = Image::from_rgba8(3, 1, [0, 1, 2].map(of).concat());
    let along_v = Image::from_rgba8(1, 3, [0, 1, 2].map(of).concat());
    use TextureWrap::{Clamp, Mirror, Repeat};
    for (wrap, expected) in [
        (Repeat, "rgbrgbrgb"),
        (Mirror, "bgrrgbbgr"),
        (Clamp, "rrrrgbbbb"),
    ] {
        for other in [Repeat, Mirror, Clamp] {
            let across = glowing(along_u.clone()).wrap(wrap, other);
            let down = glowing(along_v.clone()).wrap(other, wrap);
            let across = wall(&renderer, [-1.0, 2.0], across);
            let down = wall(&renderer, [-1.0, 2.0], down);
            // The middle of each of nine texels.
            let across: String = (0..9)
                .map(|texel| brightest(pixel_at(&across, 160, (2 * texel + 1) * 160 / 18, 50)))
                .collect();
            let down: String = (0..9)
                .map(|texel| brightest(pixel_at(&down, 160, 80, (2 * texel + 1) * 100 / 18)))
                .collect();
            assert_eq!(across, expected, "{wrap:?} along u, {other:?} along v");
            assert_eq!(down, expected, "{wrap:?} along v, {other:?} along u");
        }
    }
}

/// Of a texture of two texels a pixelated surface shows two halves, and any other mixes them.
///
/// Red-check: texels are always mixed
/// ```diff
/// src/replay/scene3d/bindings.rs
/// -            (wgpu::FilterMode::Nearest, 1)
/// +            (wgpu::FilterMode::Linear, 1)
/// ```
#[test]
fn texels_of_a_pixelated_surface_have_hard_sides() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let image = Image::from_rgba8(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]);
    let levels = |pixelated: bool| {
        let material = glowing(image.clone()).pixelated(pixelated);
        let frame = wall(&renderer, [0.0, 1.0], material);
        [2, 60, 78, 81, 100, 157].map(|x| {
            let [red, _, blue, _] = pixel_at(&frame, 160, x, 50);
            [red, blue]
        })
    };
    let [red, .., blue] = levels(true);
    assert!(red[0] > 200 && red[1] == 0 && blue[1] > 200 && blue[0] == 0);
    assert_eq!(levels(true), [red, red, red, blue, blue, blue]);
    let [.., before, after, _, _] = levels(false);
    assert!(
        before.iter().chain(&after).all(|&level| level > 50),
        "{before:?} and {after:?} mix both"
    );
}

/// An interface on a surface ends at its sides: the pixels at one of them hold nothing of the other. An image
/// repeats, and so does an interface that is told to. It is shown at its own size, so it is never squares.
///
/// Red-check: an interface is read as squares
/// ```diff
/// /crates/flui-painting/src/scene3d/scene.rs
/// -        self.pixelated && !self.has_live_surface()
/// +        self.pixelated
/// ```
///
/// Red-check: an interface repeats as an image does
/// ```diff
/// /crates/flui-painting/src/scene3d/scene.rs
/// -        self.wrap.map(|wrap| wrap.unwrap_or(TextureWrap::Clamp))
/// +        self.wrap.map(|wrap| wrap.unwrap_or(TextureWrap::Repeat))
/// ```
#[test]
fn an_interface_ends_at_its_sides() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut interface = Canvas::new();
    let half = |x, color| (Rect::from_xywh(x, 0.0, 2.0, 4.0), Paint::fill(color));
    for (half, paint) in [
        half(0.0, Color::rgb(255, 0, 0)),
        half(2.0, Color::rgb(0, 0, 255)),
    ] {
        interface.draw_rect(half, &paint);
    }
    let interface = PbrMaterial::default()
        .alpha_mode(AlphaMode::Opaque)
        .try_live_2d_surface(Arc::new(interface.finish()), 4, 4, Color::BLACK)
        .expect("one surface deep");
    let shown = |material: PbrMaterial| {
        let light = flui_painting::scene3d::EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
        let wall = MeshInstance3d::new(Mesh3d::quad(3.2, 2.0), material, Matrix4::IDENTITY);
        let scene = unlit(front_orthographic()).with_environment(light);
        render_160x100(&renderer, scene.with_instance(wall))
    };
    let blue_at_the_left = |material: PbrMaterial| {
        let frame = shown(material);
        let [_, _, side, _] = pixel_at(&frame, 160, 0, 50);
        let [_, _, within, _] = pixel_at(&frame, 160, 30, 50);
        side.saturating_sub(within)
    };
    // The light of the room is not quite even over the wall.
    assert!(blue_at_the_left(interface.clone()) < 5);
    let pixelated = interface.clone().pixelated(true);
    assert!(
        shown(pixelated) == shown(interface.clone()),
        "an interface has no texels to show"
    );
    let told = interface.wrap(TextureWrap::Repeat, TextureWrap::Repeat);
    assert!(blue_at_the_left(told) > 50);
}
