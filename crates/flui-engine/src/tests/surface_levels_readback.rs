//! What a live surface of a 3D scene shows where a pixel covers many of its texels.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{
    Canvas,
    paint::Paint,
    scene3d::{DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
    styling::Color,
};

use super::scene3d_readback::{front_orthographic, pixel_at, render_160x100};

/// The pixels of a side of the quad, whose first is at `(56, 26)`.
const SIDE: u32 = 48;

/// The frame of a face `SIDE` pixels wide, turned by `turn` radians about the X axis, that shows a
/// live surface of `texels` a side: black, with white stripes from its top to its bottom that are
/// `stripe` texels wide and as far apart, or of one `grey`.
fn face(
    renderer: &crate::HeadlessRenderer,
    texels: u32,
    turn: f64,
    stripe: Option<u32>,
    grey: Color,
) -> Vec<u8> {
    let mut canvas = Canvas::new();
    let side = f64::from(texels);
    if let Some(stripe) = stripe {
        for x in (0..texels).step_by(2 * stripe as usize) {
            canvas.draw_rect(
                Rect::from_xywh(f64::from(x), 0.0, f64::from(stripe), side),
                &Paint::fill(Color::WHITE),
            );
        }
    }
    let background = stripe.map_or(grey, |_| Color::BLACK);
    let material = PbrMaterial::from_color(Color::WHITE, 0.9)
        .try_live_2d_surface(Arc::new(canvas.finish()), texels, texels, background)
        .expect("a surface of one depth");
    let scene = Scene3d::new(front_orthographic())
        .with_lights(vec![DirectionalLight3d::new(
            [0.0, 0.0, -1.0],
            [1.0, 1.0, 1.0],
            3.0,
        )])
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(0.96, 0.96),
            material,
            Matrix4::rotation_x(turn),
        ));
    render_160x100(renderer, scene)
}

/// A surface with a detail of one texel, shown at a fifth of its size, is the grey of its mean: a
/// pixel that read one texel would be black or white.
///
/// Red-check: answer 1 in `surface_levels`.
/// ```diff
/// src/replay/scene3d/pbr.rs
/// -    (width.min(height).max(1).ilog2() + 1).min(MOST_SURFACE_LEVELS)
/// +    (width.min(height).max(1).ilog2() + 1).min(1)
/// ```
#[test]
fn a_live_surface_shown_small_is_the_mean_of_its_texels() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let texels = SIDE * 5;
    let half = Color::rgb(128, 128, 128);
    let striped = face(&renderer, texels, 0.0, Some(1), half);
    let even = face(&renderer, texels, 0.0, None, half);
    for y in 30..70 {
        for x in 60..100 {
            let (striped, even) = (pixel_at(&striped, 160, x, y), pixel_at(&even, 160, x, y));
            assert!(even[0] > 60, "the face is lit: {even:?}");
            assert!(
                striped[0].abs_diff(even[0]) <= 4,
                "({x}, {y}) is {striped:?} where the mean is {even:?}"
            );
        }
    }
}

/// A face that turns from the camera is shown short one way only: the stripes across it, which it
/// shows at their size, stay black and white.
///
/// Red-check: set `MATERIAL_ANISOTROPY` to 1.
/// ```diff
/// src/replay/scene3d/bindings.rs
/// -const MATERIAL_ANISOTROPY: u16 = 8;
/// +const MATERIAL_ANISOTROPY: u16 = 1;
/// ```
#[test]
fn a_turned_face_keeps_the_detail_it_does_not_shorten() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let turned = face(&renderer, SIDE, 1.25, Some(3), Color::BLACK);
    // The middle of a white stripe and of the black one beside it, on the row through the centre.
    let [white, black] = [81, 78].map(|x| pixel_at(&turned, 160, x, 50)[0]);
    assert!(
        white > 60 && black < 25,
        "the stripes are {white} and {black}"
    );
}
