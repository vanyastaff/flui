//! Surface colour selection and layer compositing, read back from real GPU
//! textures: the SDR pair a surface is configured with, followers resolved
//! across repaint boundaries, shader masks at the root and over external
//! textures, and (on Windows) tessellated clips through optimized FXC.
//!
//! Each case self-skips without an adapter, except the FXC case, which
//! requires a DX12 adapter where it is compiled.

use std::sync::Arc;

use crate::error::Error;
use crate::surface::color::OutputEncoding;

/// A source-over group at `alpha`, isolated so that it keeps its target, or one the painter may
/// draw without it.
fn group(alpha: f64, isolated: bool) -> flui_layer::GroupComposite {
    let composite =
        flui_layer::GroupComposite::new(alpha, flui_painting::paint::BlendMode::SrcOver);
    if isolated {
        composite.isolated()
    } else {
        composite
    }
}

fn surface_caps(
    pairs: &[(wgpu::TextureFormat, wgpu::SurfaceColorSpaces)],
) -> wgpu::SurfaceCapabilities {
    wgpu::SurfaceCapabilities {
        formats: pairs.iter().map(|&(format, _)| format).collect(),
        format_capabilities: pairs
            .iter()
            .map(|&(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces,
            })
            .collect(),
        ..Default::default()
    }
}

fn sdr_surface_selection_rejects_incompatible_pairs() {
    use wgpu::{SurfaceColorSpaces as Spaces, TextureFormat as Format};
    for pairs in [
        vec![],
        vec![(Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR)],
        vec![(Format::Bgra8Unorm, Spaces::EXTENDED_SRGB_LINEAR)],
    ] {
        let error = crate::surface::color::select_sdr(&surface_caps(&pairs))
            .expect_err("unsupported color contract");
        assert!(
            matches!(error, Error::UnsupportedSurfaceColorConfiguration { supported } if supported.len() == pairs.len())
        );
    }
    let caps = surface_caps(&[
        (Format::Bgra8Unorm, Spaces::EXTENDED_SRGB_LINEAR),
        (Format::Rgba8Unorm, Spaces::SRGB),
    ]);
    assert_eq!(
        crate::surface::color::select_sdr(&caps)
            .expect("RGBA alternative")
            .format,
        Format::Rgba8Unorm
    );
}

fn sdr_surface_selection_painter_readback_preserves_swatches_and_blending() {
    use crate::painter::FramePainter;
    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Paint;
    use flui_painting::styling::Color;
    use wgpu::{SurfaceColorSpaces as Spaces, TextureFormat as Format};

    let (device, queue) = crate::tests::support::test_device_and_queue("SDR transfer regression");
    for alternative in [Format::Bgra8Unorm, Format::Rgba8Unorm] {
        let caps = surface_caps(&[
            (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR),
            (alternative, Spaces::SRGB),
        ]);
        let choice = crate::surface::color::select_sdr(&caps).expect("SDR pair");
        let format = choice.format;
        assert_eq!(choice.output, OutputEncoding::Identity);
        let size = 64;
        let (target, view) = crate::tests::support::create_target(
            &device,
            "SDR swatches",
            size,
            size,
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            format,
            (size, size),
        );
        let colors = [
            Color::rgb(18, 18, 18),
            Color::rgb(24, 24, 24),
            Color::rgb(128, 128, 128),
            Color::rgb(229, 57, 53),
            Color::rgb(255, 0, 0),
            Color::rgba(128, 128, 128, 128),
        ];
        for (index, color) in colors.iter().enumerate() {
            painter.draw_rect(
                Rect::from_xywh(f64::from(index as f32 * 10.0), 0.0, 10.0, 64.0),
                &Paint::fill(*color),
            );
        }
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_view_with_load(&view, wgpu::LoadOp::Clear(wgpu::Color::BLACK), &mut encoder)
            .expect("paint swatches");
        queue.submit(encoder.finish());
        let bytes = crate::tests::support::readback_bytes(&device, &queue, &target, size, size);
        for (index, expected) in [
            [18, 18, 18],
            [24, 24, 24],
            [128, 128, 128],
            [229, 57, 53],
            [255, 0, 0],
            [64, 64, 64],
        ]
        .iter()
        .enumerate()
        {
            let offset = (32 * size as usize + index * 10 + 5) * 4;
            let raw = &bytes[offset..offset + 4];
            let rgb = if format == Format::Bgra8Unorm {
                [raw[2], raw[1], raw[0]]
            } else {
                [raw[0], raw[1], raw[2]]
            };
            for channel in 0..3 {
                assert!(
                    (i32::from(rgb[channel]) - expected[channel]).abs() <= 1,
                    "{format:?} swatch {index}: {rgb:?}, expected {expected:?}"
                );
            }
            assert_eq!(raw[3], 255, "opaque black underlay");
        }
    }
}

/// Acquire a real device/queue for the readbacks below.
/// Returns `None` when no GPU adapter is available (CI without a GPU).
fn test_device_and_queue() -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    crate::tests::support::try_test_device_and_queue("Compositing Readback Test Device")
}

/// GPU-copies the texel at `(x, y)` of an RGBA8 texture to the host.
fn readback_rgba_pixel(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    x: u32,
    y: u32,
) -> [u8; 4] {
    // 256-byte-aligned staging buffer (wgpu requirement: bytes_per_row % 256 == 0)
    // For a single texel readback we only need 4 bytes of payload, but the
    // buffer must be at least 256 bytes to satisfy `MAP_READ` alignment.
    let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Readback Staging Buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = crate::device::encoder::FrameEncoder::new(device, Some("Readback Encoder"));
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let copied = queue.submit(encoder.finish());

    crate::device::readback::map_for_read(device, staging_buffer.slice(..), copied).unwrap_or_else(
        |error| panic!("the test readback could not map its staging buffer: {error}"),
    );
    let mapped = staging_buffer
        .slice(..4)
        .get_mapped_range()
        .expect("staging buffer must be mapped: map_for_read answered Ok for this slice");
    [mapped[0], mapped[1], mapped[2], mapped[3]]
}

// =========================================================================
// Tier-2 Follower render-time resolution — GPU-level, end-to-end
// pixel-readback proof.
//
// Render-object-harness-level testing cannot check on-screen positioning
// (explicitly out of harness scope) — these
// tests exercise the REAL layer walk's (`layers::recorder::record_scene`) Follower special case
// (not a hand-rolled stand-in) against a real GPU texture, reading back
// actual rendered pixels.
// =========================================================================

/// Clears `view` to `color`. Mirrors `SwapchainFrame::clear`'s body;
/// duplicated here because these tests build `FramePainter`/`LayerDispatcher`
/// manually rather than through a window slot, so
/// the swapchain frame's clear step isn't reachable.
/// `painter.render` uses `LoadOp::Load`, so every one of these tests must
/// pre-clear its target.
fn clear_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view: &wgpu::TextureView,
    color: wgpu::Color,
) {
    let mut encoder =
        crate::device::encoder::FrameEncoder::new(device, Some("Follower Test Clear Encoder"));
    {
        let _pass = encoder.begin_render_pass(
            "Follower Test Clear Pass",
            &wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
        );
    }
    queue.submit(encoder.finish());
}

/// (a) A `Layer::Follower` linked to a `Layer::Leader` under a DIFFERENT
/// `Layer::Offset` ancestor (the cross-repaint-boundary case that
/// motivated the whole render-time-resolution design) must
/// render its subtree at the LEADER's resolved position, not at its own
/// natural (pre-resolution) tree position.
fn follower_gpu_renders_at_resolved_position_across_repaint_boundaries() {
    use crate::layers::dispatcher::LayerDispatcher;
    use crate::painter::FramePainter;
    use flui_foundation::geometry::{Offset, Rect, Size};
    use flui_layer::{
        FollowerLayer, Layer, LayerLink, LayerTree, LeaderLayer, OffsetLayer, PictureLayer,
    };
    use flui_painting::styling::Color;
    use flui_painting::{Canvas, paint::Paint};

    let Some((device, queue)) = test_device_and_queue() else {
        return; // No GPU — skip gracefully.
    };

    let format = wgpu::TextureFormat::Rgba8Unorm;
    let width = 200u32;
    let height = 200u32;

    let link = LayerLink::new();
    let mut tree = LayerTree::new(Layer::Offset(OffsetLayer::zero()));

    let root_id = tree.root();

    // Leader lives under `branch_a`, offset (60,0) from root.
    let branch_a = tree.push_child(
        root_id,
        Layer::Offset(OffsetLayer::new(Offset::new(60.0, 0.0))),
    );
    let _leader_id = tree.push_child(
        branch_a,
        Layer::Leader(LeaderLayer::with_offset(
            link,
            Size::new(20.0, 20.0),
            Offset::new(5.0, 5.0),
        )),
    );

    // Follower lives under a DIFFERENT boundary, `branch_b`, offset
    // (0,90) from root.
    let branch_b = tree.push_child(
        root_id,
        Layer::Offset(OffsetLayer::new(Offset::new(0.0, 90.0))),
    );
    let follower_id = tree.push_child(
        branch_b,
        Layer::from(FollowerLayer::new(link).with_size(Size::new(10.0, 10.0))),
    );

    // The follower's child: a 10×10 opaque red rect at its own local origin.
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
        &Paint::fill(Color::rgba(255, 0, 0, 255)),
    );
    let _child_id = tree.push_child(follower_id, Layer::from(PictureLayer::new(canvas.finish())));

    let render_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Follower GPU Test Texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let render_view = render_texture.create_view(&wgpu::TextureViewDescriptor::default());
    clear_texture(&device, &queue, &render_view, wgpu::Color::WHITE);

    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (width, height),
    );
    let mut backend = LayerDispatcher::new(&mut painter);

    crate::layers::recorder::record_scene(
        &flui_layer::SceneVersion::from_tree(&tree),
        None,
        crate::record::cache::CachePolicy::Enabled,
        &mut backend,
    )
    .expect("layer tree records");
    drop(backend);

    let mut encoder = crate::device::encoder::FrameEncoder::new(
        &device,
        Some("Follower GPU Test Render Encoder"),
    );
    let render_target = crate::device::RenderTarget::sampleable(&render_view, &render_texture);
    painter
        .render(render_target, &mut encoder)
        .expect("painter.render must succeed on a GPU-enabled host");
    queue.submit(encoder.finish());

    // Resolved leader-relative position: branch_a (60,0) + leader local
    // (5,5) = (65,5). Sample a couple pixels inset to dodge edge AA.
    let resolved_pixel = readback_rgba_pixel(&device, &queue, &render_texture, 67, 7);
    assert!(
        resolved_pixel[0] > 200 && resolved_pixel[1] < 50,
        "follower content must render at the LEADER's resolved position \
         (65,5)-ish; expected opaque red, got {resolved_pixel:?}"
    );

    // The follower's own NATURAL (pre-resolution) tree position: branch_b
    // (0,90) + local (0,0). Must stay untouched white background,
    // proving the content actually MOVED to the leader's position rather
    // than painting at (or in addition to) its natural slot.
    let natural_pixel = readback_rgba_pixel(&device, &queue, &render_texture, 2, 92);
    assert!(
        natural_pixel[1] > 200,
        "follower must NOT render at its own natural (pre-resolution) \
         tree position; expected untouched white background, got {natural_pixel:?}"
    );
}

// =========================================================================
// `Layer::ShaderMask` GPU readback: the layer's shader and blend mode must
// reach the pixels. `recorder::record_scene` records a shader mask itself
// (`FramePainter::begin_shader_mask` and `end_shader_mask`), and
// `LayerDispatcher::enter_layer` opens nothing for it. These tests exercise
// that path against a real GPU texture, reading back actual rendered pixels,
// the same style as the Follower tests above.
// =========================================================================

fn shader_mask_layer_root_gpu_pixel_readback_reflects_mask() {
    use crate::layers::dispatcher::LayerDispatcher;
    use crate::painter::FramePainter;
    use flui_foundation::geometry::Rect;
    use flui_layer::{Layer, LayerTree, PictureLayer, ShaderMaskLayer};
    use flui_painting::{Canvas, paint::Paint, paint::Shader};
    use flui_painting::{paint::BlendMode, styling::Color};

    let Some((device, queue)) = test_device_and_queue() else {
        return; // No GPU — skip gracefully.
    };

    let format = wgpu::TextureFormat::Rgba8Unorm;
    let width = 64u32;
    let height = 64u32;

    let bounds = Rect::from_xywh(0.0, 0.0, 64.0, 64.0);
    let shader = Shader::solid(Color::rgba(10, 20, 30, 128));
    let mut tree = LayerTree::new(Layer::from(ShaderMaskLayer::new(
        shader,
        BlendMode::SrcOver,
        bounds,
    )));
    let mask_id = tree.root();

    let mut canvas = Canvas::new();
    canvas.draw_rect(bounds, &Paint::fill(Color::rgba(255, 0, 0, 255)));
    let _child_id = tree.push_child(mask_id, Layer::from(PictureLayer::new(canvas.finish())));

    let render_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ShaderMask Root GPU Test Texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let render_view = render_texture.create_view(&wgpu::TextureViewDescriptor::default());
    clear_texture(&device, &queue, &render_view, wgpu::Color::WHITE);

    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (width, height),
    );
    let mut backend = LayerDispatcher::new(&mut painter);

    crate::layers::recorder::record_scene(
        &flui_layer::SceneVersion::from_tree(&tree),
        None,
        crate::record::cache::CachePolicy::Enabled,
        &mut backend,
    )
    .expect("layer tree records");
    drop(backend);

    let mut encoder = crate::device::encoder::FrameEncoder::new(
        &device,
        Some("ShaderMask Root GPU Test Render Encoder"),
    );
    let render_target = crate::device::RenderTarget::sampleable(&render_view, &render_texture);
    painter
        .render(render_target, &mut encoder)
        .expect("painter.render must succeed on a GPU-enabled host");
    queue.submit(encoder.finish());

    let pixel = readback_rgba_pixel(&device, &queue, &render_texture, 32, 32);
    // SrcOver combines the coloured shader with the opaque red child;
    // the result is opaque before it reaches the white parent.
    let alpha = 128.0_f64 / 255.0;
    let expected = [
        (10.0 * alpha + 255.0 * (1.0 - alpha)).round() as u8,
        (20.0 * alpha).round() as u8,
        (30.0 * alpha).round() as u8,
        255,
    ];
    assert!(
        pixel.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 2),
        "shader SrcOver child: {pixel:?}, expected {expected:?}"
    );
}

/// Surface selection and compositor readbacks, one row per feature: SDR pair
/// selection (rejections and swatch/blending readback), followers across
/// repaint boundaries, the shader-mask layer root and its external textures,
/// and the optimized FXC clip on Windows.
#[test]
fn surface_selection_and_layer_compositing_read_back_as_specified() {
    #[cfg(target_os = "windows")]
    optimized_fxc_tessellated_clip_readback();
    shader_mask_external_texture_registrations_follow_parent();
    sdr_surface_selection_rejects_incompatible_pairs();
    sdr_surface_selection_painter_readback_preserves_swatches_and_blending();
    follower_gpu_renders_at_resolved_position_across_repaint_boundaries();
    shader_mask_layer_root_gpu_pixel_readback_reflects_mask();
}

/// A Direct3D 12 device whose shaders FXC optimizes, as in an application's release build.
///
/// Shader optimization is independent of the Rust build profile. In particular, `DEBUG`, which
/// wgpu sets for a debug build, would add `D3DCOMPILE_SKIP_OPTIMIZATION` and hide the pipelines
/// only the optimizer refuses.
#[cfg(target_os = "windows")]
fn optimized_fxc_device(label: &str) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        flags: wgpu::InstanceFlags::VALIDATION | wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL,
        backend_options: wgpu::BackendOptions {
            dx12: wgpu::Dx12BackendOptions {
                shader_compiler: wgpu::Dx12Compiler::Fxc,
                ..Default::default()
            },
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(
        &crate::device::adapter::trusted_adapter_options(
            wgpu::PowerPreference::HighPerformance,
            None,
        ),
    ))
    .expect("the optimized FXC contract requires a Direct3D 12 adapter");
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Dx12);
    let capabilities = crate::device::adapter::GpuCapabilities::detect(&adapter);
    let (device, queue) = pollster::block_on(crate::device::adapter::request_flui_device(
        &adapter,
        &capabilities,
        label,
    ))
    .expect("the optimized FXC contract requires a device");
    (Arc::new(device), Arc::new(queue))
}

/// Every pipeline a warm-up builds for a window builds on Direct3D 12 from the shaders an
/// application's release build has. A pipeline FXC refuses there is an invalid one that ends the
/// first frame drawing with it, and a debug build, whose shaders FXC leaves alone, never shows
/// it.
///
/// Red-check: create the pipelines of the key space with three samples and
/// their entries are refused.
/// ```diff windows
/// src/pipelines/variants.rs
/// -                    count: samples.count(),
/// +                    count: 3,
/// ```
#[cfg(target_os = "windows")]
#[test]
fn a_release_build_makes_every_pipeline_on_direct3d_12() {
    use crate::{
        blit::PresentPipeline, device::pipeline_device::PipelineSource,
        pipelines::registered::ProgramTable, replay::pipeline_deferred::DeferredPipeline,
        replay::pipeline_set::PipelineSet,
    };

    const WORKING: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    let (device, _queue) = optimized_fxc_device("optimized FXC pipelines");
    let mut refused = Vec::new();
    let mut attempt = |what: &dyn std::fmt::Debug, build: &mut dyn FnMut()| {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        build();
        for error in [
            pollster::block_on(internal.pop()),
            pollster::block_on(validation.pop()),
        ]
        .into_iter()
        .flatten()
        {
            refused.push(format!("{what:?}: {error}"));
        }
    };
    let source = PipelineSource::default();
    let mut set = PipelineSet::new(source.ahead(&device), WORKING, &ProgramTable::default());
    let unlikely = DeferredPipeline::unlikely(&device, WORKING);
    assert_ne!(unlikely, []);
    for which in DeferredPipeline::LIKELY.into_iter().chain(unlikely) {
        attempt(&which, &mut || set.find(&device, which));
    }
    for which in [
        PresentPipeline::Identity,
        PresentPipeline::Transform,
        PresentPipeline::Overlay,
    ] {
        attempt(&which, &mut || {
            which.find(source.ahead(&device), wgpu::TextureFormat::Bgra8Unorm);
        });
    }
    assert!(
        refused.is_empty(),
        "{} refused:\n{}",
        refused.len(),
        refused.join("\n")
    );
}

#[cfg(target_os = "windows")]
fn optimized_fxc_tessellated_clip_readback() {
    use flui_foundation::geometry::{Point, RSuperellipse, Radius, Rect};
    use flui_layer::{PictureLayer, SceneBuilder};
    use flui_painting::paint::{BlendMode, Clip, ClipOp};
    use flui_painting::{Canvas, paint::Paint, styling::Color};

    let (device, queue) = optimized_fxc_device("optimized FXC clip contract");
    let size = 64;
    let vertices = vec![
        Point::new(4.0, 4.0),
        Point::new(60.0, 4.0),
        Point::new(4.0, 60.0),
    ];
    let blue = [0, 0, 255, 255];
    let red = [255, 0, 0, 255];
    for (name, clip_case, mode, reflected, inside, edge) in [
        ("unclipped", 0, BlendMode::SrcOver, false, red, red),
        ("hard squircle", 1, BlendMode::SrcOver, false, red, red),
        (
            "AA squircle",
            2,
            BlendMode::SrcOver,
            false,
            red,
            [128, 0, 127, 255],
        ),
        (
            "nested mask",
            3,
            BlendMode::SrcOver,
            false,
            red,
            [128, 0, 127, 255],
        ),
        (
            "Src mask",
            3,
            BlendMode::Src,
            false,
            [128, 0, 0, 128],
            [64, 0, 127, 191],
        ),
        (
            "Clear mask",
            3,
            BlendMode::Clear,
            false,
            [0, 0, 0, 0],
            [0, 0, 127, 127],
        ),
        ("reflected", 0, BlendMode::SrcOver, true, red, blue),
        (
            "unclipped after masks",
            0,
            BlendMode::SrcOver,
            false,
            red,
            red,
        ),
    ] {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let mut painter = crate::painter::FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (size, size),
        );
        let (target, view) = crate::tests::support::create_sampleable_target(
            &device,
            "optimized FXC tessellated clip",
            size,
            size,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLUE);
        let mut canvas = Canvas::new();
        if clip_case >= 2 {
            // Off the device grid, so the antialiased clip's edge at 16.5 keeps the half
            // coverage of column 16, where on the grid it fits to a pixel boundary
            // (ADR-0425 §4). The shear moves `y` by a ten-thousandth of `x`: every vertical
            // edge stays in place, as `coverage_blend_readback`'s `off_the_grid` keeps them.
            canvas.skew(0.0, 1e-4);
        }
        if clip_case != 0 {
            let left = if clip_case == 1 { 16.0 } else { 16.5 };
            canvas.clip_rsuperellipse_with(
                RSuperellipse::from_rect_and_radius(
                    Rect::from_xywh(left, 8.0, 32.0, 48.0),
                    Radius::circular(8.0),
                ),
                ClipOp::Intersect,
                if clip_case == 1 {
                    Clip::HardEdge
                } else {
                    Clip::AntiAlias
                },
            );
            if clip_case == 3 {
                canvas.clip_rect_with(
                    Rect::from_xywh(8.0, 0.0, 48.0, 64.0),
                    ClipOp::Intersect,
                    Clip::AntiAlias,
                );
            }
        }
        if reflected {
            canvas.translate(64.0, 0.0);
            canvas.scale(-1.0, 1.0);
        }
        let color = if mode == BlendMode::Src {
            Color::rgba(255, 0, 0, 128)
        } else {
            Color::RED
        };
        // A mesh reaches the Specialized Shape Pipeline directly.
        canvas.draw_vertices(
            flui_painting::VertexMesh::new(
                flui_painting::paint::VertexMode::Triangles,
                vertices.clone(),
                None,
                None,
                vec![0, 1, 2],
            ),
            flui_painting::paint::VertexBlendMode::Modulate,
            &Paint::fill(color).with_blend_mode(mode),
        );
        let mut builder = SceneBuilder::new();
        builder.add(PictureLayer::new(canvas.finish()));
        let scene = builder.build();
        painter.begin_frame().expect("optimized FXC frame opens");
        let _recorded: crate::frame::protocol::RasterCounters =
            crate::frame::protocol::record_frame_content(
                &mut painter,
                &scene,
                None,
                crate::record::cache::CachePolicy::Enabled,
                crate::device::clear::ClearColor::default(),
            )
            .expect("optimized FXC scene records through the window frame path");
        let mut encoder =
            crate::device::encoder::FrameEncoder::new(&device, Some("optimized FXC clip encoder"));
        painter
            .render_to_texture(&target, &mut encoder)
            .expect("optimized FXC scene encodes");
        painter
            .submit_encoder(encoder)
            .expect("optimized FXC scene submits");
        painter.finish_frame();
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        assert!(internal_error.is_none(), "{name}: {internal_error:?}");
        assert!(validation_error.is_none(), "{name}: {validation_error:?}");
        let bytes = crate::tests::support::readback_bytes(&device, &queue, &target, size, size);
        let outside_clip = if clip_case == 0 && !reflected {
            red
        } else {
            blue
        };
        let inside_x = if reflected { 40 } else { 24 };
        for (x, y, expected) in [
            (inside_x, 24, inside),
            (16, 24, edge),
            (15, 24, outside_clip),
            (60, 60, blue),
        ] {
            let offset = ((y * size + x) * 4) as usize;
            let actual = &bytes[offset..offset + 4];
            assert!(
                actual
                    .iter()
                    .zip(expected)
                    .all(|(&a, b)| a.abs_diff(b) <= 1),
                "{name} pixel ({x}, {y}): {actual:?}, expected {expected:?}"
            );
        }
    }
}

fn shader_mask_external_texture_registrations_follow_parent() {
    use flui_foundation::geometry::Rect;
    use flui_layer::{Layer, LayerTree, PictureLayer, Scene, ShaderMaskLayer};
    use flui_painting::paint::{FilterQuality, TextureId};
    use flui_painting::styling::Color;
    use flui_painting::{Canvas, paint::Paint, paint::Shader};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer
        .retained_capture((128, 128))
        .expect("capture target");
    let texture = TextureId::new(73);
    let scene = |extent: f64, source| {
        let mut background = Canvas::new();
        background.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::WHITE),
        );
        let mut tree = LayerTree::new(Layer::from(PictureLayer::new(background.finish())));
        let bounds = Rect::from_xywh(20.0, 20.0, extent, extent);
        let mask = tree.push_child(
            tree.root(),
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::rgba(255, 255, 255, 128)),
                flui_painting::paint::BlendMode::DstIn,
                bounds,
            )),
        );
        let mut canvas = Canvas::new();
        canvas.draw_texture(source, bounds, None, FilterQuality::None, 1.0);
        tree.push_child(mask, Layer::from(PictureLayer::new(canvas.finish())));
        Scene::new(tree)
    };
    // Equal extents reuse the child painter; a new extent rebuilds it.
    // Both must observe replacement on the parent's registry, not stale leases.
    for (extent, color, expected) in [
        (32.0, [255, 0, 0, 255], [255, 127, 127, 255]),
        (32.0, [0, 0, 255, 255], [127, 127, 255, 255]),
        (48.0, [0, 255, 0, 255], [127, 255, 127, 255]),
    ] {
        capture.set_solid_texture(texture, color);
        capture
            .render_unmanaged(&scene(extent, texture))
            .expect("masked external frame");
        let pixels = capture.read_rgba().expect("masked readback");
        let pixel = |x: usize, y: usize| {
            let index = (y * 128 + x) * 4;
            &pixels[index..index + 4]
        };
        for (&actual, expected) in pixel(28, 28).iter().zip(expected) {
            assert!(
                (i32::from(actual) - expected).abs() <= 2,
                "masked external pixel {:?}, expected {expected}",
                pixel(28, 28)
            );
        }
        assert_eq!(pixel(8, 8), &[255, 255, 255, 255], "outside mask unchanged");
    }
    // A missing external ID is a fault of the list that samples it, which
    // is left out of its frame (ADR-0463 §1).
    capture
        .render_unmanaged(&scene(48.0, TextureId::new(74)))
        .expect("a list sampling a missing external ID is left out");
    let left_out = capture.read_rgba().expect("left-out readback");
    let offset = (28 * 128 + 28) * 4;
    assert_eq!(
        &left_out[offset..offset + 4],
        &[255, 255, 255, 255],
        "nothing of the left-out list is drawn"
    );
    capture
        .render_unmanaged(&scene(48.0, texture))
        .expect("mask painter recovers after failed lookup");
    let recovered = capture.read_rgba().expect("recovered masked readback");
    let offset = (28 * 128 + 28) * 4;
    for (&actual, expected) in recovered[offset..offset + 4]
        .iter()
        .zip([127, 255, 127, 255])
    {
        assert!(
            (i32::from(actual) - expected).abs() <= 2,
            "recovered frame must repaint the masked texture"
        );
    }
}

fn assert_rgba_buffers_match(label: &str, actual: &[u8], expected: &[u8], tolerance: u8) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "{label}: buffer length mismatch"
    );
    for (pixel_idx, (a, e)) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0.iter())
        .enumerate()
    {
        let ok = a
            .iter()
            .zip(e.iter())
            .all(|(&ac, &ec)| ac.abs_diff(ec) <= tolerance);
        assert!(
            ok,
            "{label}: pixel #{pixel_idx} mismatch: actual={a:?}, expected={e:?} (tolerance={tolerance})"
        );
    }
}

#[test]
fn content_sized_offscreens_and_clipped_opacity_elision_match_reference_readback() {
    const SUB_EPSILON_BELOW_ONE: f32 = 1.0_f32 - f32::EPSILON / 2.0;

    use crate::painter::FramePainter;
    use flui_foundation::geometry::Rect;
    use flui_layer::{
        ClipRectLayer, ImageFilterLayer, Layer, LayerTree, OffsetLayer, PictureLayer, Scene,
    };
    use flui_painting::{
        Canvas,
        paint::{BlendMode, Clip, FilterLength, ImageFilter, ImageSampling, ImageTransform, Paint},
        styling::Color,
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (device, queue) = crate::tests::support::test_device_and_queue("Layer sizing & elision");
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let side = 128u32;

    let render_painter = |draw: &dyn Fn(&mut FramePainter)| -> (Vec<u8>, usize) {
        let (target, view) = crate::tests::support::create_sampleable_target(
            &device,
            "layer equivalence target",
            side,
            side,
            format,
        );
        crate::tests::support::clear_target(
            &device,
            &queue,
            &view,
            wgpu::Color {
                r: 0.15,
                g: 0.25,
                b: 0.35,
                a: 1.0,
            },
        );
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            format,
            (side, side),
        );
        painter.begin_frame().expect("begin_frame");
        draw(&mut painter);
        let opacity_layers = painter.queued_opacity_layer_count();
        let mut encoder =
            crate::device::encoder::FrameEncoder::new(&device, Some("layer equivalence encoder"));
        painter
            .render(
                crate::device::RenderTarget::sampleable(&view, &target),
                &mut encoder,
            )
            .expect("painter.render");
        queue.submit(encoder.finish());
        let bytes = crate::tests::support::readback_bytes(&device, &queue, &target, side, side);
        (bytes, opacity_layers)
    };

    let draw_backdrop = |painter: &mut FramePainter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::rgba(36, 58, 92, 255)),
        );
        painter.draw_rect(
            Rect::from_xywh(8.0, 8.0, 112.0, 52.0),
            &Paint::fill(Color::rgba(210, 170, 60, 255)),
        );
    };

    // 1. Content-sized 24x24 fading overlapping icon matches a forced full-viewport
    // offscreen reference pixel-for-pixel, while BlendMode::Src replaces its whole
    // clipped region.
    let (icon_actual, icon_layers) = render_painter(&|painter| {
        draw_backdrop(painter);
        painter.save_layer(None, &Paint::fill(Color::WHITE).with_opacity(0.5));
        painter.draw_rect(
            Rect::from_xywh(32.0, 40.0, 16.0, 16.0),
            &Paint::fill(Color::rgba(240, 40, 60, 255)),
        );
        painter.draw_rect(
            Rect::from_xywh(40.0, 48.0, 16.0, 16.0),
            &Paint::fill(Color::rgba(40, 200, 240, 255)),
        );
        painter.restore_layer();
    });
    assert_eq!(icon_layers, 1);

    let (icon_reference, ref_layers) = render_painter(&|painter| {
        draw_backdrop(painter);
        painter.save_layer(None, &Paint::fill(Color::WHITE).with_opacity(0.5));
        // Transparent full-viewport anchor forces the reference offscreen to 128x128
        // without altering any pixel value.
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::TRANSPARENT),
        );
        painter.draw_rect(
            Rect::from_xywh(32.0, 40.0, 16.0, 16.0),
            &Paint::fill(Color::rgba(240, 40, 60, 255)),
        );
        painter.draw_rect(
            Rect::from_xywh(40.0, 48.0, 16.0, 16.0),
            &Paint::fill(Color::rgba(40, 200, 240, 255)),
        );
        painter.restore_layer();
    });
    assert_eq!(ref_layers, 1);
    assert_rgba_buffers_match(
        "24px fading icon vs full-region offscreen",
        &icon_actual,
        &icon_reference,
        1,
    );

    let (src_actual, src_layers) = render_painter(&|painter| {
        draw_backdrop(painter);
        painter.save();
        painter.clip_rect(Rect::from_xywh(20.0, 20.0, 64.0, 64.0), Clip::HardEdge);
        painter.save_layer(
            None,
            &Paint::fill(Color::WHITE)
                .with_opacity(0.5)
                .with_blend_mode(BlendMode::Src),
        );
        painter.draw_rect(
            Rect::from_xywh(32.0, 32.0, 24.0, 24.0),
            &Paint::fill(Color::rgba(200, 40, 40, 255)),
        );
        painter.restore_layer();
        painter.restore();
    });
    assert_eq!(src_layers, 1);
    // Inside clip (24, 24) outside the 24x24 icon must be cleared to transparent,
    // while outside clip (10, 10) keeps the yellow stripe backdrop.
    let cleared_offset = ((24 * side + 24) * 4) as usize;
    assert_eq!(
        &src_actual[cleared_offset..cleared_offset + 4],
        &[0, 0, 0, 0]
    );
    let outside_offset = ((10 * side + 10) * 4) as usize;
    assert_eq!(
        &src_actual[outside_offset..outside_offset + 4],
        &[210, 170, 60, 255]
    );

    // 2. Opacity over 3 disjoint rects under a scroll clip allocates 0 offscreens
    // and matches an un-elided forced-offscreen reference pixel-for-pixel.
    let draw_three_rects = |painter: &mut FramePainter| {
        for (idx, color) in [
            Color::rgba(230, 50, 50, 255),
            Color::rgba(50, 200, 90, 255),
            Color::rgba(60, 110, 240, 255),
        ]
        .into_iter()
        .enumerate()
        {
            painter.draw_rect(
                Rect::from_xywh(24.0, 24.0 + (idx as f64) * 28.0, 72.0, 20.0),
                &Paint::fill(color),
            );
        }
    };
    for clip_behavior in [Clip::HardEdge, Clip::AntiAlias] {
        let (elided_bytes, elided_layers) = render_painter(&|painter| {
            draw_backdrop(painter);
            painter.save();
            painter.clip_rect(Rect::from_xywh(16.0, 16.0, 96.0, 96.0), clip_behavior);
            painter.save_layer(None, &Paint::fill(Color::WHITE).with_opacity(0.5));
            draw_three_rects(painter);
            painter.restore_layer();
            painter.restore();
        });
        assert_eq!(
            elided_layers, 0,
            "3 disjoint rects under {clip_behavior:?} scroll clip must allocate 0 offscreens"
        );

        let (unelided_bytes, unelided_layers) = render_painter(&|painter| {
            draw_backdrop(painter);
            painter.save();
            painter.clip_rect(Rect::from_xywh(16.0, 16.0, 96.0, 96.0), clip_behavior);
            painter.save_group(None, group(0.5, true));
            draw_three_rects(painter);
            painter.restore_layer();
            painter.restore();
        });
        assert_eq!(unelided_layers, 1);
        assert_rgba_buffers_match(
            "3 disjoint rects under scroll clip elided vs un-elided offscreen",
            &elided_bytes,
            &unelided_bytes,
            1,
        );
    }

    // 3. Alpha 0 under clip in SrcOver (0 offscreens, backdrop unchanged) vs Src
    // (clears clipped region), and `1.0 - f32::EPSILON / 2.0` (1 offscreen, matches
    // forced-offscreen reference).
    let (backdrop_only, _) = render_painter(&draw_backdrop);
    let (zero_src_over, zero_layers) = render_painter(&|painter| {
        draw_backdrop(painter);
        painter.save();
        painter.clip_rect(Rect::from_xywh(16.0, 16.0, 80.0, 80.0), Clip::HardEdge);
        painter.save_layer(None, &Paint::fill(Color::WHITE).with_opacity(0.0));
        painter.draw_rect(
            Rect::from_xywh(20.0, 20.0, 50.0, 50.0),
            &Paint::fill(Color::RED),
        );
        painter.draw_rect(
            Rect::from_xywh(35.0, 35.0, 50.0, 50.0),
            &Paint::fill(Color::GREEN),
        );
        painter.restore_layer();
        painter.restore();
    });
    assert_eq!(zero_layers, 0);
    assert_rgba_buffers_match(
        "alpha 0 SrcOver under clip",
        &zero_src_over,
        &backdrop_only,
        0,
    );

    let (zero_src, zero_src_layers) = render_painter(&|painter| {
        draw_backdrop(painter);
        painter.save();
        painter.clip_rect(Rect::from_xywh(16.0, 16.0, 48.0, 48.0), Clip::HardEdge);
        painter.save_layer(
            None,
            &Paint::fill(Color::WHITE)
                .with_opacity(0.0)
                .with_blend_mode(BlendMode::Src),
        );
        painter.draw_rect(
            Rect::from_xywh(24.0, 24.0, 20.0, 20.0),
            &Paint::fill(Color::RED),
        );
        painter.restore_layer();
        painter.restore();
    });
    assert_eq!(zero_src_layers, 1);
    let inside_zero_src = ((32 * side + 32) * 4) as usize;
    assert_eq!(
        &zero_src[inside_zero_src..inside_zero_src + 4],
        &[0, 0, 0, 0]
    );
    assert_eq!(
        &zero_src[outside_offset..outside_offset + 4],
        &[210, 170, 60, 255]
    );

    let draw_sub_epsilon = |painter: &mut FramePainter, force: bool| {
        draw_backdrop(painter);
        painter.save_group(None, group(f64::from(SUB_EPSILON_BELOW_ONE), force));
        painter.draw_rect(
            Rect::from_xywh(24.0, 24.0, 40.0, 40.0),
            &Paint::fill(Color::rgba(255, 0, 0, 255)),
        );
        painter.draw_rect(
            Rect::from_xywh(40.0, 40.0, 40.0, 40.0),
            &Paint::fill(Color::rgba(0, 220, 80, 255)),
        );
        painter.restore_layer();
    };
    let (near_one_actual, near_one_layers) = render_painter(&|p| draw_sub_epsilon(p, false));
    let (near_one_ref, _) = render_painter(&|p| draw_sub_epsilon(p, true));
    assert_eq!(near_one_layers, 1);
    assert_rgba_buffers_match(
        "alpha 1.0 - f32::EPSILON / 2.0 layer readback",
        &near_one_actual,
        &near_one_ref,
        0,
    );

    // 4. Blur and composed Transform+Blur over a small widget in a RetainedPartial
    // partial frame match a full-frame render pixel-for-pixel.
    let translate =
        ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, 6.0, -4.0).expect("finite translation");
    for (label, filter) in [
        ("partial blur", ImageFilter::blur(FilterLength::new(3.0))),
        (
            "partial composed transform+blur",
            ImageFilter::Compose(vec![
                ImageFilter::Transform {
                    transform: translate,
                    sampling: ImageSampling::Linear,
                },
                ImageFilter::blur(FilterLength::new(3.0)),
            ]),
        ),
    ] {
        let build_filtered_scene = |widget_color: Color| {
            let mut bg = Canvas::new();
            bg.draw_rect(
                Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
                &Paint::fill(Color::rgba(28, 36, 52, 255)),
            );
            let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
            tree.push_child(tree.root(), Layer::from(PictureLayer::new(bg.finish())));
            let clip_id = tree.push_child(
                tree.root(),
                Layer::from(ClipRectLayer::new(
                    Rect::from_xywh(16.0, 16.0, 96.0, 96.0),
                    Clip::HardEdge,
                )),
            );
            let filter_id =
                tree.push_child(clip_id, Layer::from(ImageFilterLayer::new(filter.clone())));
            let mut fg = Canvas::new();
            fg.draw_rect(
                Rect::from_xywh(48.0, 52.0, 16.0, 16.0),
                &Paint::fill(widget_color),
            );
            tree.push_child(filter_id, Layer::from(PictureLayer::new(fg.finish())));
            Scene::new(tree)
        };

        let initial_scene = build_filtered_scene(Color::rgba(80, 80, 80, 255));
        let mut partial_capture = renderer
            .retained_capture((side, side))
            .expect("partial retained capture");
        partial_capture.mark_full_repaint();
        partial_capture
            .render_scene(&initial_scene)
            .expect("initial direct full frame");
        partial_capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        partial_capture
            .render_scene(&initial_scene)
            .expect("warm retained target");
        let updated_scene = build_filtered_scene(Color::rgba(240, 90, 40, 255));
        // Dirty rect covers the widget and its transformed blur halo, exercising
        // preimage sizing on a partial frame smaller than the 128x128 viewport.
        partial_capture.mark_dirty(Rect::from_xywh(36.0, 36.0, 48.0, 48.0));
        partial_capture
            .render_scene(&updated_scene)
            .expect("partial frame with preimage-sized filter");
        assert!(
            matches!(
                partial_capture.last_plan(),
                Some(crate::frame::damage::FramePlan::RetainedPartial(_))
            ),
            "{label} must execute through RetainedPartial"
        );
        let partial_rgba = partial_capture.read_rgba().expect("partial readback");

        let mut full_capture = renderer
            .retained_capture((side, side))
            .expect("full retained capture");
        full_capture.mark_full_repaint();
        full_capture
            .render_scene(&updated_scene)
            .expect("reference full frame");
        let full_rgba = full_capture.read_rgba().expect("full readback");

        assert_rgba_buffers_match(label, &partial_rgba, &full_rgba, 1);
    }
}

#[test]
fn scaled_tiled_blurs_keep_unpadded_geometric_domain_without_transparent_gutter() {
    use flui_foundation::geometry::{Offset, Rect};
    use flui_layer::{ImageFilterLayer, Layer, LayerTree, OffsetLayer, PictureLayer, Scene};
    use flui_painting::{
        Canvas,
        paint::{FilterLength, ImageFilter, Paint, Shader, TileMode},
        styling::Color,
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let side = 128u32;

    // 1. `scale(2.0, 2.0)` over `Rect(10, 10, 20, 20)` (`[20..60, 20..60]` device px)
    // inside `Blur(4.0, Clamp)` must clamp to the unpadded `[20..60]` ink domain
    // rather than an AA-padded `[19..61]` transparent fringe, for both solid and
    // gradient fills.
    for use_gradient in [false, true] {
        let mut bg = Canvas::new();
        bg.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::WHITE),
        );
        let mut fg = Canvas::new();
        fg.scale(2.0, 2.0);
        let paint = if use_gradient {
            Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
                Offset::new(10.0, 10.0),
                Offset::new(30.0, 10.0),
                crate::tests::support::straight_srgb([
                    Color::rgba(240, 20, 20, 255),
                    Color::rgba(20, 40, 240, 255),
                ]),
                TileMode::Clamp,
            ))
        } else {
            Paint::fill(Color::rgba(240, 20, 20, 255))
        };
        fg.draw_rect(Rect::from_xywh(10.0, 10.0, 20.0, 20.0), &paint);

        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        tree.push_child(tree.root(), Layer::from(PictureLayer::new(bg.finish())));
        let blur = tree.push_child(
            tree.root(),
            Layer::from(ImageFilterLayer::new(ImageFilter::blur_with_tile_mode(
                FilterLength::new(4.0),
                FilterLength::new(4.0),
                TileMode::Clamp,
            ))),
        );
        tree.push_child(blur, Layer::from(PictureLayer::new(fg.finish())));
        let bytes = renderer
            .render_scene(&Scene::new(tree), (side, side))
            .expect("render scaled Clamp blur");

        let px = |x: u32, y: u32| -> [u8; 4] {
            let off = ((y * side + x) * 4) as usize;
            [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]
        };
        // Left of `[20..60]` clamps to the left edge (opaque red ~240, 20, 20).
        let left_flood = px(4, 40);
        assert!(
            left_flood[0] >= 225 && left_flood[1] <= 35 && left_flood[2] <= 35,
            "scaled Clamp blur (gradient={use_gradient}) left flood bled white gutter: {left_flood:?}"
        );
        // Right of `[20..60]` clamps to the right edge (red for solid, blue for gradient).
        let right_flood = px(96, 40);
        if use_gradient {
            assert!(
                right_flood[2] >= 225 && right_flood[0] <= 35 && right_flood[1] <= 55,
                "scaled gradient Clamp blur right flood bled white gutter: {right_flood:?}"
            );
        } else {
            assert!(
                right_flood[0] >= 225 && right_flood[1] <= 35 && right_flood[2] <= 35,
                "scaled solid Clamp blur right flood bled white gutter: {right_flood:?}"
            );
        }
    }

    // 2. `scale(2.0, 2.0)` over `Rect(10, 10, 20, 20)` inside `Blur(4.0, Repeat)`:
    // solid fill tiles uniformly without transparent period seams, and a two-half
    // 20x20 local pattern repeats at an exact 40-device-px period.
    let mut solid_fg = Canvas::new();
    solid_fg.scale(2.0, 2.0);
    solid_fg.draw_rect(
        Rect::from_xywh(10.0, 10.0, 20.0, 20.0),
        &Paint::fill(Color::rgba(220, 30, 50, 255)),
    );
    let mut solid_tree = LayerTree::new(Layer::from(ImageFilterLayer::new(
        ImageFilter::blur_with_tile_mode(
            FilterLength::new(4.0),
            FilterLength::new(4.0),
            TileMode::Repeat,
        ),
    )));
    solid_tree.push_child(
        solid_tree.root(),
        Layer::from(PictureLayer::new(solid_fg.finish())),
    );
    let repeat_solid = renderer
        .render_layer_tree(&solid_tree, (side, side))
        .expect("render scaled solid Repeat blur");
    for (x, y) in [(0, 40), (20, 40), (40, 40), (60, 40), (100, 100)] {
        let off = ((y * side + x) * 4) as usize;
        let got = &repeat_solid[off..off + 4];
        assert!(
            got[0].abs_diff(220) <= 3
                && got[1].abs_diff(30) <= 3
                && got[2].abs_diff(50) <= 3
                && got[3] >= 253,
            "scaled solid Repeat blur at ({x}, {y}) dropped alpha at period seam: {got:?}"
        );
    }

    let mut striped = Canvas::new();
    striped.scale(2.0, 2.0);
    striped.draw_rect(
        Rect::from_xywh(10.0, 10.0, 10.0, 20.0),
        &Paint::fill(Color::rgba(255, 0, 0, 255)),
    );
    striped.draw_rect(
        Rect::from_xywh(20.0, 10.0, 10.0, 20.0),
        &Paint::fill(Color::rgba(0, 0, 255, 255)),
    );
    let mut striped_tree = LayerTree::new(Layer::from(ImageFilterLayer::new(
        ImageFilter::blur_with_tile_mode(
            FilterLength::new(2.0),
            FilterLength::new(2.0),
            TileMode::Repeat,
        ),
    )));
    striped_tree.push_child(
        striped_tree.root(),
        Layer::from(PictureLayer::new(striped.finish())),
    );
    let repeat_striped = renderer
        .render_layer_tree(&striped_tree, (side, side))
        .expect("render scaled striped Repeat blur");
    // Device period is `[20..60]` (40 px): red centers at x = 30, 70, 110;
    // blue centers at x = 10, 50, 90.
    for x in [30_u32, 70, 110] {
        let off = ((40 * side + x) * 4) as usize;
        let got = &repeat_striped[off..off + 4];
        assert!(
            got[0] > 235 && got[2] < 20 && got[3] >= 253,
            "40-px Repeat red stripe drifted at x={x}: {got:?}"
        );
    }
    for x in [10_u32, 50, 90] {
        let off = ((40 * side + x) * 4) as usize;
        let got = &repeat_striped[off..off + 4];
        assert!(
            got[2] > 235 && got[0] < 20 && got[3] >= 253,
            "40-px Repeat blue stripe drifted at x={x}: {got:?}"
        );
    }
}

#[test]
fn tiled_blurs_inside_clipped_opacity_retain_disjoint_source_domain() {
    use flui_foundation::geometry::Rect;
    use flui_layer::{
        ClipRectLayer, ImageFilterLayer, Layer, LayerTree, OffsetLayer, OpacityLayer, PictureLayer,
        Scene,
    };
    use flui_painting::{
        Canvas,
        paint::{Clip, FilterLength, ImageFilter, Paint, TileMode},
        styling::Color,
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let side = 128u32;
    let clip_rect = Rect::from_xywh(60.0, 60.0, 40.0, 40.0);

    for filter in [
        ImageFilter::blur_with_tile_mode(
            FilterLength::new(4.0),
            FilterLength::new(4.0),
            TileMode::Clamp,
        ),
        ImageFilter::blur_with_tile_mode(
            FilterLength::new(4.0),
            FilterLength::new(4.0),
            TileMode::Repeat,
        ),
        ImageFilter::blur_with_tile_mode(
            FilterLength::new(4.0),
            FilterLength::new(4.0),
            TileMode::Mirror,
        ),
        ImageFilter::Compose(vec![
            ImageFilter::dilate(FilterLength::new(2.0)),
            ImageFilter::blur_with_tile_mode(
                FilterLength::new(4.0),
                FilterLength::new(4.0),
                TileMode::Clamp,
            ),
        ]),
    ] {
        let mut bg = Canvas::new();
        bg.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::WHITE),
        );
        let mut src = Canvas::new();
        src.draw_rect(
            Rect::from_xywh(10.0, 10.0, 20.0, 20.0),
            &Paint::fill(Color::rgba(255, 0, 0, 255)),
        );

        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        tree.push_child(tree.root(), Layer::from(PictureLayer::new(bg.finish())));
        let clip = tree.push_child(
            tree.root(),
            Layer::from(ClipRectLayer::new(clip_rect, Clip::HardEdge)),
        );
        let opacity = tree.push_child(clip, Layer::from(OpacityLayer::new(0.8)));
        let img = tree.push_child(opacity, Layer::from(ImageFilterLayer::new(filter.clone())));
        tree.push_child(img, Layer::from(PictureLayer::new(src.finish())));

        let bytes = renderer
            .render_scene(&Scene::new(tree), (side, side))
            .expect("render clipped disjoint tiled blur");
        // Opaque red at 0.8 SrcOver white -> (255, 51, 51, 255) inside [60..100, 60..100].
        let inside_off = ((80 * side + 80) * 4) as usize;
        let inside = &bytes[inside_off..inside_off + 4];
        assert!(
            inside[0] >= 252
                && inside[1].abs_diff(51) <= 4
                && inside[2].abs_diff(51) <= 4
                && inside[3] == 255,
            "{filter:?} inside ClipRect([60,60,40,40]) -> Opacity(0.8) dropped disjoint source: {inside:?}"
        );
        let outside_off = ((20 * side + 20) * 4) as usize;
        assert_eq!(
            &bytes[outside_off..outside_off + 4],
            &[255, 255, 255, 255],
            "{filter:?} leaked outside ClipRect([60,60,40,40])"
        );
    }

    // Also pin narrow clip `[80, 80, 24, 24]` (where `104 - 10 = 94 > 2 * 48`) with
    // a two-color source `[10..20]` red + `[20..30]` blue under `Repeat` vs `Mirror`
    // against an unclipped reference inside `[80..104, 80..104]`.
    let narrow_clip = Rect::from_xywh(80.0, 80.0, 24.0, 24.0);
    for mode in [TileMode::Repeat, TileMode::Mirror] {
        let make_striped_scene = |clipped: bool| {
            let mut bg = Canvas::new();
            bg.draw_rect(
                Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
                &Paint::fill(Color::WHITE),
            );
            let mut src = Canvas::new();
            src.draw_rect(
                Rect::from_xywh(10.0, 10.0, 10.0, 20.0),
                &Paint::fill(Color::rgba(255, 0, 0, 255)),
            );
            src.draw_rect(
                Rect::from_xywh(20.0, 10.0, 10.0, 20.0),
                &Paint::fill(Color::rgba(0, 0, 255, 255)),
            );
            let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
            tree.push_child(tree.root(), Layer::from(PictureLayer::new(bg.finish())));
            let parent = if clipped {
                tree.push_child(
                    tree.root(),
                    Layer::from(ClipRectLayer::new(narrow_clip, Clip::HardEdge)),
                )
            } else {
                tree.root()
            };
            let opacity = tree.push_child(parent, Layer::from(OpacityLayer::new(0.8)));
            let img = tree.push_child(
                opacity,
                Layer::from(ImageFilterLayer::new(ImageFilter::blur_with_tile_mode(
                    FilterLength::new(1.5),
                    FilterLength::new(1.5),
                    mode,
                ))),
            );
            tree.push_child(img, Layer::from(PictureLayer::new(src.finish())));
            Scene::new(tree)
        };
        let clipped_bytes = renderer
            .render_scene(&make_striped_scene(true), (side, side))
            .expect("clipped striped periodic blur");
        let unclipped_bytes = renderer
            .render_scene(&make_striped_scene(false), (side, side))
            .expect("unclipped striped periodic blur");
        for y in 80..104_u32 {
            for x in 80..104_u32 {
                let off = ((y * side + x) * 4) as usize;
                let got = &clipped_bytes[off..off + 4];
                let exp = &unclipped_bytes[off..off + 4];
                assert!(
                    got.iter().zip(exp).all(|(&a, &e)| a.abs_diff(e) <= 2),
                    "{mode:?} mismatch at ({x}, {y}) inside narrow clip: got={got:?}, expected={exp:?}"
                );
            }
        }
    }
}

#[test]
fn rotated_subpixel_and_sheared_rects_under_clip_are_cut_as_their_group_and_keep_full_fringe() {
    use crate::painter::FramePainter;
    use flui_foundation::geometry::{Matrix4, Offset, Rect};
    use flui_painting::{
        paint::{Clip, Paint},
        styling::Color,
    };

    let (device, queue) = crate::tests::support::test_device_and_queue("SDF fringe & clip elision");
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let side = 128u32;

    let run = |draw: &dyn Fn(&mut FramePainter)| -> (Vec<u8>, usize) {
        let (target, view) = crate::tests::support::create_sampleable_target(
            &device,
            "sdf fringe target",
            side,
            side,
            format,
        );
        crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::WHITE);
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            format,
            (side, side),
        );
        painter.begin_frame().expect("begin_frame");
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::WHITE),
        );
        draw(&mut painter);
        let layers = painter.queued_opacity_layer_count();
        let mut encoder =
            crate::device::encoder::FrameEncoder::new(&device, Some("sdf fringe encoder"));
        painter
            .render(
                crate::device::RenderTarget::sampleable(&view, &target),
                &mut encoder,
            )
            .expect("painter.render");
        queue.submit(encoder.finish());
        let bytes = crate::tests::support::readback_bytes(&device, &queue, &target, side, side);
        (bytes, layers)
    };

    // 1. Rotated subpixel-thin rect under `scale(1.5, 1.5)` and fractional
    // `ClipRect(13.9, 14.0, 60.0, 60.0, HardEdge)` (device `left = 20.85`,
    // `axis_aligned_interior.left = 21.0`, scissor `x >= 21`).
    // Unexpanded `raw_aabb.left ~ 21.1 >= 21.0`, yet `subpixelShape` widens the
    // thin axis to 1 device px + AA feather reaching column `x = 20`, which the scissor cuts.
    let draw_rotated_subpixel = |painter: &mut FramePainter, force: bool| {
        painter.save();
        painter.scale(1.5, 1.5);
        painter.clip_rect(Rect::from_xywh(13.9, 14.0, 60.0, 60.0), Clip::HardEdge);
        painter.save_group(None, group(0.6, force));
        painter.translate(Offset::new(18.85, 28.0));
        painter.rotate(std::f32::consts::FRAC_PI_4);
        painter.draw_rect(
            Rect::from_xywh(-0.06, -6.66, 0.13, 13.33),
            &Paint::fill(Color::rgba(220, 0, 0, 255)),
        );
        painter.restore_layer();
        painter.restore();
    };
    let (rot_actual, rot_layers) = run(&|p| draw_rotated_subpixel(p, false));
    let (rot_ref, _) = run(&|p| draw_rotated_subpixel(p, true));
    assert_eq!(
        rot_layers, 0,
        "the scissor of a hard clip cuts a rotated subpixel rect without its OpacityLayer"
    );
    // A level apart at most: the group's target rounds what it holds to eight bits.
    assert_rgba_buffers_match(
        "rotated subpixel rect under fractional clip",
        &rot_actual,
        &rot_ref,
        1,
    );
    for y in 20..80_u32 {
        let off = ((y * side + 20) * 4) as usize;
        assert_eq!(
            &rot_actual[off..off + 4],
            &[255, 255, 255, 255],
            "rotated subpixel rect leaked outside hard clip at (20, {y})"
        );
    }

    // 2. Non-conformal sheared rects (`M = [[1, 2], [0, 1]]` and strong shear
    // `M = [[1, 1], [0, 0.05]]`) whose unexpanded `raw_aabb.left >= 21.0` still
    // reach `x = 20`: elided under `ClipRect`, the scissor cuts them there as it cuts their layer,
    // and content-sized offscreens keep their full corner fringe.
    let mut shear_matrix = Matrix4::IDENTITY;
    shear_matrix.m[4] = 2.0; // column 1 x = 2.0 -> x' = x + 2*y, y' = y
    let draw_sheared_clipped = |painter: &mut FramePainter, grouped: bool| {
        painter.save();
        painter.clip_rect(Rect::from_xywh(20.9, 20.0, 80.0, 80.0), Clip::HardEdge);
        if grouped {
            painter.save_group(None, group(0.6, false));
        }
        painter.transform(&shear_matrix);
        // At y in [20, 40], x_local = -19 -> x_device = -19 + 2*20 = 21.0 >= cb_left (21.0).
        painter.draw_rect(
            Rect::from_xywh(-19.0, 20.0, 24.0, 20.0),
            &Paint::fill(Color::rgba(0, 60, 230, if grouped { 255 } else { 153 })),
        );
        if grouped {
            painter.restore_layer();
        }
        painter.restore();
    };
    let (shear_actual, shear_layers) = run(&|p| draw_sheared_clipped(p, true));
    // The same rect drawn translucent with no group.
    let (shear_ref, _) = run(&|p| draw_sheared_clipped(p, false));
    assert_eq!(
        shear_layers, 0,
        "the scissor of a hard clip cuts a sheared rect without its OpacityLayer"
    );
    assert_rgba_buffers_match("sheared rect under hard clip", &shear_actual, &shear_ref, 1);
    for y in 20..50_u32 {
        let off = ((y * side + 20) * 4) as usize;
        assert_eq!(
            &shear_actual[off..off + 4],
            &[255, 255, 255, 255],
            "sheared rect leaked outside hard clip at (20, {y})"
        );
    }

    // Content-sized unclipped offscreen over strong shear `M = [[1, 1], [0, 0.05]]`
    // (corner quad fringe ~2.998 px > 1.0 px) must match a full-viewport offscreen.
    let mut strong_shear = Matrix4::IDENTITY;
    strong_shear.m[4] = 1.0;
    strong_shear.m[5] = 0.05;
    let draw_strong_shear_unclipped = |painter: &mut FramePainter, full_viewport: bool| {
        painter.save_layer(None, &Paint::fill(Color::WHITE).with_opacity(0.6));
        if full_viewport {
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
                &Paint::fill(Color::TRANSPARENT),
            );
        }
        painter.save();
        painter.translate(Offset::new(40.0, 50.0));
        painter.transform(&strong_shear);
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 20.0, 40.0),
            &Paint::fill(Color::rgba(200, 20, 140, 255)),
        );
        painter.draw_rect(
            Rect::from_xywh(6.0, 10.0, 20.0, 40.0),
            &Paint::fill(Color::rgba(20, 160, 200, 255)),
        );
        painter.restore();
        painter.restore_layer();
    };
    let (strong_actual, strong_layers) = run(&|p| draw_strong_shear_unclipped(p, false));
    let (strong_ref, _) = run(&|p| draw_strong_shear_unclipped(p, true));
    assert_eq!(strong_layers, 1);
    assert_rgba_buffers_match(
        "content-sized strong shear offscreen vs full-viewport offscreen",
        &strong_actual,
        &strong_ref,
        1,
    );
}
