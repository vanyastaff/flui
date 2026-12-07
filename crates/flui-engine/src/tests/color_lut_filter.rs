//! GPU readback tests for 1D and 3D trilinear `ColorLut` image filters.

use flui_foundation::geometry::Rect;
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{ColorLut, ImageFilter, Paint},
    styling::Color,
};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn color_lut_1d_and_3d_trilinear_filters_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1D LUT: invert Red, halve Green, force Blue to 200, keep Alpha.
    let mut lut_1d_bytes = [0_u8; 1024];
    for i in 0..256 {
        lut_1d_bytes[i * 4] = (255 - i) as u8;
        lut_1d_bytes[i * 4 + 1] = (i / 2) as u8;
        lut_1d_bytes[i * 4 + 2] = 200;
        lut_1d_bytes[i * 4 + 3] = i as u8;
    }
    let lut_1d = ColorLut::try_from_1d_rgba8(lut_1d_bytes).expect("valid 1D LUT");

    let mut b1 = SceneBuilder::new();
    b1.push_image_filter(ImageFilter::color_lut(lut_1d));
    let mut c1 = Canvas::new();
    c1.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::rgb(55, 160, 10)),
    );
    b1.add_picture(c1.finish());
    b1.pop();
    let out_1d = renderer
        .render_scene(&b1.build(), (32, 32))
        .expect("1D LUT scene renders");
    let px_1d = pixel_at(&out_1d, 32, 16, 16);
    assert!(
        px_1d[0].abs_diff(200) <= 2 && px_1d[1].abs_diff(80) <= 2 && px_1d[2].abs_diff(200) <= 2,
        "1D LUT mismatch: {px_1d:?}"
    );

    // 3D 16^3 LUT: rotate channels (R, G, B) -> (B, R, G).
    let dim: usize = 16;
    let mut lut_3d_bytes = vec![0_u8; dim * dim * dim * 4];
    for bz in 0..dim {
        for gy in 0..dim {
            for rx in 0..dim {
                let off = ((bz * dim + gy) * dim + rx) * 4;
                lut_3d_bytes[off] = ((bz * 255) / (dim - 1)) as u8;
                lut_3d_bytes[off + 1] = ((rx * 255) / (dim - 1)) as u8;
                lut_3d_bytes[off + 2] = ((gy * 255) / (dim - 1)) as u8;
                lut_3d_bytes[off + 3] = 255;
            }
        }
    }
    let lut_3d = ColorLut::try_from_3d_rgba8(dim as u8, lut_3d_bytes).expect("valid 3D LUT");

    let mut b3 = SceneBuilder::new();
    b3.push_image_filter(ImageFilter::color_lut(lut_3d));
    let mut c3 = Canvas::new();
    c3.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::rgb(200, 100, 40)),
    );
    b3.add_picture(c3.finish());
    b3.pop();
    let out_3d = renderer
        .render_scene(&b3.build(), (32, 32))
        .expect("3D LUT scene renders");
    let px_3d = pixel_at(&out_3d, 32, 16, 16);
    assert!(
        px_3d[0].abs_diff(40) <= 4 && px_3d[1].abs_diff(200) <= 4 && px_3d[2].abs_diff(100) <= 4,
        "3D trilinear LUT channel rotation mismatch: {px_3d:?}"
    );
}
