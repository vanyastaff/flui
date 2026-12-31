//! GPU readback and wide-gamut precision tests for Display P3, `LinearRgba`,
//! and `Rgba16Float` headless capture.

use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{BlendMode, Clip, ClipOp, Paint, Shader},
    styling::{Color, ColorRamp, LinearRgba},
};

#[test]
fn display_p3_linear_rgba_and_rgba16f_capture_preserve_precision() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let srgb_orange = Color::from_rgba_f32_array([0.9, 0.45, 0.15, 1.0]);
    let p3 = srgb_orange.to_display_p3();
    let round_trip = Color::display_p3(p3[0], p3[1], p3[2], p3[3]);
    assert!((round_trip.red_f32() - srgb_orange.red_f32()).abs() < 1e-4);
    assert!((round_trip.green_f32() - srgb_orange.green_f32()).abs() < 1e-4);
    assert!((round_trip.blue_f32() - srgb_orange.blue_f32()).abs() < 1e-4);

    // Pure Display P3 red (1, 0, 0) exceeds sRGB red (`r > 1.0`, `g < 0.0` in linear sRGB).
    let p3_primary_red = LinearRgba::from_display_p3(1.0, 0.0, 0.0, 1.0);
    let [lr, lg, _lb, la] = p3_primary_red.to_linear_rgba();
    assert!(lr > 1.09 && lg < -0.04 && (la - 1.0).abs() < 1e-6);

    // Super-white HDR highlight (`linear = 4.0`) rolls off cleanly under `tone_map_to_sdr`.
    let specular = LinearRgba::from_linear_rgba(4.0, 2.0, 1.0, 1.0);
    let mapped = specular.tone_map_to_sdr(1.0);
    assert!((mapped.red_f32() - 1.0).abs() < 1e-5);
    assert!(mapped.green_f32() < mapped.red_f32() && mapped.blue_f32() < mapped.green_f32());

    // `HeadlessRenderer::render_scene_rgba16f` preserves sub-8-bit gradient precision.
    // A gradient dithers per pixel (ADR-0470 §4), so the steps are read as the means
    // of whole 8x8 dither cells, over which the dither averages out.
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 8.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
            Offset::new(0.0, 0.0),
            Offset::new(32.0, 0.0),
            crate::tests::support::straight_srgb([Color::rgb(0, 0, 0), Color::rgb(2, 2, 2)]),
        )),
    );
    builder.add_picture(canvas.finish());

    let hdr_pixels = renderer
        .render_scene_rgba16f(&builder.build(), (32, 8))
        .expect("Rgba16Float capture succeeds");
    assert_eq!(hdr_pixels.len(), 32 * 8);
    let red: Vec<f32> = hdr_pixels.iter().map(|pixel| pixel[0]).collect();
    let means = cell_means(&red, 32, 8);
    assert!(
        means[0] > 0.0
            && means.windows(2).all(|pair| pair[1] > pair[0])
            && means[3] < (2.5 / 255.0),
        "Rgba16Float ramp preserves sub-LSB monotonic float steps: {means:?}"
    );
}

/// The mean of each 8x8 cell of `row_major` (`width` pixels a row), channel 0.
fn cell_means(row_major: &[f32], width: usize, height: usize) -> Vec<f32> {
    let mut means = Vec::new();
    for cell_y in 0..height / 8 {
        for cell_x in 0..width / 8 {
            let sum: f32 = (0..8)
                .flat_map(|y| (0..8).map(move |x| (cell_y * 8 + y) * width + cell_x * 8 + x))
                .map(|at| row_major[at])
                .sum();
            means.push(sum / 64.0);
        }
    }
    means
}

/// ADR-0470 §4: a gradient from `#202020` to `#242424` across 1024 pixels on an
/// 8-bit target dithers, so the mean of each 8x8 cell tracks the exact ramp within
/// `0.225` of a code step where rounding alone is off by up to `0.5`: 0.1 since noise of 0.4 of
/// a step (ADR-0525 §4) leaves a colour as near to a code as that alone, 0.1 since Direct3D
/// lets a card round a colour 0.6 of a step away, and the rest for a cell of 64 pixels. The
/// dither is sign-preserving and not clamped: an extended stop keeps its range on a float
/// target. The presentation blit does not dither, so the capture reads the working target's
/// values.
#[test]
fn a_dithered_ramp_tracks_the_exact_ramp() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    const WIDTH: usize = 1024;
    const HEIGHT: usize = 8;

    let ramp = |ramp: ColorRamp| {
        let mut builder = SceneBuilder::new();
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, WIDTH as f64, HEIGHT as f64),
            &Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
                Offset::new(0.0, 0.0),
                Offset::new(WIDTH as f64, 0.0),
                ramp,
            )),
        );
        builder.add_picture(canvas.finish());
        builder.build()
    };

    let rgba = renderer
        .render_scene(
            &ramp(crate::tests::support::straight_srgb([
                Color::rgb(0x20, 0x20, 0x20),
                Color::rgb(0x24, 0x24, 0x24),
            ])),
            (WIDTH as u32, HEIGHT as u32),
        )
        .expect("RGBA8 capture succeeds");
    let red: Vec<f32> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| f32::from(pixel[0]))
        .collect();
    // The exact ramp at a pixel's centre, in code steps.
    let exact = |x: f32| 32.0 + 4.0 * (x + 0.5) / WIDTH as f32;
    let means = cell_means(&red, WIDTH, HEIGHT);
    let mut worst_cell = 0.0_f32;
    for (cell, mean) in means.iter().enumerate() {
        let expected: f32 = (0..8).map(|x| exact((cell * 8 + x) as f32)).sum::<f32>() / 8.0;
        worst_cell = worst_cell.max((mean - expected).abs());
    }
    assert!(
        worst_cell <= 0.225,
        "each 8x8 cell's mean is within 0.225 of a code step of the exact ramp: {worst_cell}"
    );
    // Undithered, a pixel rounds to the nearest step: some cells sit near a half step off.
    let rounded_worst = (0..WIDTH / 8)
        .map(|cell| {
            let rounded: f32 = (0..8)
                .map(|x| exact((cell * 8 + x) as f32).round())
                .sum::<f32>()
                / 8.0;
            let expected: f32 = (0..8).map(|x| exact((cell * 8 + x) as f32)).sum::<f32>() / 8.0;
            (rounded - expected).abs()
        })
        .fold(0.0_f32, f32::max);
    assert!(
        rounded_worst > 0.4,
        "the bar is one rounding misses: {rounded_worst}"
    );

    // An extended stop keeps its range: a ramp to Display P3 red on a float target.
    let p3_red = Color::display_p3(1.0, 0.0, 0.0, 1.0);
    let wide = renderer
        .render_scene_rgba16f(
            &ramp(ColorRamp::from([p3_red, p3_red])),
            (WIDTH as u32, HEIGHT as u32),
        )
        .expect("Rgba16Float capture succeeds");
    let [red, green, blue, _] = p3_red.to_rgba_f32_array();
    for pixel in &wide {
        assert!(
            (pixel[0] - red).abs() < 4e-3
                && (pixel[1] - green).abs() < 4e-3
                && (pixel[2] - blue).abs() < 4e-3,
            "a wide stop is not clipped and stays within the dither: {pixel:?}"
        );
        assert!(
            pixel[0] > 1.0 && pixel[1] < 0.0 && pixel[2] < 0.0,
            "{pixel:?}"
        );
    }
}

/// ADR-0470 §1, §2: a Display P3 red fill reads outside sRGB on an `Rgba16Float`
/// working target and clips to `(1, 0, 0)` on an 8-bit one.
#[test]
fn display_p3_red_keeps_its_gamut_in_a_wide_target() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let p3_red = Color::display_p3(1.0, 0.0, 0.0, 1.0);
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), &Paint::fill(p3_red));
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    let wide = renderer
        .render_scene_rgba16f(&scene, (8, 8))
        .expect("Rgba16Float capture succeeds");
    let [red, green, blue, _] = p3_red.to_rgba_f32_array();
    for pixel in &wide {
        assert!(
            (pixel[0] - red).abs() < 2e-3
                && (pixel[1] - green).abs() < 2e-3
                && (pixel[2] - blue).abs() < 2e-3
                && (pixel[3] - 1.0).abs() < 1e-3,
            "P3 red reads outside sRGB: {pixel:?} against {red} {green} {blue}"
        );
    }

    let narrow = renderer
        .render_scene(&scene, (8, 8))
        .expect("RGBA8 capture succeeds");
    for pixel in narrow.as_chunks::<4>().0 {
        assert_eq!(
            *pixel,
            [255, 0, 0, 255],
            "an 8-bit target clips per channel"
        );
    }
}

#[test]
fn rgba16f_plus_blend_under_antialias_clip_preserves_hdr_sum_above_one() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let backdrop = Color::rgba(192, 128, 64, 255);
    let foreground = Color::rgba(192, 200, 64, 255);

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(backdrop),
    );
    canvas.save();
    canvas.clip_rrect_with(
        RRect::from_rect_circular(Rect::from_xywh(2.0, 2.0, 12.0, 12.0), 3.0),
        ClipOp::Intersect,
        Clip::AntiAlias,
    );
    canvas.save_layer(
        Some(Rect::from_xywh(2.0, 2.0, 12.0, 12.0)),
        &Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Plus),
    );
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 12.0, 12.0),
        &Paint::fill(foreground),
    );
    canvas.restore();
    canvas.restore();
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    let hdr = renderer
        .render_scene_rgba16f(&scene, (16, 16))
        .expect("Rgba16Float Plus under AA clip renders");
    let center = hdr[(8 * 16 + 8) as usize];
    let outside = hdr[0];

    let expected_r = 384.0_f32 / 255.0;
    let expected_g = 328.0_f32 / 255.0;
    let expected_b = 128.0_f32 / 255.0;
    assert!(
        (center[0] - expected_r).abs() < 1e-3
            && (center[1] - expected_g).abs() < 1e-3
            && (center[2] - expected_b).abs() < 1e-3
            && (center[3] - 1.0).abs() < 1e-3,
        "HDR Plus under AA clip must preserve unclamped RGB > 1.0: got {center:?}, expected [{expected_r}, {expected_g}, {expected_b}, 1.0]"
    );
    assert!(
        (outside[0] - 192.0 / 255.0).abs() < 1e-3
            && (outside[1] - 128.0 / 255.0).abs() < 1e-3
            && (outside[2] - 64.0 / 255.0).abs() < 1e-3
            && (outside[3] - 1.0).abs() < 1e-3,
        "outside AA clip must keep backdrop untouched: {outside:?}"
    );

    let sdr = renderer
        .render_scene(&scene, (16, 16))
        .expect("SDR Plus under AA clip renders");
    let sdr_idx = (8 * 16 + 8) * 4;
    assert_eq!(sdr[sdr_idx], 255);
    assert_eq!(sdr[sdr_idx + 1], 255);
    assert!(sdr[sdr_idx + 2].abs_diff(128) <= 1);
    assert_eq!(sdr[sdr_idx + 3], 255);
}

#[test]
fn rgba16f_erode_image_filter_preserves_hdr_channels_above_one_and_shrinks_at_decal_edge() {
    use flui_painting::paint::{FilterLength, ImageFilter};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let mut builder = SceneBuilder::new();
    let mut backdrop_cv = Canvas::new();
    backdrop_cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::BLACK),
    );
    builder.add_picture(backdrop_cv.finish());
    builder.push_image_filter(ImageFilter::erode(FilterLength::new(2.0)));
    let mut canvas = Canvas::new();
    // Build a 12x12 HDR source patch at `(2..14, 2..14)` with RGB > 1.0 via `BlendMode::Plus`.
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 12.0, 12.0),
        &Paint::fill(Color::rgba(192, 160, 64, 255)),
    );
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 12.0, 12.0),
        &Paint::fill(Color::rgba(192, 160, 64, 255)).with_blend_mode(BlendMode::Plus),
    );
    builder.add_picture(canvas.finish());
    builder.pop();
    let scene = builder.build();

    let hdr = renderer
        .render_scene_rgba16f(&scene, (16, 16))
        .expect("Rgba16Float erode filter renders");
    let center = hdr[(8 * 16 + 8) as usize];
    let eroded_border = hdr[(8 * 16 + 2) as usize];

    let expected_r = 384.0_f32 / 255.0;
    let expected_g = 320.0_f32 / 255.0;
    let expected_b = 128.0_f32 / 255.0;
    assert!(
        (center[0] - expected_r).abs() < 5e-3
            && (center[1] - expected_g).abs() < 5e-3
            && (center[2] - expected_b).abs() < 5e-3
            && (center[3] - 1.0).abs() < 5e-3,
        "Rgba16Float erode must preserve interior HDR RGB > 1.0 without clamping to 1.0: got {center:?}"
    );
    assert!(
        eroded_border[0] < 1e-3 && eroded_border[1] < 1e-3 && eroded_border[2] < 1e-3,
        "erode radius 2 must shrink 2px border against transparent decal edge over black backdrop: got {eroded_border:?}"
    );
}

/// ADR-0470 §3: an `Rgba16Float` image uploads at its own depth, outside the RGBA8
/// atlas, and keeps its extended channels on a float target; an 8-bit target clips
/// them.
#[test]
fn a_wide_image_keeps_its_range_on_a_float_target() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // (1.25, -0.25, 0.5, 1.0) as little-endian half floats, an 8x8 image.
    let pixel: [u16; 4] = [0x3D00, 0xB400, 0x3800, 0x3C00];
    let data: Vec<u8> = std::iter::repeat_n(pixel, 64)
        .flatten()
        .flat_map(u16::to_le_bytes)
        .collect();
    let image = flui_painting::paint::Image::try_from_pixels(
        8,
        8,
        data,
        flui_painting::paint::ImagePixels::Rgba16Float,
    )
    .expect("finite half floats");
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    let wide = renderer
        .render_scene_rgba16f(&scene, (8, 8))
        .expect("Rgba16Float capture succeeds");
    for pixel in &wide {
        assert!(
            (pixel[0] - 1.25).abs() < 2e-3
                && (pixel[1] + 0.25).abs() < 2e-3
                && (pixel[2] - 0.5).abs() < 2e-3,
            "the image's extended channels reach the target: {pixel:?}"
        );
    }
    let narrow = renderer
        .render_scene(&scene, (8, 8))
        .expect("RGBA8 capture succeeds");
    for pixel in narrow.as_chunks::<4>().0 {
        // Blue, half way, lands on either code beside 127.5.
        assert!(
            pixel[0] == 255 && pixel[1] == 0 && matches!(pixel[2], 127 | 128) && pixel[3] == 255,
            "an 8-bit target clips per channel: {pixel:?}"
        );
    }
}

/// ADR-0470 §3: an `Rgba16Float` image drawn minified at `FilterQuality::Medium`
/// samples a mip chain the float downsample pipeline generated, and its levels keep
/// the extended channels.
#[test]
fn a_wide_image_with_a_mip_chain_keeps_its_range() {
    use flui_painting::paint::FilterQuality;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // (1.25, -0.25, 0.5, 1.0) as little-endian half floats, a 32x32 image.
    let pixel: [u16; 4] = [0x3D00, 0xB400, 0x3800, 0x3C00];
    let data: Vec<u8> = std::iter::repeat_n(pixel, 32 * 32)
        .flatten()
        .flat_map(u16::to_le_bytes)
        .collect();
    let image = flui_painting::paint::Image::try_from_pixels(
        32,
        32,
        data,
        flui_painting::paint::ImagePixels::Rgba16Float,
    )
    .expect("finite half floats");
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_image(
        image,
        Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
        Some(&Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::Medium)),
    );
    builder.add_picture(canvas.finish());

    let wide = renderer
        .render_scene_rgba16f(&builder.build(), (4, 4))
        .expect("Rgba16Float capture succeeds");
    for pixel in &wide {
        assert!(
            (pixel[0] - 1.25).abs() < 4e-3
                && (pixel[1] + 0.25).abs() < 4e-3
                && (pixel[2] - 0.5).abs() < 4e-3
                && (pixel[3] - 1.0).abs() < 4e-3,
            "a minified wide image keeps its range: {pixel:?}"
        );
    }
}

/// Two 3D instances share one recorded surface only when their whole background
/// matches: a Display P3 red and an sRGB red clip to the same bytes, and each quad
/// still shows its own on a float target (ADR-0470 §1).
#[test]
fn wide_backgrounds_that_clip_alike_keep_their_own_3d_surfaces() {
    use flui_foundation::geometry::Matrix4;
    use flui_painting::scene3d::{Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d};
    use std::sync::Arc;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let p3_red = Color::display_p3(1.0, 0.0, 0.0, 1.0);
    assert_eq!(p3_red.to_rgba8(), Color::RED.to_rgba8());
    let list = Arc::new(Canvas::new().finish());
    let quad = |background: Color, x: f64| {
        MeshInstance3d::new(
            Mesh3d::quad(0.9, 0.9),
            PbrMaterial::default()
                .try_live_2d_surface(Arc::clone(&list), 16, 16, background)
                .expect("valid surface depth"),
            Matrix4::translation(x, 0.0, 0.0),
        )
    };
    let camera = Camera3d::perspective([0.0, 0.0, 3.0], [0.0, 0.0, 0.0], 45.0_f64.to_radians());
    let scene3d = Scene3d::new(camera)
        .with_instance(quad(p3_red, -0.5))
        .with_instance(quad(Color::RED, 0.5));
    let viewport = Rect::from_xywh(0.0, 0.0, 64.0, 32.0);
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_scene3d(viewport, scene3d);
    builder.add_picture(canvas.finish());

    let wide = renderer
        .render_scene_rgba16f(&builder.build(), (64, 32))
        .expect("Rgba16Float capture succeeds");
    // The quads mirror each other about the camera's axis, so mirrored texels are lit
    // alike and differ only by their surfaces.
    let at = |x: usize| wide[16 * 64 + x];
    let (left, right) = (at(24), at(39));
    assert!(
        right[0] > 0.05 && left[1] < right[1] - 0.01,
        "the P3 quad shows its own background: {left:?} against {right:?}"
    );
}

/// `Screen` clamps nothing on a float target: over a highlight, a source up to 1.0 leaves what is
/// above 1.0, and a transparent one leaves the highlight as it was.
#[test]
fn screen_over_a_highlight_keeps_what_is_above_one() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let half = Color::rgba(192, 192, 192, 255);
    let over = Color::rgba(51, 102, 153, 255);
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    let whole = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
    canvas.draw_rect(whole, &Paint::fill(half));
    canvas.draw_rect(whole, &Paint::fill(half).with_blend_mode(BlendMode::Plus));
    for (left, color) in [(0.0, over), (8.0, Color::TRANSPARENT)] {
        canvas.draw_rect(
            Rect::from_xywh(left, 0.0, 8.0, 16.0),
            &Paint::fill(color).with_blend_mode(BlendMode::Screen),
        );
    }
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene_rgba16f(&builder.build(), (16, 16))
        .expect("the scene renders");
    let highlight = 384.0_f32 / 255.0;
    for (channel, source) in [51.0_f32, 102.0, 153.0].into_iter().enumerate() {
        let source = source / 255.0;
        let expected = source + highlight - source * highlight;
        assert!(
            (pixels[8 * 16 + 4][channel] - expected).abs() < 2e-3,
            "channel {channel}: {:?} where {expected}",
            pixels[8 * 16 + 4]
        );
        assert!(
            (pixels[8 * 16 + 12][channel] - highlight).abs() < 2e-3,
            "a transparent source: {:?}",
            pixels[8 * 16 + 12]
        );
    }
}

/// A source above 1.0 under `Screen` is taken as 1.0: over a highlight it leaves white, where its
/// weight below nothing would leave a dark spot. Every route that can bring one is held to 1.0
/// before the clip's coverage scales it, so a pixel the clip covers by `c` is
/// `1.0 * c + 1.5 * (1 - c)`. An image with a colour filter brings none, as each filter answers
/// at most 1.0.
///
/// Red-check: draw `Screen` by `fs_main` over a float target.
/// ```diff
/// src/pipelines/variants.rs
/// -        "fs_screen"
/// +        "fs_main"
/// ```
/// Hold the source of a fill to 1.0 after its coverage has scaled it.
/// ```diff
/// src/shaders/include/fragment_folded.wgsl
/// -    return min(premultipliedSource(shaded), vec4<f32>(1.0)) * coverage;
/// +    return min(premultipliedSource(shaded) * coverage, vec4<f32>(1.0));
/// ```
/// Or hold that of an image so.
/// ```diff
/// src/shaders/texture_image.wgsl
/// -    return fold_coverage(min(sampledImage(in), vec4<f32>(1.0)), in);
/// +    return min(fold_coverage(sampledImage(in), in), vec4<f32>(1.0));
/// ```
#[test]
fn screen_of_two_highlights_is_white() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{Image, ImagePixels, ImageShader, Path, TileMode};

    const COLUMNS: [&str; 6] = ["image", "image shader", "layer", "box", "path", "gradient"];
    const SIDE: u32 = 16;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // 1.5, 1.5, 1.5, 1.0 as little-endian half floats.
    let data: Vec<u8> = std::iter::repeat_n([0x3E00_u16, 0x3E00, 0x3E00, 0x3C00], 64)
        .flatten()
        .flat_map(u16::to_le_bytes)
        .collect();
    let bright =
        Image::try_from_pixels(8, 8, data, ImagePixels::Rgba16Float).expect("finite half floats");
    let size = (SIDE * COLUMNS.len() as u32, SIDE);
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1));
    // Its red is 1.09.
    let wide = |blue| Color::display_p3(1.0, 0.0, blue, 1.0);
    // Two sums to 1.5.
    let highlight = |canvas: &mut Canvas, area| {
        for level in [255, 128] {
            let paint = Paint::fill(Color::rgba(level, level, level, 255));
            canvas.draw_rect(area, &paint.with_blend_mode(BlendMode::Plus));
        }
    };
    // Each column's content under a rounded clip, or a white rectangle that shows what the clip
    // covers.
    let drawn = |screens: bool| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            whole,
            &Paint::fill(Color::TRANSPARENT).with_blend_mode(BlendMode::Clear),
        );
        if screens {
            highlight(&mut canvas, whole);
        }
        for (column, name) in COLUMNS.into_iter().enumerate() {
            let left = f64::from(SIDE) * column as f64;
            let area = Rect::from_xywh(left, 0.0, f64::from(SIDE), f64::from(SIDE));
            let paint = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Screen);
            canvas.save();
            canvas.clip_rrect_with(
                RRect::from_rect_circular(area, 7.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            );
            match name {
                _ if !screens => canvas.draw_rect(area, &Paint::fill(Color::WHITE)),
                "image" => canvas.draw_image(bright.clone(), area, Some(&paint)),
                "image shader" => {
                    let shader =
                        ImageShader::from_image(bright.clone(), TileMode::Repeat, TileMode::Repeat);
                    canvas.draw_rect(area, &paint.with_shader(Shader::image(shader)));
                }
                "box" => canvas.draw_rect(area, &paint.with_color(wide(0.0))),
                "path" => {
                    let mut roof = Path::new();
                    roof.move_to(Point::new(left - 40.0, -8.0));
                    roof.line_to(Point::new(left + 56.0, -8.0));
                    roof.line_to(Point::new(left + 8.0, 100.0));
                    roof.close();
                    canvas.draw_path(&roof, &paint.with_color(wide(0.0)));
                }
                "gradient" => {
                    let ramp = Shader::linear_gradient(
                        Offset::new(left, 0.0),
                        Offset::new(left + f64::from(SIDE), 0.0),
                        ColorRamp::from([wide(0.0), wide(0.2)]),
                        TileMode::Clamp,
                    );
                    canvas.draw_rect(area.inflate(8.0, 8.0), &paint.with_shader(ramp));
                }
                _ => {
                    canvas.save_layer(Some(area), &paint);
                    highlight(&mut canvas, area);
                    canvas.restore();
                }
            }
            canvas.restore();
        }
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        renderer
            .render_scene_rgba16f(&builder.build(), size)
            .expect("the scene renders")
    };
    let (covered, screened) = (drawn(false), drawn(true));
    let highlight = 383.0_f32 / 255.0;
    for (at, (screened, covered)) in screened.iter().zip(&covered).enumerate() {
        let (x, y) = (at as u32 % size.0, at as u32 / size.0);
        let coverage = covered[3];
        let expected = coverage + highlight * (1.0 - coverage);
        assert!(
            (screened[0] - expected).abs() < 4e-3,
            "{}, ({x}, {y}): {screened:?} where {expected} at coverage {coverage}",
            COLUMNS[(x / SIDE) as usize]
        );
    }
}

/// A fragment program shows a colour past SDR white and one outside sRGB on a float target, over a
/// box, a path and a mesh, and as a filter that answers what it read; an answer no half float
/// holds is bounded, and its alpha is held in `0..=1`.
///
/// Red-check: clamp the colour to `0..=1` in `answeredColor` of `fragment_program_host.wgsl`. A
/// software adapter stores the largest half float for a colour left unbounded there, so the last
/// case tells that bound apart only on a device that stores infinity.
/// ```diff
/// src/shaders/fragment_program_host.wgsl
/// -        clamp(color.rgb, vec3<f32>(-65504.0), vec3<f32>(65504.0)),
/// +        clamp(color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)),
/// ```
#[test]
fn a_program_answers_an_extended_colour() {
    use flui_foundation::geometry::Point;
    use flui_painting::{
        VertexMesh,
        paint::{FragmentProgram, ImageFilter, Path, VertexBlendMode, VertexMode},
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let program = |body: &str| {
        let source =
            format!("fn flui_fragment(_at: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {{ {body} }}");
        FragmentProgram::try_new("extended", source, 0).expect("the program is valid")
    };
    let paint = |body: &str| {
        Paint::fill(Color::WHITE).with_shader(Shader::fragment(program(body).shader()))
    };
    let scene = |record: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new();
        record(&mut canvas);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    };
    let bounds = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
    let bright = "return vec4<f32>(1.25, -0.25, 0.5, 1.0);";
    let expected = [1.25, -0.25, 0.5, 1.0];

    let mut triangle = Path::new();
    triangle.move_to(Point::new(-20.0, -4.0));
    triangle.line_to(Point::new(36.0, -4.0));
    triangle.line_to(Point::new(8.0, 60.0));
    triangle.close();
    let mesh = VertexMesh::new(
        VertexMode::TriangleFan,
        [(0.0, 0.0), (16.0, 0.0), (16.0, 16.0), (0.0, 16.0)]
            .map(Point::from)
            .to_vec(),
        None,
        None,
        vec![0, 1, 2, 3],
    );
    let p3_red = Color::display_p3(1.0, 0.0, 0.0, 1.0);
    let mut filtered = SceneBuilder::new();
    filtered.push_image_filter(
        ImageFilter::try_program(
            program("return flui_input(vec2<f32>(0.0));").shader(),
            0.0,
            0.0,
        )
        .expect("a program that reads its own pixel"),
    );
    let mut canvas = Canvas::new();
    canvas.draw_rect(bounds, &Paint::fill(p3_red));
    filtered.add_picture(canvas.finish());
    filtered.pop();

    for (what, scene, expected) in [
        (
            "a box",
            scene(&|canvas| canvas.draw_rect(bounds, &paint(bright))),
            expected,
        ),
        (
            "a path",
            scene(&|canvas| canvas.draw_path(&triangle, &paint(bright))),
            expected,
        ),
        (
            "a mesh",
            scene(&|canvas| {
                canvas.draw_vertices(mesh.clone(), VertexBlendMode::Src, &paint(bright));
            }),
            expected,
        ),
        (
            "a filter",
            filtered.build(),
            [p3_red.red_f32(), p3_red.green_f32(), p3_red.blue_f32(), 1.0],
        ),
        (
            "an answer past a half float",
            scene(&|canvas| {
                canvas.draw_rect(bounds, &paint("return vec4<f32>(1e30, -1e30, 0.5, 2.0);"));
            }),
            [65504.0, -65504.0, 0.5, 1.0],
        ),
    ] {
        let wide = renderer
            .render_scene_rgba16f(&scene, (16, 16))
            .expect("Rgba16Float capture succeeds");
        let pixel = wide[8 * 16 + 8];
        for (drawn, expected) in pixel.iter().zip(expected) {
            assert!(
                (drawn - expected).abs() < 2e-3,
                "{what}: {pixel:?} against {expected:?}"
            );
        }
        let narrow = renderer
            .render_scene(&scene, (16, 16))
            .expect("RGBA8 capture succeeds");
        let pixel = &narrow[(8 * 16 + 8) * 4..][..4];
        for (drawn, expected) in pixel.iter().zip(expected) {
            assert!(
                (f32::from(*drawn) - expected.clamp(0.0, 1.0) * 255.0).abs() <= 1.0,
                "{what}: an 8-bit target clips per channel: {pixel:?} against {expected:?}"
            );
        }
    }
}
