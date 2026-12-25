//! An atlas's blend mode combines each sprite's colour with its image, the
//! image the source and the colour the destination, and the paint's blend
//! mode composites the result: read back against the formula of each mode,
//! a sprite turned and stretched unevenly over a coloured background.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{BlendMode, Image, Paint},
    styling::Color,
};

const SIZE: (u32, u32) = (96, 96);

/// The image's straight colour, translucent.
const IMAGE: [f64; 4] = [200.0, 100.0, 50.0, 160.0];
/// The sprite's straight colour, translucent.
const COLOR: [f64; 4] = [60.0, 180.0, 240.0, 128.0];
/// The opaque background.
const BACKGROUND: [f64; 3] = [20.0, 40.0, 200.0];

/// `[r, g, b, a]` in `0..=255` premultiplied to `0..=1`.
fn premultiplied([r, g, b, a]: [f64; 4]) -> [f64; 4] {
    let alpha = a / 255.0;
    [
        r / 255.0 * alpha,
        g / 255.0 * alpha,
        b / 255.0 * alpha,
        alpha,
    ]
}

/// The premultiplied result of `mode` with the image as the source and the
/// colour as the destination, composited over the background, in `0..=255`.
fn expected(mode: BlendMode) -> [f64; 3] {
    let s = premultiplied(IMAGE);
    let d = premultiplied(COLOR);
    let (sa, da) = (s[3], d[3]);
    let combined: [f64; 4] = match mode {
        BlendMode::Src => s,
        BlendMode::Dst => d,
        BlendMode::Modulate => [s[0] * d[0], s[1] * d[1], s[2] * d[2], sa * da],
        BlendMode::SrcAtop => {
            std::array::from_fn(|channel| s[channel] * da + d[channel] * (1.0 - sa))
        }
        BlendMode::Multiply => {
            let mut color: [f64; 4] = std::array::from_fn(|channel| {
                s[channel] * (1.0 - da) + d[channel] * (1.0 - sa) + s[channel] * d[channel]
            });
            color[3] = sa + da - sa * da;
            color
        }
        other => unreachable!("no formula for {other:?}"),
    };
    std::array::from_fn(|channel| {
        (combined[channel] + BACKGROUND[channel] / 255.0 * (1.0 - combined[3])) * 255.0
    })
}

/// The sprite's placement: turned 0.4 radians and stretched 2.5 across and
/// 1.5 down, about (48, 30).
fn placement() -> Matrix4 {
    Matrix4::translation(48.0, 30.0, 0.0)
        * Matrix4::rotation_z(0.4)
        * Matrix4::scaling(2.5, 1.5, 1.0)
}

/// The red, green and blue at the sprite's centre with its colour combined
/// by `mode` and composited by `paint`.
fn centre(renderer: &crate::HeadlessRenderer, mode: BlendMode, paint: Option<&Paint>) -> [u8; 3] {
    let image = Image::solid_color(
        16,
        16,
        Color::rgba(
            IMAGE[0] as u8,
            IMAGE[1] as u8,
            IMAGE[2] as u8,
            IMAGE[3] as u8,
        ),
    );
    let color = Color::rgba(
        COLOR[0] as u8,
        COLOR[1] as u8,
        COLOR[2] as u8,
        COLOR[3] as u8,
    );
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
        &Paint::fill(Color::rgb(
            BACKGROUND[0] as u8,
            BACKGROUND[1] as u8,
            BACKGROUND[2] as u8,
        )),
    );
    canvas.draw_atlas(
        image,
        vec![Rect::from_xywh(0.0, 0.0, 16.0, 16.0)],
        vec![placement()],
        Some(vec![color]),
        mode,
        paint,
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let rgba = renderer
        .render_scene(&builder.build(), SIZE)
        .expect("the atlas renders");
    let (x, y) = placement().transform_point(8.0, 8.0);
    let offset = ((y as u32 * SIZE.0 + x as u32) * 4) as usize;
    [rgba[offset], rgba[offset + 1], rgba[offset + 2]]
}

fn assert_near(mode: BlendMode, got: [u8; 3], want: [f64; 3]) {
    assert!(
        got.iter()
            .zip(want)
            .all(|(&got, want)| (f64::from(got) - want).abs() <= 3.0),
        "{mode:?}: read {got:?}, the formula gives {want:?}"
    );
}

/// `Src` draws the image alone and `Modulate` the image times the colour;
/// `Dst`, `SrcAtop` and `Multiply` combine the interpolated sample with the
/// sprite's colour on the filtered quad route. The paint's `SrcOver`
/// composites each over the background.
#[test]
fn an_atlas_blend_mode_combines_each_colour_with_its_sprite() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for mode in [
        BlendMode::Src,
        BlendMode::Modulate,
        BlendMode::Dst,
        BlendMode::SrcAtop,
        BlendMode::Multiply,
    ] {
        assert_near(mode, centre(&renderer, mode, None), expected(mode));
    }

    // Atomic validation parity and cancelling world translation (`1e8 - 1e8`):
    // a trailing out-of-bounds sprite drops the op without faulting the frame,
    // and a valid op under a cancelling huge translation draws at full UV
    // precision.
    let image = Image::solid_color(
        16,
        16,
        Color::rgba(
            IMAGE[0] as u8,
            IMAGE[1] as u8,
            IMAGE[2] as u8,
            IMAGE[3] as u8,
        ),
    );
    let color = Color::rgba(
        COLOR[0] as u8,
        COLOR[1] as u8,
        COLOR[2] as u8,
        COLOR[3] as u8,
    );
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
        &Paint::fill(Color::rgb(
            BACKGROUND[0] as u8,
            BACKGROUND[1] as u8,
            BACKGROUND[2] as u8,
        )),
    );
    // Out-of-bounds second sprite: whole draw_atlas op is dropped atomically.
    canvas.draw_atlas(
        image.clone(),
        vec![
            Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
            Rect::from_xywh(0.0, 0.0, 32.0, 16.0),
        ],
        vec![
            Matrix4::translation(8.0, 8.0, 0.0),
            Matrix4::translation(24.0, 8.0, 0.0),
        ],
        Some(vec![color, color]),
        BlendMode::Dst,
        None,
    );
    // Cancelling huge CTM * sprite translation draws normally.
    canvas.save();
    canvas.translate(1.0e8, 0.0);
    canvas.draw_atlas(
        image,
        vec![Rect::from_xywh(0.0, 0.0, 16.0, 16.0)],
        vec![Matrix4::translation(-1.0e8, 0.0, 0.0) * placement()],
        Some(vec![color]),
        BlendMode::SrcAtop,
        None,
    );
    canvas.restore();
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let rgba = renderer
        .render_scene(&builder.build(), SIZE)
        .expect("cancelling translation and dropped invalid sprite render");
    let bg_offset = ((12 * SIZE.0 + 12) * 4) as usize;
    assert_eq!(
        [rgba[bg_offset], rgba[bg_offset + 1], rgba[bg_offset + 2]],
        [
            BACKGROUND[0] as u8,
            BACKGROUND[1] as u8,
            BACKGROUND[2] as u8
        ],
        "trailing out-of-bounds sprite drops the whole draw_atlas op"
    );
    let (x, y) = placement().transform_point(8.0, 8.0);
    let offset = ((y as u32 * SIZE.0 + x as u32) * 4) as usize;
    assert_near(
        BlendMode::SrcAtop,
        [rgba[offset], rgba[offset + 1], rgba[offset + 2]],
        expected(BlendMode::SrcAtop),
    );
}

/// The paint's blend mode composites the combined sprite: under `Plus` it
/// adds to the background, where the atlas's own mode only combines.
#[test]
fn the_paint_blend_mode_composites_the_atlas() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let plus = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Plus);
    for mode in [BlendMode::Modulate, BlendMode::Dst] {
        let over = expected(mode);
        // `expected` composited over; `Plus` adds the combined colour whole.
        let combined_alpha = match mode {
            BlendMode::Modulate => IMAGE[3] / 255.0 * COLOR[3] / 255.0,
            _ => COLOR[3] / 255.0,
        };
        let want: [f64; 3] = std::array::from_fn(|channel| {
            (over[channel] + BACKGROUND[channel] * combined_alpha).min(255.0)
        });
        assert_near(mode, centre(&renderer, mode, Some(&plus)), want);
    }

    // `paint.color` RGB tints uniformly across `Modulate` and non-`Modulate`
    // sprite blends (`Multiply`): opaque white sprite + opaque white colour
    // under half-alpha green paint reads `[0, 128, 0]` over black in both.
    let green_tint = Paint::fill(Color::rgba(0, 255, 0, 128));
    let white_sprite = Image::solid_color(16, 16, Color::WHITE);
    for mode in [BlendMode::Modulate, BlendMode::Multiply] {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
            &Paint::fill(Color::BLACK),
        );
        canvas.draw_atlas(
            white_sprite.clone(),
            vec![Rect::from_xywh(0.0, 0.0, 16.0, 16.0)],
            vec![placement()],
            Some(vec![Color::WHITE]),
            mode,
            Some(&green_tint),
        );
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let rgba = renderer
            .render_scene(&builder.build(), SIZE)
            .expect("green-tinted atlas renders");
        let (x, y) = placement().transform_point(8.0, 8.0);
        let offset = ((y as u32 * SIZE.0 + x as u32) * 4) as usize;
        assert_near(
            mode,
            [rgba[offset], rgba[offset + 1], rgba[offset + 2]],
            [0.0, 128.0, 0.0],
        );
    }
}
