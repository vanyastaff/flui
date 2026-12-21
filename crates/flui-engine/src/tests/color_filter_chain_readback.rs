//! GPU readback equivalence and render-pass reduction tests for the fused
//! multi-stage [`LayerFilterChain`] pass (`filters::color_chain`).
//!
//! Each test renders a multi-stage chain through the fused `color_chain` path
//! and compares every pixel against an unfused reference that nests one
//! single-stage `save_layer_with_filter` per filter, verifying:
//! - pixel equivalence (`<= 1` LSB on `Rgba8Unorm`, `<= 1 / 255` on `Rgba16Float`),
//! - `GpuWork::render_passes` reduction for 2, 4, 8, and 10 stage chains,
//! - transparent pixels and non-transparent-preserving filters,
//! - all 29 Porter-Duff and W3C blend modes,
//! - out-of-gamut / HDR `Rgba16Float` inputs, and
//! - zero mid-frame pipeline builds after `DeferredPipeline::Filters` warm-up.

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::{
    paint::{BlendMode, ColorMatrix, Paint},
    styling::Color,
};

use crate::{
    device::encoder::{FrameEncoder, GpuWork},
    painter::FramePainter,
    record::command_ir::{GammaDirection, LayerFilter, LayerFilterChain},
    replay::pipeline_deferred::DeferredPipeline,
};

const SIDE: u32 = 32;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const ALL_BLEND_MODES: [BlendMode; 29] = [
    BlendMode::Clear,
    BlendMode::Src,
    BlendMode::Dst,
    BlendMode::SrcOver,
    BlendMode::DstOver,
    BlendMode::SrcIn,
    BlendMode::DstIn,
    BlendMode::SrcOut,
    BlendMode::DstOut,
    BlendMode::SrcAtop,
    BlendMode::DstAtop,
    BlendMode::Xor,
    BlendMode::Plus,
    BlendMode::Modulate,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::HardLight,
    BlendMode::SoftLight,
    BlendMode::Difference,
    BlendMode::Exclusion,
    BlendMode::Multiply,
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
];

fn full_bounds() -> Rect<f64> {
    Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE))
}

/// Paints three distinct quadrants inside the layer: opaque warm colour,
/// translucent cool colour, and untouched transparent pixels.
fn draw_test_quadrants(painter: &mut FramePainter) {
    let half = f64::from(SIDE / 2);
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, half, half),
        &Paint::fill(Color::rgba(220, 110, 45, 255)),
    );
    painter.draw_rect(
        Rect::from_xywh(half, 0.0, half, half),
        &Paint::fill(Color::rgba(40, 150, 210, 160)),
    );
    painter.draw_rect(
        Rect::from_xywh(0.0, half, half, half),
        &Paint::fill(Color::rgba(180, 70, 200, 96)),
    );
    // Bottom-right quadrant stays transparent (0, 0, 0, 0).
}

fn render_chain_rgba8(
    painter: &mut FramePainter,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    filters: &[LayerFilter],
    fused: bool,
    draw: impl FnOnce(&mut FramePainter),
) -> (Vec<[u8; 4]>, GpuWork) {
    let (target, view) = crate::tests::support::create_sampleable_target(
        device,
        "ColorChain Readback Rgba8",
        SIDE,
        SIDE,
        FORMAT,
    );
    let mut encoder = FrameEncoder::new(device, Some("ColorChain Readback Encoder"));
    painter.begin_frame().expect("begin_frame");
    if fused {
        let chain: LayerFilterChain = filters.iter().copied().collect();
        painter.save_layer_with_filter_chain(Some(full_bounds()), chain);
        draw(painter);
        painter.restore_layer();
    } else {
        // Outer-to-inner nesting applies filters[0] first (innermost),
        // then filters[1], ..., up to filters[last] (outermost).
        // Separate each filter layer with an identity Src layer so
        // `restore_layer` does not collapse the reference into a fused chain.
        let barrier = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Src);
        for (i, &filter) in filters.iter().rev().enumerate() {
            if i > 0 {
                painter.save_layer(Some(full_bounds()), &barrier);
            }
            painter.save_layer_with_filter(Some(full_bounds()), filter);
        }
        draw(painter);
        for i in 0..filters.len() {
            painter.restore_layer();
            if i + 1 < filters.len() {
                painter.restore_layer();
            }
        }
    }
    painter
        .render_to_view_with_load(
            &view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            &mut encoder,
        )
        .expect("render_to_view_with_load");
    let work = encoder.work();
    painter.submit_encoder(encoder).expect("submit_encoder");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_pixels(device, queue, &target, SIDE, SIDE);
    (pixels, work)
}

fn assert_rgba8_equivalent(label: &str, fused: &[[u8; 4]], unfused: &[[u8; 4]], max_diff: u8) {
    assert_eq!(fused.len(), unfused.len(), "{label}: pixel count mismatch");
    let mut worst = 0u8;
    let mut worst_idx = 0usize;
    for (idx, (&a, &b)) in fused.iter().zip(unfused.iter()).enumerate() {
        for ch in 0..4 {
            let d = a[ch].abs_diff(b[ch]);
            if d > worst {
                worst = d;
                worst_idx = idx;
            }
        }
    }
    assert!(
        worst <= max_diff,
        "{label}: max channel delta {worst} > {max_diff} at pixel {worst_idx} \
         (fused={:?}, unfused={:?})",
        fused[worst_idx],
        unfused[worst_idx]
    );
}

fn channel_rotate_matrix() -> LayerFilter {
    LayerFilter::ColorMatrix(
        ColorMatrix::new([
            0.0, 0.9, 0.1, 0.0, 0.02, //
            0.1, 0.0, 0.9, 0.0, 0.01, //
            0.85, 0.15, 0.0, 0.0, 0.0, //
            0.0, 0.0, 0.0, 1.0, 0.0,
        ])
        .values,
    )
}

fn ten_stage_mixed_chain() -> Vec<LayerFilter> {
    vec![
        // Stage 0: Matrix
        LayerFilter::ColorMatrix(ColorMatrix::brightness(0.08).values),
        // Stage 1: Gamma sRGB -> linear
        LayerFilter::Gamma(GammaDirection::SrgbToLinear),
        // Stage 2: Porter-Duff Mode (SrcOver)
        LayerFilter::Mode {
            color: [0.8, 0.25, 0.15, 0.35],
            blend_mode: BlendMode::SrcOver,
        },
        // Stage 3: Advanced W3C Mode (Multiply)
        LayerFilter::Mode {
            color: [0.9, 0.75, 0.6, 0.8],
            blend_mode: BlendMode::Multiply,
        },
        // Stage 4: Gamma linear -> sRGB
        LayerFilter::Gamma(GammaDirection::LinearToSrgb),
        // Stage 5: Asymmetric Matrix (catches transpose / ordering bugs)
        channel_rotate_matrix(),
        // Stage 6: Advanced W3C Mode (Overlay)
        LayerFilter::Mode {
            color: [0.4, 0.6, 0.85, 0.5],
            blend_mode: BlendMode::Overlay,
        },
        // Stage 7: Advanced W3C Mode (Hue)
        LayerFilter::Mode {
            color: [0.2, 0.8, 0.4, 0.6],
            blend_mode: BlendMode::Hue,
        },
        // Chunk boundary (8 -> 2):
        // Stage 8: Matrix contrast/saturation
        LayerFilter::ColorMatrix(ColorMatrix::saturation(0.75).values),
        // Stage 9: Mode (Screen)
        LayerFilter::Mode {
            color: [0.15, 0.3, 0.45, 0.4],
            blend_mode: BlendMode::Screen,
        },
    ]
}

#[test]
fn fused_color_filter_chains_match_unfused_and_reduce_render_passes() {
    let (device, queue) = crate::tests::support::test_device_and_queue("ColorChain Equivalence");
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );
    let full = ten_stage_mixed_chain();

    // Baseline: 1-stage filter layer (1 content + 1 filter + 1 composite).
    let (_, one_stage_work) = render_chain_rgba8(
        &mut painter,
        &device,
        &queue,
        &full[..1],
        true,
        draw_test_quadrants,
    );

    for &(len, expected_filter_passes) in &[(2usize, 1u64), (4, 1), (8, 1), (10, 2)] {
        let slice = &full[..len];
        let (fused_px, fused_work) = render_chain_rgba8(
            &mut painter,
            &device,
            &queue,
            slice,
            true,
            draw_test_quadrants,
        );
        let (unfused_px, unfused_work) = render_chain_rgba8(
            &mut painter,
            &device,
            &queue,
            slice,
            false,
            draw_test_quadrants,
        );

        assert_rgba8_equivalent(
            &format!("{len}-stage mixed chain"),
            &fused_px,
            &unfused_px,
            1,
        );

        let expected_passes = one_stage_work.render_passes + (expected_filter_passes - 1);
        assert_eq!(
            fused_work.render_passes, expected_passes,
            "{len}-stage chain must emit {expected_filter_passes} fused filter pass(es) \
             (1-stage baseline={one_stage_work:?}, fused={fused_work:?})"
        );
        assert!(
            fused_work.render_passes < unfused_work.render_passes,
            "{len}-stage fused chain ({}) must use fewer render passes than unfused ({})",
            fused_work.render_passes,
            unfused_work.render_passes
        );
    }
}

#[test]
fn fused_chain_handles_transparent_and_non_transparent_preserving_filters() {
    let (device, queue) = crate::tests::support::test_device_and_queue("ColorChain Transparent");
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );

    // Non-transparent-preserving ColorMatrix (adds alpha 0.4 to transparent pixels)
    // followed by Mode::Plus, Gamma, and ColorMatrix: bottom-right transparent
    // quadrant must turn non-transparent identically to unfused execution.
    let mut alpha_lift = ColorMatrix::identity().values;
    alpha_lift[4] = 0.2;
    alpha_lift[9] = 0.35;
    alpha_lift[14] = 0.5;
    alpha_lift[19] = 0.4;

    let chain = [
        LayerFilter::ColorMatrix(alpha_lift),
        LayerFilter::Mode {
            color: [0.3, 0.1, 0.2, 0.25],
            blend_mode: BlendMode::Plus,
        },
        LayerFilter::Gamma(GammaDirection::SrgbToLinear),
        LayerFilter::Mode {
            color: [0.7, 0.4, 0.2, 0.5],
            blend_mode: BlendMode::SrcOver,
        },
        LayerFilter::Gamma(GammaDirection::LinearToSrgb),
    ];

    let (fused_px, _) = render_chain_rgba8(
        &mut painter,
        &device,
        &queue,
        &chain,
        true,
        draw_test_quadrants,
    );
    let (unfused_px, _) = render_chain_rgba8(
        &mut painter,
        &device,
        &queue,
        &chain,
        false,
        draw_test_quadrants,
    );

    assert_rgba8_equivalent(
        "non-transparent-preserving chain",
        &fused_px,
        &unfused_px,
        1,
    );
    // Verify the originally transparent bottom-right pixel became opaque enough
    // that we actually tested the non-transparent-preserving path.
    let br = fused_px[((SIDE - 4) * SIDE + (SIDE - 4)) as usize];
    assert!(
        br[3] > 100,
        "transparent quadrant must gain alpha from alpha_lift + SrcOver, got {br:?}"
    );
}

#[test]
fn fused_chain_matches_unfused_for_all_29_blend_modes() {
    let (device, queue) = crate::tests::support::test_device_and_queue("ColorChain BlendModes");
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );
    let matrix = LayerFilter::ColorMatrix(ColorMatrix::brightness(0.05).values);

    for mode in ALL_BLEND_MODES {
        let chain = [
            matrix,
            LayerFilter::Mode {
                color: [0.85, 0.35, 0.2, 0.6],
                blend_mode: mode,
            },
            LayerFilter::Gamma(GammaDirection::LinearToSrgb),
        ];
        let (fused_px, _) = render_chain_rgba8(
            &mut painter,
            &device,
            &queue,
            &chain,
            true,
            draw_test_quadrants,
        );
        let (unfused_px, _) = render_chain_rgba8(
            &mut painter,
            &device,
            &queue,
            &chain,
            false,
            draw_test_quadrants,
        );
        assert_rgba8_equivalent(
            &format!("fused chain with {mode:?}"),
            &fused_px,
            &unfused_px,
            1,
        );
    }
}

#[test]
fn fused_chain_matches_unfused_on_hdr_rgba16f_out_of_gamut_inputs() {
    let (device, queue) = crate::tests::support::test_device_and_queue("ColorChain HDR");
    let hdr_format = wgpu::TextureFormat::Rgba16Float;
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        hdr_format,
        (SIDE, SIDE),
    );

    // Draw out-of-gamut HDR content (values > 1.0 and < 0.0 via Display P3 and
    // additive Plus over an opaque fill) into the Rgba16Float layer.
    let draw_hdr = |p: &mut FramePainter| {
        let half = f64::from(SIDE / 2);
        p.draw_rect(
            Rect::from_xywh(0.0, 0.0, half, half),
            &Paint::fill(Color::rgba(255, 204, 153, 255)),
        );
        p.draw_rect(
            Rect::from_xywh(0.0, 0.0, half, half),
            &Paint::fill(Color::rgba(178, 128, 204, 255)).with_blend_mode(BlendMode::Plus),
        );
        p.draw_rect(
            Rect::from_xywh(half, 0.0, half, half),
            &Paint::fill(Color::display_p3(1.0, 0.0, 0.0, 0.85)),
        );
        p.draw_rect(
            Rect::from_xywh(0.0, half, half, half),
            &Paint::fill(Color::rgba(60, 140, 220, 128)),
        );
    };

    let render_hdr =
        |p: &mut FramePainter, filters: &[LayerFilter], fused: bool| -> (Vec<[f32; 4]>, GpuWork) {
            let (target, view) = crate::tests::support::create_sampleable_target(
                &device,
                "ColorChain Readback Rgba16F",
                SIDE,
                SIDE,
                hdr_format,
            );
            let mut encoder = FrameEncoder::new(&device, Some("ColorChain HDR Encoder"));
            p.begin_frame().expect("begin_frame");
            if fused {
                let chain: LayerFilterChain = filters.iter().copied().collect();
                p.save_layer_with_filter_chain(Some(full_bounds()), chain);
                draw_hdr(p);
                p.restore_layer();
            } else {
                let barrier = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Src);
                for (i, &filter) in filters.iter().rev().enumerate() {
                    if i > 0 {
                        p.save_layer(Some(full_bounds()), &barrier);
                    }
                    p.save_layer_with_filter(Some(full_bounds()), filter);
                }
                draw_hdr(p);
                for i in 0..filters.len() {
                    p.restore_layer();
                    if i + 1 < filters.len() {
                        p.restore_layer();
                    }
                }
            }
            p.render_to_view_with_load(
                &view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                &mut encoder,
            )
            .expect("render_to_view_with_load");
            let work = encoder.work();
            p.submit_encoder(encoder).expect("submit_encoder");
            p.finish_frame();

            let raw =
                crate::tests::support::readback_texels(&device, &queue, &target, SIDE, SIDE, 8);
            let pixels = raw
                .as_chunks::<8>()
                .0
                .iter()
                .map(|px| {
                    [
                        crate::headless::f16_to_f32(u16::from_le_bytes([px[0], px[1]])),
                        crate::headless::f16_to_f32(u16::from_le_bytes([px[2], px[3]])),
                        crate::headless::f16_to_f32(u16::from_le_bytes([px[4], px[5]])),
                        crate::headless::f16_to_f32(u16::from_le_bytes([px[6], px[7]])),
                    ]
                })
                .collect();
            (pixels, work)
        };

    let full = ten_stage_mixed_chain();
    for &len in &[4usize, 10] {
        let (fused_px, fused_work) = render_hdr(&mut painter, &full[..len], true);
        let (unfused_px, unfused_work) = render_hdr(&mut painter, &full[..len], false);
        for (idx, (a, b)) in fused_px.iter().zip(unfused_px.iter()).enumerate() {
            for ch in 0..4 {
                assert!(
                    a[ch].is_finite() && b[ch].is_finite(),
                    "HDR {len}-stage pixel {idx} ch {ch} non-finite: fused={a:?} unfused={b:?}"
                );
                let delta = (a[ch] - b[ch]).abs();
                assert!(
                    delta <= 1.0 / 255.0,
                    "HDR {len}-stage pixel {idx} ch {ch} delta {delta} > 1/255: \
                     fused={a:?} unfused={b:?}"
                );
            }
        }
        assert!(
            fused_work.render_passes < unfused_work.render_passes,
            "HDR {len}-stage fused chain must use fewer render passes than unfused"
        );
    }
}

#[test]
fn fused_chain_warmup_causes_zero_mid_frame_pipeline_builds() {
    let (device, queue) = crate::tests::support::test_device_and_queue("ColorChain Warmup");
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );
    // Warm up DeferredPipeline::Filters ahead of the frame (ADR-0456 §3).
    let built = painter
        .pipelines_mut()
        .current_mut()
        .build_deferred(&device, DeferredPipeline::Filters);
    assert!(
        built > 0,
        "DeferredPipeline::Filters must build filter pipelines"
    );
    let _ = painter.pipelines_mut().take_pipeline_builds();

    let full = ten_stage_mixed_chain();
    let _ = render_chain_rgba8(
        &mut painter,
        &device,
        &queue,
        &full[..4],
        true,
        draw_test_quadrants,
    );
    let _ = render_chain_rgba8(
        &mut painter,
        &device,
        &queue,
        &full,
        true,
        draw_test_quadrants,
    );

    assert_eq!(
        painter.pipelines_mut().take_pipeline_builds(),
        0,
        "warmed-up multi-stage LayerFilterChain must incur zero mid-frame pipeline builds"
    );
}

fn render_scene_rgba8(
    painter: &mut FramePainter,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &flui_layer::Scene,
) -> (Vec<[u8; 4]>, GpuWork) {
    let (target, view) = crate::tests::support::create_sampleable_target(
        device,
        "ColorChain Scene Readback",
        SIDE,
        SIDE,
        FORMAT,
    );
    let mut encoder = FrameEncoder::new(device, Some("ColorChain Scene Encoder"));
    painter.begin_frame().expect("begin_frame");
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::walk::record_scene(
            scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("record_scene");
    }
    painter
        .render_to_view_with_load(
            &view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            &mut encoder,
        )
        .expect("render_to_view_with_load");
    let work = encoder.work();
    painter.submit_encoder(encoder).expect("submit_encoder");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_pixels(device, queue, &target, SIDE, SIDE);
    (pixels, work)
}

fn quadrant_picture() -> flui_painting::DisplayList {
    let half = f64::from(SIDE / 2);
    let mut canvas = flui_painting::Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, half, half),
        &Paint::fill(Color::rgba(220, 110, 45, 255)),
    );
    canvas.draw_rect(
        Rect::from_xywh(half, 0.0, half, half),
        &Paint::fill(Color::rgba(40, 150, 210, 160)),
    );
    canvas.draw_rect(
        Rect::from_xywh(0.0, half, half, half),
        &Paint::fill(Color::rgba(180, 70, 200, 96)),
    );
    canvas.finish()
}

#[test]
fn production_nested_color_filter_layers_collapse_and_fuse_into_one_pass() {
    use flui_layer::SceneBuilder;
    use flui_painting::paint::ColorFilter;

    let (device, queue) = crate::tests::support::test_device_and_queue("ColorChain Nested Scene");
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );

    let picture = quadrant_picture();
    let brightness = ColorMatrix::brightness(0.08);
    let tint = Color::rgba(204, 64, 38, 90);

    // Baseline: 1 ColorFilterLayer.
    let mut one_builder = SceneBuilder::new();
    one_builder.push_color_filter(ColorFilter::Matrix(brightness));
    one_builder.add_picture(picture.clone());
    one_builder.pop();
    let (_, one_work) = render_scene_rgba8(&mut painter, &device, &queue, &one_builder.build());

    // Production scene: 4 nested ColorFilterLayers (outer-to-inner:
    // LinearToSrgbGamma -> Mode -> SrgbToLinearGamma -> Matrix).
    let mut nested_builder = SceneBuilder::new();
    nested_builder.push_color_filter(ColorFilter::LinearToSrgbGamma);
    nested_builder.push_color_filter(ColorFilter::Mode {
        color: tint,
        blend_mode: BlendMode::SrcOver,
    });
    nested_builder.push_color_filter(ColorFilter::SrgbToLinearGamma);
    nested_builder.push_color_filter(ColorFilter::Matrix(brightness));
    nested_builder.add_picture(picture);
    nested_builder.pop();
    nested_builder.pop();
    nested_builder.pop();
    nested_builder.pop();
    let (nested_px, nested_work) =
        render_scene_rgba8(&mut painter, &device, &queue, &nested_builder.build());

    // Unfused reference in inner-to-outer execution order.
    let reference_filters = [
        LayerFilter::ColorMatrix(brightness.values),
        LayerFilter::Gamma(GammaDirection::SrgbToLinear),
        LayerFilter::Mode {
            color: tint.to_rgba_f32_array(),
            blend_mode: BlendMode::SrcOver,
        },
        LayerFilter::Gamma(GammaDirection::LinearToSrgb),
    ];
    let (unfused_px, _) = render_chain_rgba8(
        &mut painter,
        &device,
        &queue,
        &reference_filters,
        false,
        draw_test_quadrants,
    );

    assert_rgba8_equivalent(
        "production nested ColorFilterLayers",
        &nested_px,
        &unfused_px,
        1,
    );
    assert_eq!(
        nested_work.render_passes, one_work.render_passes,
        "4 nested ColorFilterLayers must collapse and fuse into the same render-pass count as 1 \
         (1-stage={one_work:?}, nested-4={nested_work:?})"
    );
}

#[test]
fn production_composed_color_matrix_image_filter_fuses_into_one_pass() {
    use flui_layer::SceneBuilder;
    use flui_painting::paint::{ColorAdjustment, ImageFilter};

    let (device, queue) = crate::tests::support::test_device_and_queue("ColorChain Compose Scene");
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );

    let picture = quadrant_picture();
    let m0 = ColorMatrix::brightness(0.1);
    let adj = ColorAdjustment::Saturation(0.6);
    let adj_matrix = adj.to_color_matrix();
    let m2 = ColorMatrix::new([
        0.0, 0.9, 0.1, 0.0, 0.02, //
        0.1, 0.0, 0.9, 0.0, 0.01, //
        0.85, 0.15, 0.0, 0.0, 0.0, //
        0.0, 0.0, 0.0, 1.0, 0.0,
    ]);

    // Baseline: 1 ImageFilter::Matrix layer.
    let mut one_builder = SceneBuilder::new();
    one_builder.push_image_filter(ImageFilter::Matrix(m0));
    one_builder.add_picture(picture.clone());
    one_builder.pop();
    let (_, one_work) = render_scene_rgba8(&mut painter, &device, &queue, &one_builder.build());

    // Production scene: ImageFilter::Compose of 3 per-pixel colour matrices.
    let mut compose_builder = SceneBuilder::new();
    compose_builder.push_image_filter(ImageFilter::Compose(vec![
        ImageFilter::Matrix(m0),
        ImageFilter::ColorAdjust(adj),
        ImageFilter::Matrix(m2),
    ]));
    compose_builder.add_picture(picture);
    compose_builder.pop();
    let (compose_px, compose_work) =
        render_scene_rgba8(&mut painter, &device, &queue, &compose_builder.build());

    let reference_filters = [
        LayerFilter::ColorMatrix(m0.values),
        LayerFilter::ColorMatrix(adj_matrix.values),
        LayerFilter::ColorMatrix(m2.values),
    ];
    let (unfused_px, _) = render_chain_rgba8(
        &mut painter,
        &device,
        &queue,
        &reference_filters,
        false,
        draw_test_quadrants,
    );

    assert_rgba8_equivalent(
        "production ImageFilter::Compose of 3 colour matrices",
        &compose_px,
        &unfused_px,
        1,
    );
    assert_eq!(
        compose_work.render_passes, one_work.render_passes,
        "ImageFilter::Compose of 3 colour matrices must fuse into 1 filter pass \
         (1-stage={one_work:?}, compose-3={compose_work:?})"
    );
}
