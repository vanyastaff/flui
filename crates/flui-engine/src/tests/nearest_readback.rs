//! An image drawn without a filter shows the same texel on every card where a pixel lies between two.

use flui_foundation::geometry::Rect;
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{FilterQuality, Image, ImageShader, Paint, Shader, TileMode},
    styling::Color,
};

use super::support::{half_float_image, renderer_or_skip};

const SIDE: u32 = 48;
/// Texels each way of the image.
const TEXELS: u32 = 32;

type Draw<'a> = &'a dyn Fn(&mut Canvas);

/// The image, whose texels say where they are.
fn bytes() -> Vec<u8> {
    let places = (0..TEXELS).flat_map(|y| (0..TEXELS).map(move |x| [x, y]));
    let texels = places.flat_map(|at| {
        let [red, green] = at.map(|at| u8::try_from(at * 8).expect("a level is at most 248"));
        [red, green, 128, 255]
    });
    texels.collect()
}

/// The texels an unfiltered image shows along a row, in each of the ways an image is read: the picture is drawn
/// from pixel 8 on, from `start` into the image, at `texels` texels a pixel. Down it shows the same ones.
fn shown(start: f64, texels: f64) -> Option<Vec<(&'static str, Vec<u32>)>> {
    let renderer = renderer_or_skip()?;
    let eight_bits = || Image::from_rgba8(TEXELS, TEXELS, bytes());
    let place = Rect::from_xywh(8.0, 8.0, 30.0 / texels, 30.0 / texels);
    let region = Rect::from_xywh(start, start, 30.0, 30.0);
    let unfiltered = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::None);
    let tiled = |tile| {
        let [scale, corner] = [1.0 / texels, 8.0 - start / texels];
        let shader = ImageShader::from_image(eight_bits(), tile, tile)
            .with_transform([[scale, 0.0, corner], [0.0, scale, corner], [0.0, 0.0, 1.0]])
            .with_filter_quality(FilterQuality::None);
        Paint::fill(Color::WHITE).with_shader(Shader::Image(shader))
    };
    let [clamped, decal] = [TileMode::Clamp, TileMode::Decal].map(tiled);
    let half_floats = half_float_image(TEXELS, TEXELS, &bytes());
    let draws: [(&str, Draw<'_>); 4] = [
        ("texels of eight bits", &|canvas| {
            canvas.draw_image_region(eight_bits(), region, place, Some(&unfiltered));
        }),
        ("texels of half floats", &|canvas| {
            canvas.draw_image_region(half_floats.clone(), region, place, Some(&unfiltered));
        }),
        ("a clamped fill", &|canvas| {
            canvas.draw_rect(place, &clamped);
        }),
        ("a decal", &|canvas| {
            canvas.draw_rect(place, &decal);
        }),
    ];
    let rows = draws.map(|(what, draw)| {
        let mut canvas = Canvas::new();
        draw(&mut canvas);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let pixels = renderer.render_scene(&builder.build(), (SIDE, SIDE));
        let pixels = pixels.expect("the image draws");
        let texel = |x: u32, y: u32, channel: u32| {
            (u32::from(pixels[((y * SIDE + x) * 4 + channel) as usize]) + 4) / 8
        };
        let inside = (10..place.right() as u32 - 1).map(|at| (texel(at, 12, 0), texel(12, at, 1)));
        let (across, down): (Vec<_>, Vec<_>) = inside.unzip();
        assert_eq!(across, down, "{what} from {start}");
        (what, across)
    });
    Some(rows.into())
}

/// Where the middle of a pixel lies between two texels the later one is shown, also where a card puts it a
/// little before.
///
/// Red-check: a place a little before the line is not past it
/// ```diff
/// src/shaders/include/nearest.wgsl
/// -    return floor(place + vec2<f32>(NEAREST_PAST_LINE));
/// +    return floor(place);
/// ```
#[test]
fn a_pixel_between_two_texels_shows_the_later_one() {
    let little = 1.0 / 256.0;
    for (start, texels) in [
        (0.5, 1.0),
        (0.5 - little, 1.0),
        (0.5 + little, 1.0),
        (1.0, 2.0),
    ] {
        let Some(rows) = shown(start, texels) else {
            return;
        };
        for (what, row) in rows {
            let first = if texels == 1.0 { 3 } else { 6 };
            let expected = (first..).step_by(texels as usize).take(row.len());
            assert_eq!(
                row,
                expected.collect::<Vec<_>>(),
                "{what} from {start} at {texels}"
            );
            assert!(row.len() > 8, "{row:?}");
        }
    }
}
