//! GPU readback tests for automatic trilinear mipmap generation under minification.

use flui_foundation::geometry::Rect;
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{FilterQuality, Image, ImageShader, Paint, Shader, TileMode},
    styling::Color,
};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn gpu_mipmap_pyramid_filters_minified_checkerboard_unlike_mip_zero() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 64x64 image of 4x4 black/white checker blocks (`((x / 4) + (y / 4)) % 2 == 0`):
    // - On mip 0 (64x64), source coordinate `(10.0, 10.0)` sits at the exact centre of
    //   the `[8..12) x [8..12)` 4x4 white block, so bilinear filtering on mip 0 samples
    //   4 white texels and yields pure `[255, 255, 255, 255]`.
    // - At 8x minification (`64x64 -> 8x8`, mip level 3), each `8x8` source footprint
    //   averages two 4x4 white blocks and two 4x4 black blocks to `[128, 128, 128, 255]`.
    // Shifting the 8x8 destination rect by `+0.25` px places interior pixel `(5, 5)`'s
    // fragment centre `(5.5, 5.5)` (1.25 px inside the rect, avoiding 0.5 px edge AA)
    // at `u = (5.5 - 4.25) / 8.0 = 10.0 / 64.0`.
    let mut checker_4x4 = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64u32 {
        for x in 0..64u32 {
            let v = if ((x / 4) + (y / 4)).is_multiple_of(2) {
                255u8
            } else {
                0u8
            };
            checker_4x4.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let unmipmapped = Image::from_rgba8(64, 64, checker_4x4.clone());
    let mipmapped = Image::from_rgba8(64, 64, checker_4x4).with_mipmaps();
    assert!(!unmipmapped.wants_mipmaps());
    assert!(mipmapped.wants_mipmaps());

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 48.0, 16.0),
        &Paint::fill(Color::BLACK),
    );
    // 1. Control without mipmaps: mip 0 bilinear at `src = (2.0, 2.0)` reads pure white.
    canvas.draw_image_region(
        unmipmapped,
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        Rect::from_xywh(4.25, 4.25, 8.0, 8.0),
        None,
    );
    // 2. Mipmapped `draw_image_region` at the identical subpixel alignment reads ~128 grey.
    canvas.draw_image_region(
        mipmapped.clone(),
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        Rect::from_xywh(20.25, 4.25, 8.0, 8.0),
        None,
    );
    // 3. Mipmapped `Shader::Image` with `FilterQuality::High` at the identical alignment.
    let img_shader = ImageShader::from_image(mipmapped, TileMode::Repeat, TileMode::Repeat)
        .with_filter_quality(FilterQuality::High)
        .with_transform([[0.125, 0.0, 36.25], [0.0, 0.125, 4.25], [0.0, 0.0, 1.0]]);
    canvas.draw_rect(
        Rect::from_xywh(36.25, 4.25, 8.0, 8.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::image(img_shader)),
    );
    builder.add_picture(canvas.finish());

    let bytes = renderer
        .render_scene(&builder.build(), (48, 16))
        .expect("render unmipmapped vs mipmapped checkerboards");

    let mip0_px = pixel_at(&bytes, 48, 5, 5);
    assert!(
        mip0_px[0] >= 250 && mip0_px[1] >= 250 && mip0_px[2] >= 250,
        "without mipmaps, 8x minified sample inside 4x4 white block aliases to white, got {mip0_px:?}"
    );

    for &(x, y) in &[(21u32, 5u32), (23, 7), (37, 5), (39, 7)] {
        let px = pixel_at(&bytes, 48, x, y);
        assert!(
            px[0].abs_diff(128) <= 8
                && px[1].abs_diff(128) <= 8
                && px[2].abs_diff(128) <= 8
                && px[3] == 255,
            "with mipmaps, 8x minified sample at ({x}, {y}) averages to ~128 grey on mip 3, got {px:?}"
        );
    }
}
