//! The images a 3D scene shows as colours, on its cards and its materials.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::Image,
    scene3d::{
        Card3d, CardScene3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d,
    },
    styling::Color,
};

use super::scene3d_readback::{front_orthographic, pixel_at, unlit};

const SIDE: u32 = 64;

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

fn mesh(image: Image, alpha_blend: bool) -> Scene3d {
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
                .alpha_blend(alpha_blend)
                .base_color_image(image),
            Matrix4::IDENTITY,
        ))
}

/// A magnified cut-out on a card and on a material keeps its own colour along its edge: the
/// colour its transparent texels carry shows nowhere.
///
/// Red-check: load `TextureKey::as_given` in `load_color_texture`, and the edge takes the
/// hidden green; answer `is_premultiplied: false` there, and the edge is darker than its colour.
#[test]
fn a_cut_out_in_a_3d_scene_shows_no_hidden_colour_along_its_edge() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let shown = [200, 60, 20];
    let bounds = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    let draw = |record: &dyn Fn(&mut Canvas, Image), hidden: [u8; 3]| {
        let mut canvas = Canvas::new();
        record(&mut canvas, cut_out(shown, hidden));
        let mut scene = SceneBuilder::new();
        scene.add_picture(canvas.finish());
        renderer
            .render_scene(&scene.build(), (SIDE, SIDE))
            .expect("the scene renders")
    };
    let kinds: [(&str, &dyn Fn(&mut Canvas, Image)); 4] = [
        ("an opaque card", &|canvas, image| {
            canvas.draw_card_scene3d(bounds, card(image, 1.0));
        }),
        ("a translucent card", &|canvas, image| {
            canvas.draw_card_scene3d(bounds, card(image, 0.5));
        }),
        ("a material", &|canvas, image| {
            canvas.draw_scene3d(bounds, mesh(image, false));
        }),
        ("a blended material", &|canvas, image| {
            canvas.draw_scene3d(bounds, mesh(image, true));
        }),
    ];
    for (what, record) in kinds {
        let own = draw(record, shown);
        let over_green = draw(record, [0, 255, 0]);
        let row: Vec<_> = (0..SIDE)
            .map(|x| pixel_at(&own, SIDE, x, SIDE / 2))
            .collect();
        let blues: std::collections::BTreeSet<u8> = row.iter().map(|pixel| pixel[2]).collect();
        assert!(
            blues.len() > 4,
            "{what}: the edge is interpolated over several pixels: {row:?}"
        );
        let (shown_at, bare) = (row[0], row[row.len() - 1]);
        for (x, pixel) in row.iter().enumerate() {
            let covered = |channel: usize| {
                let [bare, shown_at, pixel] =
                    [bare, shown_at, *pixel].map(|pixel| f32::from(pixel[channel]));
                (pixel - bare, shown_at - bare)
            };
            let (red, red_span) = covered(0);
            for channel in 1..3 {
                let (change, span) = covered(channel);
                let expected = red / red_span * span;
                assert!(
                    (change - expected).abs() <= 3.0,
                    "{what}: column {x} is the picture's one colour, mixed with what is behind: \
                     channel {channel} moves by {change}, not {expected}: {row:?}"
                );
            }
        }
        for (x, own) in (0..SIDE).zip(&row) {
            let over_green = pixel_at(&over_green, SIDE, x, SIDE / 2);
            assert_eq!(
                over_green, *own,
                "{what}: column {x} is the same whatever its transparent texels hide"
            );
        }
    }
}
