//! The images a 3D scene shows as colours, on its cards and its materials.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::Image,
    scene3d::{
        AlphaMode, Card3d, CardScene3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial,
        Scene3d,
    },
    styling::Color,
};

use super::scene3d_readback::{front_orthographic, pixel_at, unlit};

const SIDE: u32 = 64;

/// Records one way a 3D scene shows an image.
type Record<'a> = &'a dyn Fn(&mut Canvas, Image);

/// How much of a pixel in column `x` the image of [`cut_out`] covers, magnified over
/// [`SIDE`] columns by a sampler that repeats it where `repeats` and else clamps it.
fn coverage(x: u32, repeats: bool) -> f32 {
    let texel = |index: f32| {
        let index = if repeats {
            index.rem_euclid(4.0)
        } else {
            index.clamp(0.0, 3.0)
        };
        if index < 2.0 { 1.0 } else { 0.0 }
    };
    let place = (x as f32 + 0.5) / SIDE as f32 * 4.0 - 0.5;
    let (first, share) = (place.floor(), place.fract().rem_euclid(1.0));
    texel(first) * (1.0 - share) + texel(first + 1.0) * share
}

/// An image of 4 by 4 texels, its left half `shown` and its right half transparent over
/// `hidden`.
fn cut_out(shown: [u8; 3], hidden: [u8; 3]) -> Image {
    let texel = |[r, g, b]: [u8; 3], a: u8| [r, g, b, a];
    let row = [
        texel(shown, 255),
        texel(shown, 255),
        texel(hidden, 0),
        texel(hidden, 0),
    ]
    .concat();
    Image::from_rgba8(4, 4, row.repeat(4))
}

fn card(image: Image, opacity: f32) -> CardScene3d {
    let side = f64::from(SIDE);
    CardScene3d::new()
        .with_wboit(opacity < 1.0)
        .with_card(Card3d::from_image(image, side, side, Matrix4::IDENTITY).opacity(opacity))
}

fn mesh(image: Image, alpha_mode: AlphaMode) -> Scene3d {
    unlit(front_orthographic())
        .with_lights(vec![DirectionalLight3d::new(
            [0.0, 0.0, -1.0],
            [1.0, 1.0, 1.0],
            3.0,
        )])
        .with_msaa_samples(1)
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(2.0, 2.0),
            PbrMaterial::from_color(Color::WHITE, 0.6)
                .metallic(0.0)
                .alpha_mode(alpha_mode)
                .base_color_image(image),
            Matrix4::IDENTITY,
        ))
}

/// A magnified cut-out on a card and on a material keeps its own colour along its edge: the
/// colour its transparent texels carry shows nowhere.
///
/// Red-check: answer `TextureKey::as_given` for a painted image in `color_key`, and the edge takes the
/// hidden green.
/// ```diff
/// src/replay/scene3d/materials.rs
/// -        _ => TextureKey::standalone(image, true),
/// +        _ => TextureKey::as_given(image, true),
/// ```
/// Red-check: answer `is_premultiplied: false` in `load_color_texture`, and the edge is darker than its
/// colour.
/// ```diff
/// src/replay/scene3d.rs
/// -        is_premultiplied: cached.route() == TexelRoute::Sampled,
/// +        is_premultiplied: false,
/// ```
#[test]
fn a_cut_out_in_a_3d_scene_shows_no_hidden_colour_along_its_edge() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let shown = [200, 60, 20];
    let bounds = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    let draw = |record: Record<'_>, image: Image| {
        let mut canvas = Canvas::new();
        record(&mut canvas, image);
        let mut scene = SceneBuilder::new();
        scene.add_picture(canvas.finish());
        let frame = renderer
            .render_scene(&scene.build(), (SIDE, SIDE))
            .expect("the scene renders");
        (0..SIDE)
            .map(|x| pixel_at(&frame, SIDE, x, SIDE / 2))
            .collect::<Vec<_>>()
    };
    // What is drawn, whether its sampler repeats the image, and how.
    let kinds: [(&str, bool, Record<'_>); 4] = [
        ("an opaque card", false, &|canvas, image| {
            canvas.draw_card_scene3d(bounds, card(image, 1.0));
        }),
        ("a translucent card", false, &|canvas, image| {
            canvas.draw_card_scene3d(bounds, card(image, 0.5));
        }),
        ("a material", true, &|canvas, image| {
            canvas.draw_scene3d(bounds, mesh(image, AlphaMode::Painted));
        }),
        ("a blended material", true, &|canvas, image| {
            canvas.draw_scene3d(bounds, mesh(image, AlphaMode::Blend));
        }),
    ];
    let [red, green, blue] = shown;
    let solid = Image::solid_color(4, 4, Color::rgb(red, green, blue));
    for (what, repeats, record) in kinds {
        let whole = draw(record, solid.clone());
        let over_own = draw(record, cut_out(shown, shown));
        let over_green = draw(record, cut_out(shown, [0, 255, 0]));
        assert_eq!(
            over_green, over_own,
            "{what}: the picture is the same whatever its transparent texels hide"
        );
        let bare = over_own[SIDE as usize * 3 / 4];
        for ((x, pixel), whole) in (0..SIDE).zip(&over_own).zip(&whole) {
            let covered = coverage(x, repeats);
            for channel in 0..3 {
                let [behind, whole] = [bare, *whole].map(|pixel| f32::from(pixel[channel]));
                let expected = behind + covered * (whole - behind);
                assert!(
                    (f32::from(pixel[channel]) - expected).abs() <= 3.0,
                    "{what}: column {x}, covered by {covered}, mixes the picture's colour with \
                     what is behind: channel {channel} is {}, not {expected}",
                    pixel[channel]
                );
            }
        }
    }
}
