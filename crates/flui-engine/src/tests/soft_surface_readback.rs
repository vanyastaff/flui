//! What shows through a texel of a live surface that covers a pixel in part.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{
    Canvas,
    paint::Paint,
    scene3d::{DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
    styling::Color,
};

use super::scene3d_readback::{front_orthographic, pixel_at, render_160x100};

/// A white face at `z` that shows `ground` over its whole surface.
fn face(mesh: Mesh3d, ground: Color, z: f64) -> MeshInstance3d {
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), &Paint::fill(ground));
    let material = PbrMaterial::from_color(Color::WHITE, 0.9)
        .try_live_2d_surface(Arc::new(canvas.finish()), 8, 8, Color::TRANSPARENT)
        .expect("a surface of one depth");
    MeshInstance3d::new(mesh, material, Matrix4::translation(0.0, 0.0, z))
}

/// Through a half red face the green one behind it shows, and the untextured one behind both does
/// not, whatever the order of the meshes and of the instances: an opaque material writes the depth
/// of a pixel it covers in part, so one drawn before what is behind it would show the background.
///
/// Red-check: leave out the sort of `opaque_batches` in `Scene3dRecording::fill_batches`.
#[test]
fn a_soft_surface_shows_the_face_behind_it() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Batches are laid out by the id of their mesh, so each face has the first mesh once.
    let meshes = [(); 3].map(|()| Mesh3d::quad(0.96, 0.96));
    for [near, middle, far] in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
        let blue = MeshInstance3d::new(
            meshes[far].clone(),
            PbrMaterial::from_color(Color::BLUE, 0.9),
            Matrix4::translation(0.0, 0.0, -0.4),
        );
        let scene = Scene3d::new(front_orthographic())
            .with_lights(vec![DirectionalLight3d::new(
                [0.0, 0.0, -1.0],
                [1.0, 1.0, 1.0],
                3.0,
            )])
            .with_instance(face(meshes[near].clone(), Color::rgba(255, 0, 0, 128), 0.4))
            .with_instance(face(meshes[middle].clone(), Color::rgb(0, 255, 0), 0.0))
            .with_instance(blue);
        let [red, green, blue, _] = pixel_at(&render_160x100(&renderer, scene), 160, 80, 50);
        assert!(
            red > 60 && green > 60 && blue < 40,
            "half red over green, not {:?}, with the meshes {near}, {middle}, {far}",
            [red, green, blue]
        );
    }
}
