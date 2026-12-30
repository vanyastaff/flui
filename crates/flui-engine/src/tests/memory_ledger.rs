//! The memory ledger read through `HeadlessRenderer` (ADR-0461): what a
//! pressure level leaves, an image charged at its own bytes, and the budget
//! held inside a frame.

use std::sync::Arc;

use flui_foundation::MemoryHolderKind;
use flui_foundation::geometry::{Point, Rect};
use flui_foundation::memory::MemoryPressureLevel;
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{
        BlurStyle, ColorMatrix, FilterAmount, FragmentProgram, Image, ImagePixels, ImageShader,
        ImageSlot, MaskFilter, Paint, Path, Shader, TileMode,
    },
    scene3d::{Card3d, CardScene3d},
    styling::Color,
};

use crate::{
    device::pipeline_device::PipelineSource,
    pipelines::registered::ProgramTable,
    record::command_ir::{GammaDirection, LayerFilter},
    tests::support::renderer_or_skip,
};

/// A frame of shapes, text and a standalone image.
fn busy_scene() -> flui_layer::Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::RED),
    );
    let image = Image::from_rgba8(300, 300, vec![90; 300 * 300 * 4]);
    canvas.draw_image(image, Rect::from_xywh(16.0, 0.0, 32.0, 32.0), None);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// After `Critical` the cache and transient classes are empty, which only
/// the ledger shows: the next frame's report is taken after that frame
/// filled them again.
///
/// Red-check: leave the cache class out of `FramePainter::reclaim` at
/// `Critical` and the ledger still holds the image.
/// ```diff
/// src/painter/memory.rs
/// -                let _ = evict_class(ledger, holders, MemoryClass::Cache);
/// ```
#[test]
fn critical_is_read_from_the_ledger_not_from_the_next_frames_counters() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let scene = busy_scene();
    renderer.render_scene(&scene, (64, 32)).expect("renders");
    let filled = renderer.memory().expect("between captures");
    assert!(
        filled.holder(MemoryHolderKind::Images) > 0,
        "the image is cached: {filled:?}"
    );

    renderer
        .reclaim(MemoryPressureLevel::Critical)
        .expect("between captures");
    let released = renderer.memory().expect("between captures");
    assert_eq!(
        (released.cache, released.transient),
        (0, 0),
        "critical leaves nothing of either class: {released:?}"
    );

    renderer
        .render_scene(&scene, (64, 32))
        .expect("renders again");
    let refilled = renderer.memory().expect("between captures");
    assert!(
        refilled.holder(MemoryHolderKind::Images) > 0,
        "the next frame caches the image again, as its report would show"
    );
}

/// A moderate notice releases the transient class whole and leaves the
/// cache class at most half the budget.
///
/// Red-check: drop the half-budget eviction from `FramePainter::reclaim`
/// and the cache stays over half.
/// ```diff
/// src/painter/memory.rs
/// -                let half = ledger.budget() / 2;
/// -                let _ = evict_under_pressure(ledger, holders, half);
/// ```
#[test]
fn moderate_leaves_the_cache_at_most_half_the_budget() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    for shade in 0..4_u8 {
        let mut canvas = Canvas::new();
        let image = Image::from_rgba8(300, 300, vec![shade; 300 * 300 * 4]);
        canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 32.0, 32.0), None);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        renderer
            .render_scene(&builder.build(), (32, 32))
            .expect("renders");
    }
    let filled = renderer.memory().expect("between captures");
    // Half the budget is the cache less two of the four images, so the order
    // has to evict the two oldest; the last draw's image is never one.
    let image = filled.holder(MemoryHolderKind::Images) / 4;
    let budget = 2 * (filled.cache - 2 * image);
    renderer
        .set_memory_budget(Some(budget))
        .expect("between captures");

    renderer
        .reclaim(MemoryPressureLevel::Moderate)
        .expect("between captures");
    let released = renderer.memory().expect("between captures");
    assert_eq!(released.transient, 0, "{released:?}");
    assert!(
        released.cache <= budget / 2,
        "the cache is at most half of {budget}: {released:?}"
    );
}

/// An `Rgba16Float` image is charged at its own eight bytes a pixel.
///
/// Red-check: charge a standalone texture at four bytes a pixel in
/// `TextureCache` and the image's charge halves.
/// ```diff
/// src/resources/texture_cache.rs
/// -        let level_zero = held_width as usize * held_height as usize * pixels.bytes_per_pixel();
/// +        let level_zero = held_width as usize * held_height as usize * 4;
/// ```
#[test]
fn a_float_image_is_charged_at_eight_bytes_a_pixel() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    const SIDE: usize = 64;
    let pixel: [u16; 4] = [0x3D00, 0xB400, 0x3800, 0x3C00];
    let data: Vec<u8> = std::iter::repeat_n(pixel, SIDE * SIDE)
        .flatten()
        .flat_map(u16::to_le_bytes)
        .collect();
    let image = Image::try_from_pixels(SIDE as u32, SIDE as u32, data, ImagePixels::Rgba16Float)
        .expect("finite half floats");
    let mut canvas = Canvas::new();
    canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (8, 8))
        .expect("renders");
    assert_eq!(
        renderer
            .memory()
            .expect("between captures")
            .holder(MemoryHolderKind::Images),
        (SIDE * SIDE * 8) as u64
    );
}

/// The ledger's GPU-resident bytes (every holder outside CPU-resident
/// `Recordings` and `Paths`) agree within 5% with `wgpu`'s internal HAL buffer
/// and texture memory counters once submissions retire (ADR-0461 Confirmation).
///
/// `wgpu` counts what the driver placed, and Direct3D 12 places a texture or a
/// buffer at 64 KiB and a four-sample texture at 4 MiB, so the textures here hold
/// megabytes: in a scene of small ones the rounding alone would pass 5%. The
/// buffers, the uniform ring and the glyph tables take kilobytes in any scene,
/// far under 5%, and only their presence is held.
///
/// Red-check: omit the image atlas pages, the multisample attachments
/// or the offscreen targets from `MemoryLedger`, and the ledger total diverges past
/// 5% from `device.get_internal_counters()`.
/// ```diff
/// src/resources/texture_cache.rs
/// -        self.standalone_bytes.saturating_add(self.atlas_bytes)
/// +        self.standalone_bytes
/// ```
/// ```diff
/// src/resources/pass_attachments.rs
/// -        report.held(kind, MemoryClass::Pinned, pinned);
/// -        report.held(
/// -            kind,
/// -            MemoryClass::Transient,
/// -            self.held_bytes.saturating_sub(pinned),
/// -        );
/// +        let _ = (kind, pinned);
/// ```
/// ```diff
/// src/resources/memory.rs
/// -        self.resize(&mut charge, bytes);
/// +        self.resize(&mut charge, 0);
///          self.offscreen = Some(charge);
/// ```
#[test]
fn ledger_gpu_bytes_match_wgpu_internal_counters_within_five_percent() {
    use flui_foundation::geometry::{Offset, Point};
    use flui_painting::paint::{Path, Shader};

    let Some(renderer) = renderer_or_skip() else {
        return;
    };

    let mut base_canvas = Canvas::new();
    // 16x16 RGBA8 icon -> 2048x2048 atlas page (16 MiB).
    let icon = Image::from_rgba8(16, 16, vec![200; 16 * 16 * 4]);
    base_canvas.draw_image(icon, Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
    // 2048x2048 standalone RGBA8 image (16 MiB).
    let standalone = Image::from_rgba8(2048, 2048, vec![120; 2048 * 2048 * 4]);
    base_canvas.draw_image(standalone, Rect::from_xywh(32.0, 0.0, 128.0, 128.0), None);
    // Linear gradient -> transient gradient-stop ramp texture + uniform buffers.
    let gradient = Shader::simple_linear(
        Offset::new(0.0, 0.0),
        Offset::new(256.0, 256.0),
        [Color::RED, Color::GREEN, Color::BLUE],
    );
    base_canvas.draw_rect(
        Rect::from_xywh(0.0, 160.0, 256.0, 128.0),
        &Paint::fill(Color::WHITE).with_shader(gradient),
    );
    // Shaped text -> glyph atlas pages.
    super::version_readback::paint_text(
        &mut base_canvas,
        "Memory ledger counter parity",
        Offset::new(16.0, 320.0),
    );
    // Tessellated path -> vertex/index buffers + a 4x multisample attachment as
    // large as the target (16 MiB), since its edges cross all of it (ADR-0482).
    let mut bolt = Path::new();
    bolt.move_to(Point::new(0.0, 0.0));
    bolt.line_to(Point::new(1024.0, 400.0));
    bolt.line_to(Point::new(560.0, 480.0));
    bolt.line_to(Point::new(1024.0, 1024.0));
    bolt.line_to(Point::new(0.0, 640.0));
    bolt.line_to(Point::new(440.0, 520.0));
    bolt.close();
    base_canvas.draw_path(
        &bolt,
        &Paint::fill(Color::rgb(40, 120, 220)).with_shared_edges(true),
    );
    // The same fill as tiles -> a page of pieces, of vertices and of indices
    // (ADR-0512).
    base_canvas.save();
    base_canvas.translate(12.5, 7.25);
    base_canvas.draw_path(&bolt, &Paint::fill(Color::rgba(220, 120, 40, 120)));
    base_canvas.restore();

    // Opacity layer of two draws that overlap -> pooled layer texture
    // (1024x512 = 2 MiB).
    let mut layer_canvas = Canvas::new();
    layer_canvas.draw_rect(
        Rect::from_xywh(0.0, 512.0, 1024.0, 512.0),
        &Paint::fill(Color::rgb(80, 180, 90)),
    );
    layer_canvas.draw_rect(
        Rect::from_xywh(256.0, 640.0, 512.0, 256.0),
        &Paint::fill(Color::rgb(200, 90, 60)),
    );

    let mut builder = SceneBuilder::new();
    builder.add_picture(base_canvas.finish());
    builder.push_opacity(0.7);
    builder.add_picture(layer_canvas.finish());
    builder.pop();
    let scene = builder.build();

    renderer
        .render_scene(&scene, (1024, 1024))
        .expect("renders populated scene");
    renderer
        .context()
        .domain()
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll completes");

    let memory = renderer.memory().expect("between captures");
    let ledger_gpu_bytes = memory
        .total()
        .saturating_sub(memory.holder(MemoryHolderKind::Recordings))
        .saturating_sub(memory.holder(MemoryHolderKind::Paths));
    assert!(
        memory.holder(MemoryHolderKind::OffscreenTargets) == 1024 * 1024 * 4
            && memory.holder(MemoryHolderKind::Images) >= 2 * 2048 * 2048 * 4
            && memory.holder(MemoryHolderKind::LayerTextures) == 1024 * 512 * 4
            && memory.holder(MemoryHolderKind::Glyphs) > 0
            && memory.holder(MemoryHolderKind::Buffers) > 0
            && memory.holder(MemoryHolderKind::Uniforms) > 0,
        "every GPU holder class participates in the ledger snapshot: {memory:?}"
    );

    let counters = renderer.context().domain().device().get_internal_counters();
    let hal_buffers = counters.hal.buffer_memory.read();
    let hal_textures = counters.hal.texture_memory.read();
    let hal_total = hal_buffers.saturating_add(hal_textures);
    // Backends whose wgpu-hal tracks physical memory (DX12, Vulkan) report
    // positive byte totals; backends without HAL byte counters (NOOP, GL, Metal)
    // leave both at zero.
    if hal_total > 0 {
        assert_eq!(
            memory.holder(MemoryHolderKind::PassAttachments),
            1024 * 1024 * 4 * 4 + 1024 * 512 * 4,
            "the path's edges take a four-sample pass over the whole target, and the layer a depth by which one of its boxes hides the other"
        );
        let hal_bytes = u64::try_from(hal_total).expect("positive HAL byte total");
        let diff = ledger_gpu_bytes.abs_diff(hal_bytes);
        let max_allowed = hal_bytes / 20;
        assert!(
            diff <= max_allowed,
            "ledger GPU bytes ({ledger_gpu_bytes}) diverged from wgpu HAL memory ({hal_bytes}: \
             buffers={hal_buffers}, textures={hal_textures}) by {diff} bytes (> 5% = {max_allowed}); \
             snapshot={memory:?}"
        );
    }
}

/// Both ways to a device ask it for small first blocks of memory, and for room for as many bound
/// resources as the engine's frames are admitted: wgpu's own choice holds blocks of 128 and 64 MiB
/// before anything is drawn.
///
/// Red-check: leave `memory_hints` or `max_non_sampler_bindings` out of one of the requests.
/// ```diff
/// src/device/recipe.rs
/// -            memory_hints: memory_blocks(),
/// ```
/// ```diff
/// src/device/adapter.rs
/// -        max_non_sampler_bindings: MAX_BOUND_RESOURCES,
/// ```
#[test]
fn a_device_holds_little_memory_before_a_frame_asks() {
    use crate::device::{adapter, recipe};

    let Ok(gpu) = crate::tests::support::request_test_adapter() else {
        return crate::tests::support::resolve_unavailable_gpu(
            "no adapter",
            crate::tests::support::is_gpu_required(),
        );
    };
    let capabilities = adapter::GpuCapabilities::detect(&gpu);
    let window = pollster::block_on(adapter::request_flui_device(&gpu, &capabilities, "window"));
    let capture = pollster::block_on(recipe::offscreen_device(&gpu, wgpu::Features::empty()));
    for (device, _queue) in [window, capture].map(|made| made.expect("a device")) {
        assert_eq!(
            device.limits().max_non_sampler_bindings,
            adapter::MAX_BOUND_RESOURCES
        );
        // One allocation of each kind takes the first block of its run.
        let _drawn = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let _read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: 256,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // Metal and OpenGL leave their memory to the driver.
        if let Some(report) = device.generate_allocator_report() {
            // Every kind of memory starts with a first block of its own: where one kind serves all,
            // the sum alone stays small under any choice.
            let blocks: Vec<u64> = report.blocks.iter().map(|block| block.size).collect();
            assert!(
                blocks.iter().all(|&bytes| bytes <= 32 << 20)
                    && report.total_reserved_bytes <= 100 << 20,
                "blocks of {blocks:?} bytes"
            );
        }
    }
}

/// Draws `count` of one kind of thing, each of which binds a group of its own.
type Draws = fn(&mut crate::painter::FramePainter, usize);

/// A fill of the row `row` with `shader`.
fn shader_fill(painter: &mut crate::painter::FramePainter, row: usize, shader: Shader) {
    painter.draw_rect(
        Rect::from_xywh(0.0, row as f64, 64.0, 1.0),
        &Paint::fill(Color::WHITE).with_shader(shader),
    );
}

/// An image no other row draws, so that the row's fill shares no group.
fn tiled_image_of_its_own(row: usize) -> ImageShader {
    let texel = u8::try_from(row).expect("a row fits a byte");
    ImageShader::from_image(
        Image::from_rgba8(2, 2, vec![texel; 16]),
        TileMode::Repeat,
        TileMode::Repeat,
    )
}

/// Two shapes over one another, so that a layer around them is not folded into one draw.
fn two_shapes(painter: &mut crate::painter::FramePainter) {
    for left in [0.0, 8.0] {
        painter.draw_rect(
            Rect::from_xywh(left, 0.0, 16.0, 16.0),
            &Paint::fill(Color::RED),
        );
    }
}

/// As many `scenes` over `bounds`, of one card each.
fn scenes_of_a_card(painter: &mut crate::painter::FramePainter, scenes: usize, bounds: Rect<f64>) {
    let image = Image::from_rgba8(2, 2, vec![90; 16]);
    let mut canvas = Canvas::new();
    for _ in 0..scenes {
        let card = Card3d::from_image(
            image.clone(),
            8.0,
            8.0,
            flui_foundation::geometry::Matrix4::identity(),
        );
        canvas.draw_card_scene3d(bounds, CardScene3d::new().with_card(card));
    }
    let list = canvas.finish();
    let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
    crate::layers::routing::dispatch_commands(&list, &mut dispatcher);
}

/// A frame admits what it binds draw by draw before it binds it: Direct3D 12 has room for a fixed
/// number of bound resources, and a device that runs out of it is lost.
///
/// Red-check: leave `reserve_prepared` out of `GpuReplay::prepare_image_fill`, of
/// `GpuReplay::prepare_program_fill`, of `GpuReplay::draw_picture_apart`, of the quads of a layer, of
/// `ImageSourceFilter::upload`, of the filters of `flush_opacity_layer` or the shadows of
/// `replay_path_shadows`, or of `GpuReplay::render_card_scene3d`, and the larger frame of its row is
/// drawn.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -        ctx.resources.reserve_prepared(PreparedCost::objects(1))?;
/// +        ctx.resources.reserve_prepared(PreparedCost::objects(0))?;
/// ```
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -        ctx.resources.reserve_prepared(PreparedCost::objects(2))?;
/// +        ctx.resources.reserve_prepared(PreparedCost::objects(0))?;
/// ```
/// ```diff
/// src/replay/scene3d/apart.rs
/// -        ctx.resources.reserve_prepared(PreparedCost::objects(1))?;
/// +        ctx.resources.reserve_prepared(PreparedCost::objects(0))?;
/// ```
/// ```diff
/// src/replay/flush/external_images.rs
/// -            ctx.resources.reserve_prepared(PreparedCost::objects(1))?;
/// +            ctx.resources.reserve_prepared(PreparedCost::objects(0))?;
/// ```
/// ```diff
/// src/record/image_source.rs
/// -        resources.reserve_prepared(PreparedCost::objects(1))?;
/// +        resources.reserve_prepared(PreparedCost::objects(0))?;
/// ```
/// ```diff
/// src/replay/offscreen.rs
/// -                        .checked_mul(6)
/// +                        .checked_mul(0)
/// ```
/// ```diff
/// src/replay/path_shadow.rs
/// -            (passes.resources).reserve_prepared(crate::device::domain::PreparedCost::objects(4))?;
/// +            (passes.resources).reserve_prepared(crate::device::domain::PreparedCost::objects(0))?;
/// ```
/// ```diff
/// src/replay/scene3d/cards.rs
/// -            .reserve_prepared(PreparedCost::objects(cards.len()))?;
/// +            .reserve_prepared(PreparedCost::objects(0))?;
/// ```
#[test]
fn a_frame_admits_what_its_draws_bind() {
    use crate::device::domain::{DeviceDomain, PreparedCost, PreparedIrLimits};

    // The kind, a count that fits 64 objects, and one that does not: a program with its images takes
    // two of them, since it binds six resources and the device has room for four an object.
    let kinds: [(&str, usize, usize, Draws); 9] = [
        ("fragment programs", 8, 40, |painter, fills| {
            let program = FragmentProgram::try_new(
                "admitted",
                "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> \
                 { return flui_image(0u, uv); }",
                0,
            )
            .expect("a valid program");
            for row in 0..fills {
                let shader = program
                    .shader()
                    .try_image(ImageSlot::SLOT_0, tiled_image_of_its_own(row))
                    .expect("the slot takes an image");
                shader_fill(painter, row, Shader::fragment(shader));
            }
        }),
        ("image shaders", 8, 80, |painter, fills| {
            for row in 0..fills {
                shader_fill(painter, row, Shader::Image(tiled_image_of_its_own(row)));
            }
        }),
        ("opacity layers", 8, 80, |painter, layers| {
            for _ in 0..layers {
                let half = Paint::fill(Color::WHITE.with_opacity(0.5));
                painter.save_layer(Some(Rect::from_xywh(0.0, 0.0, 32.0, 32.0)), &half);
                two_shapes(painter);
                painter.restore_layer();
            }
        }),
        ("filtered layers", 4, 40, |painter, layers| {
            for layer in 0..layers {
                painter.save_layer_with_filter(
                    Some(Rect::from_xywh(0.0, 0.0, 32.0, 32.0)),
                    // Layers of one filter share its upload.
                    LayerFilter::ColorMatrix(ColorMatrix::saturation(FilterAmount::new(
                        layer as f32 / 64.0,
                    ))),
                );
                two_shapes(painter);
                painter.restore_layer();
            }
        }),
        ("layers of two filters", 4, 40, |painter, layers| {
            for _ in 0..layers {
                // The quad applies the second alike in all of them, and a pass each the first.
                let gamma = LayerFilter::Gamma(GammaDirection::LinearToSrgb);
                painter.save_layer_with_filter_stages(
                    Some(Rect::from_xywh(0.0, 0.0, 32.0, 32.0)),
                    smallvec::smallvec![gamma; 2],
                );
                two_shapes(painter);
                painter.restore_layer();
            }
        }),
        ("shadows of paths", 4, 20, |painter, shadows| {
            // Each is as large as the page and no two are alike, so each has a texture and passes of its own.
            let blur = MaskFilter::blur(BlurStyle::Normal, 4.0).expect("a finite sigma");
            let paint = Paint::fill(Color::BLACK).with_mask_filter(blur);
            for shadow in 0..shadows {
                let mut triangle = Path::new();
                triangle.move_to(Point::new(8.0, 8.0));
                triangle.line_to(Point::new(56.0, 16.0 + shadow as f64));
                triangle.line_to(Point::new(24.0, 56.0));
                triangle.close();
                painter.draw_path(&triangle, &paint);
            }
        }),
        ("cards of a 3D scene", 8, 80, |painter, cards| {
            let image = Image::from_rgba8(2, 2, vec![90; 16]);
            let scene = (0..cards).fold(CardScene3d::new(), |scene, _| {
                scene.with_card(Card3d::from_image(
                    image.clone(),
                    8.0,
                    8.0,
                    flui_foundation::geometry::Matrix4::identity(),
                ))
            });
            let mut canvas = Canvas::new();
            canvas.draw_card_scene3d(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), scene);
            let list = canvas.finish();
            let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
            crate::layers::routing::dispatch_commands(&list, &mut dispatcher);
        }),
        // Each binds its card and the picture it is shown by.
        ("3D scenes of a card", 8, 40, |painter, scenes| {
            scenes_of_a_card(painter, scenes, Rect::from_xywh(0.0, 0.0, 64.0, 64.0));
        }),
        // No segment shows one that lies between pixels.
        ("3D scenes between pixels", 8, 40, |painter, scenes| {
            scenes_of_a_card(painter, scenes, Rect::from_xywh(0.5, 0.5, 60.0, 60.0));
        }),
    ];
    for (kind, fits, too_many, draw) in kinds {
        for (count, admitted) in [(fits, true), (too_many, false)] {
            let (device, queue) = crate::tests::support::noop_device_and_queue();
            let domain = DeviceDomain::with_limits(
                Arc::clone(&device),
                queue,
                PreparedIrLimits {
                    cost: PreparedCost::objects(64),
                    ..PreparedIrLimits::default()
                },
            );
            let source = PipelineSource::new(None, domain.pipeline_table());
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let mut painter = crate::painter::FramePainter::with_source(
                domain,
                source,
                ProgramTable::default(),
                format,
                (64, 64),
            );
            let (target, _view) =
                crate::tests::support::create_sampleable_target(&device, "bound", 64, 64, format);
            painter.begin_frame().expect("the frame begins");
            draw(&mut painter, count);
            let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
            let drawn = painter.render_to_texture(&target, &mut encoder);
            let answered = if admitted {
                drawn.is_ok()
            } else {
                matches!(
                    drawn,
                    Err(crate::error::Error::PreparedResourceLimit {
                        resource: "prepared objects",
                        ..
                    })
                )
            };
            assert!(answered, "{count} {kind}: {drawn:?}");
        }
    }
}
