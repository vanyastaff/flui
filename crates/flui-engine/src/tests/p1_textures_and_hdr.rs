//! GPU readback and resource tests for `etagere` atlas slot reclamation,
//! single-segment 9-patch / sprite batching, GPU mipmap generation, `KTX2`
//! block-compressed textures, `Display P3`, `HdrColor`, and `Rgba16Float` capture.

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{
        BlendMode, FilterQuality, Image, ImageShader, Ktx2Error, Ktx2Format, Ktx2Image, Paint,
        Shader, TileMode,
    },
    styling::{Color, HdrColor},
};

use crate::{painter::FramePainter, resources::texture_cache::TextureKey};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn etagere_atlas_reclaims_individual_slots_and_batches_nine_slice_and_sprites() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let icon_red = Image::from_rgba8(16, 16, [255u8, 0, 0, 255].repeat(16 * 16));
    let icon_green = Image::from_rgba8(16, 16, [0u8, 255, 0, 255].repeat(16 * 16));
    let icon_blue = Image::from_rgba8(16, 16, [0u8, 0, 255, 255].repeat(16 * 16));

    // Build a 12x12 9-patch image: 4px yellow border, 4x4 magenta center.
    let mut nine_data = vec![0u8; 12 * 12 * 4];
    for y in 0..12u32 {
        for x in 0..12u32 {
            let idx = ((y * 12 + x) * 4) as usize;
            let in_center = (4..8).contains(&x) && (4..8).contains(&y);
            let px = if in_center {
                [255, 0, 255, 255]
            } else {
                [255, 255, 0, 255]
            };
            nine_data[idx..idx + 4].copy_from_slice(&px);
        }
    }
    let nine_patch = Image::from_rgba8(12, 12, nine_data);

    let domain = std::sync::Arc::clone(renderer.context().domain());
    let mut painter = FramePainter::with_domain(domain, wgpu::TextureFormat::Rgba8Unorm, (96, 64));

    // 1. Verify individual `etagere` slot deallocation and immediate slot reuse.
    let key_red = TextureKey::from_image(&icon_red);
    let key_green = TextureKey::from_image(&icon_green);
    let uv_red = painter
        .texture_cache_mut()
        .load_image(&icon_red)
        .expect("load red icon")
        .uv_rect
        .expect("16x16 icon packs into atlas");
    let uv_green = painter
        .texture_cache_mut()
        .load_image(&icon_green)
        .expect("load green icon")
        .uv_rect
        .expect("16x16 icon packs into atlas");
    assert_ne!(uv_red, uv_green);

    assert!(painter.texture_cache_mut().evict_entry(&key_red));
    let uv_blue = painter
        .texture_cache_mut()
        .load_image(&icon_blue)
        .expect("load blue icon")
        .uv_rect
        .expect("16x16 blue icon packs into reclaimed atlas slot");
    let uv_green_after = painter
        .texture_cache_mut()
        .get(&key_green)
        .expect("green icon remains resident across red eviction")
        .uv_rect
        .expect("green icon keeps atlas UV");
    assert_eq!(
        uv_blue, uv_red,
        "etagere reuses the deallocated 16x16 slot immediately"
    );
    assert_eq!(uv_green_after, uv_green);

    // 2. Verify icon + 9-patch + draw_atlas stay in the single active segment (`draw_order_len == 0`).
    painter.begin_frame().expect("begin frame");
    let mut canvas = Canvas::new();
    canvas.draw_image(icon_blue, Rect::from_xywh(4.0, 4.0, 16.0, 16.0), None);
    canvas.draw_image_nine_slice(
        nine_patch,
        Rect::from_ltrb(4.0, 4.0, 8.0, 8.0),
        Rect::from_xywh(24.0, 4.0, 32.0, 32.0),
        None,
    );
    canvas.draw_atlas(
        icon_green,
        vec![Rect::from_xywh(0.0, 0.0, 16.0, 16.0)],
        vec![Matrix4::translation(64.0, 4.0, 0.0)],
        None,
        BlendMode::SrcOver,
        None,
    );
    let dl = canvas.finish();

    let mut scene_builder = SceneBuilder::new();
    scene_builder.add_picture(dl);
    let scene = scene_builder.build();

    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::walk::record_scene(
            scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("record batched scene");
    }
    assert_eq!(
        painter.draw_order_len(),
        0,
        "icon, 9-patch, and sprite draws stay in one unsplit DrawSegment"
    );
    painter.finish_frame();

    // 3. Verify pixel-accurate readback of all three batched primitives.
    let bytes = renderer
        .render_scene(&scene, (96, 64))
        .expect("render batched atlas scene");
    assert_eq!(pixel_at(&bytes, 96, 10, 10), [0, 0, 255, 255]);
    // 9-patch top-left 4px border = yellow, stretched interior = magenta.
    assert_eq!(pixel_at(&bytes, 96, 26, 6), [255, 255, 0, 255]);
    assert_eq!(pixel_at(&bytes, 96, 40, 20), [255, 0, 255, 255]);
    // Sprite drawn via `draw_atlas` at (64, 4) = green.
    assert_eq!(pixel_at(&bytes, 96, 70, 10), [0, 255, 0, 255]);
}

#[test]
fn gpu_mipmap_pyramid_filters_minified_checkerboard_smoothly() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // High-frequency 64x64 1px black/white checkerboard.
    let mut checker = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64u32 {
        for x in 0..64u32 {
            let v = if (x + y) % 2 == 0 { 255u8 } else { 0u8 };
            checker.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let mipmapped = Image::from_rgba8(64, 64, checker).with_mipmaps();
    assert!(mipmapped.wants_mipmaps());

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    // Minify 8x (64x64 -> 8x8, selecting mip level 3 where every texel averages to 0.5).
    canvas.draw_image_region(
        mipmapped.clone(),
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
        None,
    );
    // Also minify via `Shader::Image` with `FilterQuality::High` (explicit mip LOD).
    let img_shader = ImageShader::from_image(mipmapped, TileMode::Repeat, TileMode::Repeat)
        .with_filter_quality(FilterQuality::High)
        .with_transform([[0.125, 0.0, 20.0], [0.0, 0.125, 4.0], [0.0, 0.0, 1.0]]);
    canvas.draw_rect(
        Rect::from_xywh(20.0, 4.0, 8.0, 8.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::image(img_shader)),
    );
    builder.add_picture(canvas.finish());

    let bytes = renderer
        .render_scene(&builder.build(), (32, 16))
        .expect("render mipmapped checkerboard");

    for &(x, y) in &[(6u32, 6u32), (9, 9), (22, 6), (25, 9)] {
        let px = pixel_at(&bytes, 32, x, y);
        assert!(
            px[0].abs_diff(128) <= 6
                && px[1].abs_diff(128) <= 6
                && px[2].abs_diff(128) <= 6
                && px[3] == 255,
            "8x minified checkerboard at ({x}, {y}) must read smooth ~50% grey, got {px:?}"
        );
    }
}

#[test]
fn ktx2_bc1_compressed_container_validates_uploads_and_reads_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Corrupt headers and truncated mip payloads fail before GPU upload.
    assert_eq!(
        Ktx2Image::parse(b"not a ktx2"),
        Err(Ktx2Error::InvalidHeader)
    );

    // 2. Build a 16x16 two-mip BC1 KTX2 image: left half pure Red, right half pure Green.
    let make_red_green = |w: u32, h: u32| -> Vec<u8> {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _y in 0..h {
            for x in 0..w {
                if x < w / 2 {
                    rgba.extend_from_slice(&[255, 0, 0, 255]);
                } else {
                    rgba.extend_from_slice(&[0, 255, 0, 255]);
                }
            }
        }
        rgba
    };
    let mip0 = Ktx2Image::compress_rgba8_to_bc1(16, 16, &make_red_green(16, 16));
    let mip1 = Ktx2Image::compress_rgba8_to_bc1(8, 8, &make_red_green(8, 8));
    let encoded =
        Ktx2Image::encode(Ktx2Format::Bc1RgbaUnorm, 16, 16, &[mip0, mip1]).expect("encode KTX2");

    // Truncating the payload by 1 byte is rejected by `Ktx2Image::parse`.
    assert!(matches!(
        Ktx2Image::parse(&encoded[..encoded.len() - 1]),
        Err(Ktx2Error::CorruptLevel { level: 1 })
    ));

    let ktx_img = Image::from_ktx2_bytes(&encoded).expect("parse KTX2 image");
    assert_eq!((ktx_img.width(), ktx_img.height()), (16, 16));
    assert!(ktx_img.ktx2().is_some());

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_image(ktx_img, Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
    builder.add_picture(canvas.finish());

    let bytes = renderer
        .render_scene(&builder.build(), (16, 16))
        .expect("render BC1 KTX2 texture");
    let left = pixel_at(&bytes, 16, 2, 8);
    let right = pixel_at(&bytes, 16, 13, 8);
    assert!(
        left[0] >= 245 && left[1] <= 8 && left[2] <= 8 && left[3] == 255,
        "BC1 left half reads red: {left:?}"
    );
    assert!(
        right[1] >= 245 && right[0] <= 8 && right[2] <= 8 && right[3] == 255,
        "BC1 right half reads green: {right:?}"
    );
}

#[test]
fn display_p3_hdr_color_and_rgba16f_capture_preserve_precision() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Display P3 <-> sRGB round-trip and wide-gamut extended sRGB preservation.
    let srgb_orange = Color::from_rgba_f32_array([0.9, 0.45, 0.15, 1.0]);
    let p3 = srgb_orange.to_display_p3();
    let round_trip = Color::from_display_p3(p3[0], p3[1], p3[2], p3[3]);
    assert!((round_trip.red_f32() - srgb_orange.red_f32()).abs() < 1e-4);
    assert!((round_trip.green_f32() - srgb_orange.green_f32()).abs() < 1e-4);
    assert!((round_trip.blue_f32() - srgb_orange.blue_f32()).abs() < 1e-4);

    // Pure Display P3 red (1, 0, 0) exceeds sRGB red (`r > 1.0`, `g < 0.0` in linear sRGB).
    let p3_primary_red = HdrColor::from_display_p3(1.0, 0.0, 0.0, 1.0);
    let [lr, lg, _lb, la] = p3_primary_red.to_linear_rgba();
    assert!(lr > 1.09 && lg < -0.04 && (la - 1.0).abs() < 1e-6);

    // Super-white HDR highlight (`linear = 4.0`) rolls off cleanly under `tone_map_to_sdr`.
    let specular = HdrColor::from_linear_rgba(4.0, 2.0, 1.0, 1.0);
    let mapped = specular.tone_map_to_sdr(1.0);
    assert!((mapped.red_f32() - 1.0).abs() < 1e-5);
    assert!(mapped.green_f32() < mapped.red_f32() && mapped.blue_f32() < mapped.green_f32());

    // 2. `HeadlessRenderer::render_scene_rgba16f` preserves sub-8-bit gradient precision.
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    // Very shallow dark ramp (0.0 -> 2/255 across 32 pixels): 8-bit target quantizes
    // adjacent pixels to identical integers, while `Rgba16Float` keeps monotonic floats!
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 4.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
            Offset::new(0.0, 0.0),
            Offset::new(32.0, 0.0),
            vec![Color::rgb(0, 0, 0), Color::rgb(2, 2, 2)],
        )),
    );
    builder.add_picture(canvas.finish());

    let hdr_pixels = renderer
        .render_scene_rgba16f(&builder.build(), (32, 4))
        .expect("Rgba16Float capture succeeds");
    assert_eq!(hdr_pixels.len(), 32 * 4);
    let p_a = hdr_pixels[5][0];
    let p_b = hdr_pixels[12][0];
    let p_c = hdr_pixels[24][0];
    assert!(
        p_a > 0.0 && p_b > p_a && p_c > p_b && p_c < (2.5 / 255.0),
        "Rgba16Float ramp preserves sub-LSB monotonic float steps: {p_a} < {p_b} < {p_c}"
    );
}
