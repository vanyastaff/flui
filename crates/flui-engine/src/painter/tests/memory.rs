//! What memory pressure and the budget take from the painter's holders, and what they leave
//! (ADR-0461).

use std::sync::Arc;

use flui_foundation::geometry::Rect;

use super::{FramePainter, test_device_and_queue};

/// Pooled buffers are of the transient class, which either level of memory
/// pressure releases whole, the buffers the last draw used included.
#[test]
fn pressure_releases_every_free_buffer_at_either_level() {
    use flui_foundation::memory::MemoryPressureLevel;

    const MIB: usize = 1024 * 1024;
    const BUFFER_BYTES: usize = 16 * MIB;
    let payload = vec![0_u8; BUFFER_BYTES];
    for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
        let (device, queue) = test_device_and_queue();
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (64, 64),
        );
        // Four buffers in use at once are four allocations, 64 MiB in all,
        // under the budget, so the end-of-frame pass would keep them.
        painter.begin_draw();
        for _ in 0..4 {
            painter
                .resources
                .buffer_pool_mut()
                .acquire_vertex_buffer(&device, &queue, "trim", &payload);
        }
        painter.resources.buffer_pool_mut().reset();
        assert_eq!(
            painter.resources.buffer_pool_mut().total_capacity_bytes(),
            4 * BUFFER_BYTES
        );

        painter.memory_pass();
        assert_eq!(
            painter.resources.buffer_pool_mut().total_capacity_bytes(),
            4 * BUFFER_BYTES,
            "the end-of-frame pass keeps buffers under the budget"
        );

        painter.reclaim(level);

        assert_eq!(
            painter.resources.buffer_pool_mut().total_capacity_bytes(),
            0,
            "{level:?}"
        );
        assert_eq!(painter.memory_snapshot().transient, 0, "{level:?}");
    }
}

/// Between frames, a moderate release evicts the cache class down to half the
/// budget, the image textures older draws used first, and keeps what the last
/// draw used and the atlas; a critical one evicts every texture and releases
/// the atlas texture, freeing the pixels the cache pinned.
#[test]
fn trim_evicts_image_textures_by_level() {
    use crate::resources::texture_cache::TextureKey;
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_painting::paint::Image;

    // Above the atlas's largest dimension, so standalone textures.
    const SIDE: u32 = 300;
    let standalone =
        |shade: u8| Image::from_rgba8(SIDE, SIDE, vec![shade; (SIDE * SIDE * 4) as usize]);
    let icon = Image::from_rgba8(8, 8, vec![9; 8 * 8 * 4]);
    let hidden_bytes = u64::from(SIDE * SIDE * 4);
    for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
        let (device, queue) = test_device_and_queue();
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (64, 64),
        );
        let drawn = standalone(1);
        let hidden = standalone(2);
        painter.begin_draw();
        let cache = painter.resources.texture_cache_mut();
        for image in [&drawn, &hidden, &icon] {
            cache.load_image(image).expect("texture uploads");
        }
        // The last draw drew `drawn` and the icon, not `hidden`.
        painter.begin_draw();
        let cache = painter.resources.texture_cache_mut();
        cache.get(&TextureKey::from_image(&drawn));
        cache.get(&TextureKey::from_image(&icon));
        painter.memory_pass();
        let held = painter.resources.texture_cache_mut().memory_bytes();
        // Half the budget is what the cache class holds less `hidden`, so a
        // moderate release has to evict exactly the oldest entry.
        let cache_class = painter.memory_snapshot().cache;
        painter
            .memory_mut()
            .set_explicit_budget(Some(2 * (cache_class - hidden_bytes)));

        painter.reclaim(level);

        let kept_bytes = if level == MemoryPressureLevel::Moderate {
            held - hidden_bytes
        } else {
            0
        };
        let cache = painter.resources.texture_cache_mut();
        assert_eq!(cache.memory_bytes(), kept_bytes, "{level:?}");
        assert_eq!(
            cache.get(&TextureKey::from_image(&drawn)).is_some(),
            level == MemoryPressureLevel::Moderate,
            "{level:?} keeps a texture on screen only under moderate pressure"
        );
        assert!(
            cache.get(&TextureKey::from_image(&hidden)).is_none(),
            "{level:?} evicts a texture the last frame did not draw"
        );
        assert_eq!(
            cache.has_atlas_texture(),
            level == MemoryPressureLevel::Moderate,
            "{level:?}: the atlas texture is released under critical pressure only"
        );
        if level == MemoryPressureLevel::Critical {
            cache.load_image(&icon).expect("the icon uploads again");
            assert!(
                cache.has_atlas_texture(),
                "the next small atlas image allocates a fresh atlas"
            );
        }
    }
}

/// The painter holds the budget before each chunk it records, across every holder:
/// an image an earlier draw left is evicted as soon as the frame's paths put
/// the whole over the budget, and the paths the frame drew stay, so none is
/// tessellated again. Under a budget only the frame's own entries pass, the
/// frame runs over it and reports by how much.
///
/// Red-check: let `hold_budget` evict only the path cache, and the image is
/// still cached at the end of the recording; let it take the current draw's
/// entries, and the path cache holds fewer than the frame's paths.
///
/// ```diff
/// src/painter/memory.rs
/// -            let eviction_result = evict_to(ledger, holders, budget);
/// +            let eviction_result = evict_to(ledger, &mut holders[11..12], budget);
/// ```
///
/// ```diff
/// src/painter/memory.rs
/// -            let eviction_result = evict_to(ledger, holders, budget);
/// +            let _ = budget;
/// +            let eviction_result = evict_class(ledger, holders, MemoryClass::Cache);
/// ```
#[test]
fn the_chunk_hold_evicts_earlier_draws_across_holders_and_keeps_the_frames_paths() {
    use flui_foundation::{MemoryHolderKind, RenderId, SurfaceGeneration, geometry::Point};
    use flui_layer::{BoundaryContent, Chunk, SceneOp, SceneOwner};
    use flui_painting::{
        Canvas,
        paint::{Image, Paint, Path},
        styling::Color,
    };

    const CHUNKS: u32 = 10;
    const PATHS_PER_CHUNK: u32 = 10;
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let record = |painter: &mut FramePainter, owner: &SceneOwner| {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::recorder::record_scene(
            owner.current(),
            None,
            crate::record::cache::CachePolicy::Bypass,
            &mut dispatcher,
        )
        .expect("the scene records");
    };
    let scene = |chunks: Vec<flui_painting::DisplayList>| {
        let mut owner = SceneOwner::new();
        {
            let mut writer = owner.writer();
            let mut content = BoundaryContent::builder();
            for (index, picture) in (0_u32..).zip(chunks) {
                content.chunk(Arc::new(Chunk::new(
                    RenderId::new(2),
                    index,
                    writer.next_content_version().expect("a content version"),
                    picture,
                )));
            }
            writer.push(SceneOp::Publish {
                node: writer.current().root(),
                content: Arc::new(content.finish()),
            });
        }
        owner
            .apply(flui_layer::SurfaceKey::new(
                (64, 64),
                SurfaceGeneration::ZERO,
            ))
            .expect("the scene applies");
        owner
    };

    // An earlier draw leaves an image in the texture cache.
    let mut canvas = Canvas::new();
    let image = Image::from_rgba8(300, 300, vec![90; 300 * 300 * 4]);
    canvas.draw_image(
        image,
        flui_foundation::geometry::Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
    );
    let imaged = scene(vec![canvas.finish()]);
    painter.begin_frame().expect("the frame begins");
    record(&mut painter, &imaged);
    painter.finish_frame();
    let before = painter.memory_snapshot();
    let image_bytes = before.holder(MemoryHolderKind::Images);
    assert!(image_bytes > 0, "the image is cached: {before:?}");

    let paths = scene(
        (0..CHUNKS)
            .map(|chunk| {
                let mut canvas = Canvas::new();
                for index in 0..PATHS_PER_CHUNK {
                    // A distinct apex per path, so no two share a cache key.
                    let apex = f64::from(chunk * PATHS_PER_CHUNK + index) * 1e-3;
                    let mut path = Path::new();
                    path.move_to(Point::new(2.0, 2.0));
                    path.line_to(Point::new(40.0 + apex, 6.0));
                    path.line_to(Point::new(14.0, 50.0));
                    path.close();
                    canvas.draw_path(&path, &Paint::stroke(Color::RED, 1.5));
                }
                canvas.finish()
            })
            .collect(),
    );
    let frame_paths = (CHUNKS * PATHS_PER_CHUNK) as usize;
    for (row, budget) in [
        (
            "the image over the budget",
            before.total() - before.transient - image_bytes / 2,
        ),
        ("only the frame's own entries", 0),
    ] {
        painter.memory_mut().set_explicit_budget(None);
        painter.begin_frame().expect("the frame begins");
        if row == "only the frame's own entries" {
            record(&mut painter, &imaged);
        }
        painter.memory_mut().set_explicit_budget(Some(budget));
        record(&mut painter, &paths);
        let held = painter.memory_snapshot();
        assert_eq!(
            painter.batcher.path_cache.len(),
            frame_paths,
            "{row}: every path the frame drew is kept"
        );
        if row == "the image over the budget" {
            assert_eq!(
                held.holder(MemoryHolderKind::Images),
                0,
                "{row}: the earlier draw's image went: {held:?}"
            );
        } else {
            assert!(
                held.holder(MemoryHolderKind::Images) > 0 && held.overrun > 0,
                "{row}: the frame's image stays and the frame runs over: {held:?}"
            );
        }
        painter.finish_frame();
    }
}

/// Ten thousand distinct paths in a hundred chunks: where the budget cannot be
/// met without the frame's own entries, the frame runs over it, and its report
/// carries the most it held past it before any chunk.
///
/// Red-check: drop `note_overrun` from `FramePainter::hold_budget`, and the
/// report says the frame fit.
///
/// ```diff
/// src/painter/memory.rs
/// -            note_overrun(ledger, holders);
///              eviction_result
/// ```
#[test]
fn a_frame_of_ten_thousand_distinct_paths_reports_what_it_held_past_the_budget() {
    use flui_foundation::{RenderId, SurfaceGeneration, geometry::Point};
    use flui_layer::{BoundaryContent, Chunk, SceneOp, SceneOwner};
    use flui_painting::{
        Canvas,
        paint::{Paint, Path},
        styling::Color,
    };

    const CHUNKS: u32 = 100;
    const PATHS_PER_CHUNK: u32 = 100;
    const HEADROOM: u64 = 16 * 1024;
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let mut owner = SceneOwner::new();
    {
        let mut writer = owner.writer();
        let mut content = BoundaryContent::builder();
        for chunk in 0..CHUNKS {
            let mut canvas = Canvas::new();
            for index in 0..PATHS_PER_CHUNK {
                // A distinct apex per path, so no two share a cache key.
                let apex = f64::from(chunk * PATHS_PER_CHUNK + index) * 1e-3;
                let mut path = Path::new();
                path.move_to(Point::new(2.0, 2.0));
                path.line_to(Point::new(40.0 + apex, 6.0));
                path.line_to(Point::new(14.0, 50.0));
                path.close();
                canvas.draw_path(&path, &Paint::stroke(Color::RED, 1.5));
            }
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(2),
                chunk,
                writer.next_content_version().expect("a content version"),
                canvas.finish(),
            )));
        }
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
    }
    owner
        .apply(flui_layer::SurfaceKey::new(
            (64, 64),
            SurfaceGeneration::ZERO,
        ))
        .expect("the scene applies");

    painter.begin_frame().expect("the frame begins");
    let baseline = painter.memory_snapshot();
    let budget = baseline.cache + baseline.transient + HEADROOM;
    painter.memory_mut().set_explicit_budget(Some(budget));
    let _ = painter.memory_mut().take_held_peak();
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::recorder::record_scene(
            owner.current(),
            None,
            crate::record::cache::CachePolicy::Bypass,
            &mut dispatcher,
        )
        .expect("the scene records");
    }
    let (peak, times) = painter.memory_mut().take_held_peak();
    assert_eq!(times, u64::from(CHUNKS), "once before each chunk");
    let held = painter.memory_snapshot();
    assert_eq!(
        held.overrun,
        peak.saturating_sub(budget),
        "the most held past the budget before a chunk is the frame's overrun: {held:?}"
    );
    assert!(
        held.holder(flui_foundation::MemoryHolderKind::Paths) > 0,
        "the paths were cached, so the hold ran, not idle"
    );
}

/// A frame that replays every chunk makes no entry, so it asks no holder what it holds until its
/// pass at the end.
///
/// Red-check: hold the budget before a chunk is looked up.
///
/// ```diff
/// src/painter/chunk_scope.rs
/// +self.hold_budget();
///  let kept = match self.recording_cache.kept(&key, shown, origin) {
/// ```
#[test]
fn a_replayed_chunk_holds_no_budget() {
    use crate::record::cache::CachePolicy;
    use flui_foundation::{RenderId, SurfaceGeneration, geometry::Rect};
    use flui_layer::{BoundaryContent, Chunk, SceneOp, SceneOwner};
    use flui_painting::{Canvas, paint::Paint, styling::Color};

    const CHUNKS: u32 = 12;
    let (device, queue) = test_device_and_queue();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut painter = FramePainter::with_shared_device(device, queue, format, (64, 64));
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let mut content = BoundaryContent::builder();
    for index in 0..CHUNKS {
        let mut canvas = Canvas::new();
        let square = Rect::from_xywh(f64::from(index) * 5.0, 2.0, 4.0, 4.0);
        canvas.draw_rect(square, &Paint::fill(Color::RED));
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            index,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        )));
    }
    writer.push(SceneOp::Publish {
        node: writer.current().root(),
        content: Arc::new(content.finish()),
    });
    let surface = flui_layer::SurfaceKey::new((64, 64), SurfaceGeneration::ZERO);
    owner.apply(surface).expect("the scene applies");

    let mut held = Vec::new();
    for _ in 0..3 {
        painter.begin_frame().expect("the frame begins");
        let _ = painter.memory_mut().take_held_peak();
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::recorder::record_scene(
            owner.current(),
            None,
            CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("the scene records");
        drop(dispatcher);
        held.push(painter.memory_mut().take_held_peak().1);
        painter.finish_frame();
    }
    let recorded = u64::from(CHUNKS);
    assert_eq!(
        held,
        [recorded, recorded, 0],
        "once before each chunk of the two frames that record, and never in the one that replays"
    );
}

/// A picture layer's list is never kept, so its paths grow in a frame that replays every chunk: the
/// budget is held before it, too.
///
/// Red-check: hold the budget before chunks alone.
///
/// ```diff
/// src/painter/chunk_scope.rs
///  pub(crate) fn begin_list(&mut self) -> ChunkScope {
///  self.capture_window = None;
/// -self.hold_budget();
/// ```
#[test]
fn a_picture_layers_list_holds_the_budget() {
    let (device, queue) = test_device_and_queue();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut painter = FramePainter::with_shared_device(device, queue, format, (64, 64));
    painter.begin_frame().expect("the frame begins");
    let _ = painter.memory_mut().take_held_peak();
    let scope = painter.begin_list();
    assert!(scope.finish(&mut painter, None).is_none(), "no fault");
    assert_eq!(painter.memory_mut().take_held_peak().1, 1);
    painter.finish_frame();
}

/// An image the ledger evicts takes its bind group with it in the same
/// pass, so no binding keeps the evicted texture alive until the next frame
/// that draws an image. The recording that sampled it stays kept, under the
/// same epoch: its splice checks the generations it holds (ADR-0461 §3).
///
/// Red-check: drop the purge from `FramePainter::follow_eviction` and the
/// evicted image's binding stays.
///
/// ```diff
/// src/painter/memory.rs
/// -            self.replay
/// -                .retain_placed_image_bindings(self.resources.texture_cache());
/// ```
#[test]
fn an_evicted_images_bind_group_does_not_keep_its_texture_alive() {
    use crate::resources::texture_cache::TextureKey;
    use flui_layer::SceneBuilder;
    use flui_painting::{Canvas, paint::Image};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let (target, _view) = crate::tests::support::create_target(
        &device,
        "Evicted Image Target",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let standalone = Image::from_rgba8(300, 300, vec![7; 300 * 300 * 4]);
    let icon = Image::from_rgba8(8, 8, vec![9; 8 * 8 * 4]);
    let mut canvas = Canvas::new();
    canvas.draw_image(
        standalone.clone(),
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
    );
    canvas.draw_image(icon.clone(), Rect::from_xywh(32.0, 0.0, 8.0, 8.0), None);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    painter.begin_frame().expect("the frame begins");
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::recorder::record_scene(
            scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("the images record");
    }
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("the images draw");
    painter.submit_encoder(encoder).expect("submit");
    painter.finish_frame();
    assert_eq!(
        painter.cached_standalone_bind_group_count(),
        2,
        "one binding per drawn image"
    );

    // The next draw uses neither image, and a budget of nothing evicts both.
    let recorded_at = painter.recording_cache.epoch();
    assert!(recorded_at.is_some(), "the picture's recording is kept");
    painter.begin_draw();
    painter.memory_mut().set_explicit_budget(Some(0));
    painter.memory_pass();
    assert_eq!(
        painter.recording_cache.epoch(),
        recorded_at,
        "an eviction leaves the recording epoch, so other recordings stay"
    );
    let cache = painter.texture_cache_mut();
    assert!(!cache.textures_contains_test(&TextureKey::from_image(&standalone)));
    assert!(!cache.textures_contains_test(&TextureKey::from_image(&icon)));
    assert!(
        !cache.has_atlas_texture(),
        "the atlas page went with its last entry"
    );
    assert_eq!(
        painter.cached_standalone_bind_group_count(),
        0,
        "no binding outlives the texture it binds"
    );
}

/// An image with a range is charged its map's samples and its range's
/// parameters beside its pixels, so the cache's budget sees the map.
#[test]
fn an_image_range_is_charged_to_its_texture_entry() {
    use flui_painting::paint::{
        GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImageRange,
    };
    use flui_painting::styling::Color;

    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter =
        FramePainter::with_shared_device(device, queue, wgpu::TextureFormat::Rgba8Unorm, (64, 64));
    let cache = painter.resources.texture_cache_mut();
    let map = GainMapPixels::try_new(4, 4, GainMapChannels::Three, vec![200; 4 * 4 * 4])
        .expect("a sample a pixel");
    let gain_map = GainMap::try_new(map, GainMapMetadata::new(0.0, 2.0)).expect("in range");
    // The range's parameters are six `Rgba32Float` texels.
    let params = 6 * 16;
    for (what, range, charged) in [
        (
            "a gain map",
            ImageRange::GainMapped(gain_map),
            4 * 4 * 4 + params,
        ),
        ("an HDR range", ImageRange::Hdr, params),
    ] {
        let image = Image::solid_color(8, 8, Color::WHITE)
            .try_with_range(range)
            .expect("the map fits its base");
        let before = cache.memory_bytes();
        let entry = cache
            .load_image_with_options(&image, false)
            .expect("the image uploads");
        assert_eq!(entry.size_bytes, 8 * 8 * 4 + charged, "{what}");
        assert_eq!(cache.memory_bytes() - before, 8 * 8 * 4 + charged, "{what}");
    }
}

#[test]
fn reclaim_critical_releases_glyph_bindings_and_replay_scratch() {
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_painting::{paint::Paint, styling::Color};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let (target, view) = crate::tests::support::create_target(
        &device,
        "Reclaim Scratch Target",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let _ = &target;

    // Render a frame with rects so replay populates its glyph bind group and
    // scratch capacities.
    painter.begin_frame().expect("begin frame");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::RED),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("render frame");
    painter.submit_encoder(encoder).expect("submit");
    painter.finish_frame();

    assert!(
        painter.replay.glyph_bindings.is_none(),
        "finish_external_frame must release glyph_bindings so atlas grows/resets drop old VRAM"
    );

    // Simulate retained scratch capacity before Critical reclaim.
    painter.replay.glyph_bindings = Some(painter.glyph_atlas.bindings().clone());
    painter.replay.reserve_scratch_for_test();
    assert!(painter.replay.retained_scratch_capacity() > 0);
    let shader = flui_painting::paint::Shader::simple_linear(
        flui_foundation::geometry::Offset::ZERO,
        flui_foundation::geometry::Offset::new(32.0, 0.0),
        flui_painting::styling::ColorRamp::from([Color::BLACK, Color::WHITE]),
    );
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::RED).with_shader(shader),
    );
    assert!(painter.ramps.bytes() > 0);

    painter.reclaim(MemoryPressureLevel::Critical);

    assert_eq!(painter.ramps.bytes(), 0);

    assert!(
        painter.replay.glyph_bindings.is_none(),
        "Critical reclaim must drop glyph_bindings alongside glyph_atlas.reset()"
    );
    assert_eq!(painter.replay.retained_scratch_capacity(), 0);
}

/// Transient reclaim drops pooled filter transients while keeping the texture
/// cache and LUT cache warm; moderate pressure trims caches down to half the
/// budget (including LUTs), and critical pressure clears both caches.
///
/// Red-check: evict `MemoryClass::Cache` in `FramePainter::release_transient`
/// and the texture cache loses its entry; leave the LUT cache out of the
/// painter's holders and no report counts what it holds.
///
/// ```diff
/// src/painter/memory.rs
///              let _ = evict_class(ledger, holders, MemoryClass::Transient);
/// +            let _ = evict_class(ledger, holders, MemoryClass::Cache);
///          });
///          self.state.clear_clip_pool();
/// ```
///
/// ```diff
/// src/painter/memory.rs
/// -        let mut holders: [&mut dyn MemoryHolder; 15] = [
/// +        let mut holders: [&mut dyn MemoryHolder; 14] = [
/// @@
/// -            luts,
/// ```
#[cfg(feature = "testing")]
#[test]
fn transient_reclaim_keeps_the_texture_cache_and_trims_luts_moderately() {
    use flui_foundation::{EngineMemory, MemoryHolderKind, memory::MemoryPressureLevel};
    use flui_painting::paint::{ColorLut, Image};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    // Populate transient pool, texture cache, and LUT cache under the default
    // budget so `begin_frame` does not evict the atlas before `release_transient`.
    let image = Image::from_rgba8(16, 16, vec![200_u8; 16 * 16 * 4]);
    painter.draw_image(
        &image,
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        flui_painting::paint::BlendMode::SrcOver,
    );
    let lut = ColorLut::try_from_1d_rgba8([128_u8; 1024]).expect("valid 1D LUT");
    let _ = painter
        .replay_resources
        .get_or_upload_lut(&device, &queue, &lut);
    painter.hold_frame_textures();

    let held_by = |snapshot: &EngineMemory, kind: MemoryHolderKind| snapshot.holder(kind);

    // Advance the draw tick so cache entries are older than `now` and eligible
    // for LRU eviction on moderate pressure.
    painter.begin_frame().expect("advance draw tick");
    painter.finish_frame();

    // 1. Transient reclaim empties the layer pool while keeping texture cache
    //    and LUT cache entries intact.
    painter.release_transient();
    let after_transient = painter.memory_snapshot();
    assert_eq!(
        held_by(&after_transient, MemoryHolderKind::LayerTextures),
        0,
        "transient reclaim must empty the layer pool"
    );
    assert!(
        held_by(&after_transient, MemoryHolderKind::Images) > 0,
        "transient reclaim must keep the texture cache warm"
    );
    assert!(
        held_by(&after_transient, MemoryHolderKind::ColorLuts) > 0,
        "transient reclaim must keep LUTs before pressure eviction"
    );

    // 2. Moderate reclaim trims caches (including LUTs) down to half the budget.
    painter.memory_mut().set_explicit_budget(Some(1024));
    painter.reclaim(MemoryPressureLevel::Moderate);
    let after_moderate = painter.memory_snapshot();
    assert_eq!(
        held_by(&after_moderate, MemoryHolderKind::ColorLuts),
        0,
        "moderate reclaim must trim older LUT entries when over half budget"
    );

    // 3. Re-upload LUT and confirm critical reclaim empties both caches.
    let _ = painter
        .replay_resources
        .get_or_upload_lut(&device, &queue, &lut);
    painter.reclaim(MemoryPressureLevel::Critical);
    let after_critical = painter.memory_snapshot();
    assert_eq!(
        held_by(&after_critical, MemoryHolderKind::Images),
        0,
        "critical reclaim must clear the texture cache"
    );
    assert_eq!(
        held_by(&after_critical, MemoryHolderKind::ColorLuts),
        0,
        "critical reclaim must clear the LUT cache"
    );
}
