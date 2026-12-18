//! The texture cache under the memory ledger (ADR-0461 §3): an eviction
//! leaves the recording cache's epoch, and a kept recording over an image
//! evicted or placed again since is recorded again rather than drawn from a
//! freed or reused texture.

use flui_foundation::{MemoryHolderKind, RenderId, SurfaceGeneration};
use flui_layer::{BoundaryContent, Chunk, SceneOp, SceneOwner};
use flui_painting::{
    Canvas,
    paint::{Image, Paint},
    styling::Color,
};

use super::*;
use crate::frame::protocol::RasterCounters;
use crate::resources::texture_cache::TextureKey;

const SIDE: u32 = 64;

/// The bytes of one `side`-square RGBA8 image.
fn image_bytes(side: u32) -> u64 {
    u64::from(side) * u64::from(side) * 4
}

fn solid(side: u32, rgba: [u8; 4]) -> Image {
    Image::from_rgba8(side, side, rgba.repeat((side * side) as usize))
}

fn painter() -> (FramePainter, Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    let (device, queue) = test_device_and_queue();
    let painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (SIDE, SIDE),
    );
    (painter, device, queue)
}

/// Publishes `chunks` as the root's content and applies the scene.
fn publish(owner: &mut SceneOwner, chunks: impl IntoIterator<Item = Arc<Chunk>>) {
    {
        let mut writer = owner.writer();
        let mut content = BoundaryContent::builder();
        for chunk in chunks {
            content.chunk(chunk);
        }
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
    }
    owner
        .apply(flui_layer::SurfaceKey {
            size: (SIDE, SIDE),
            generation: SurfaceGeneration::ZERO,
        })
        .expect("the scene applies");
}

/// A chunk at `ordinal` drawing `canvas`, under a content version of its own.
fn chunk(owner: &mut SceneOwner, ordinal: u32, canvas: Canvas) -> Arc<Chunk> {
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a content version");
    Arc::new(Chunk::new(
        RenderId::new(2),
        ordinal,
        version,
        canvas.finish(),
    ))
}

/// One frame of `owner`'s scene into `target`, reading the recording cache,
/// as a caller's painter draws it: what its walk recorded and spliced.
fn draw(
    painter: &mut FramePainter,
    device: &Arc<wgpu::Device>,
    target: &wgpu::Texture,
    owner: &SceneOwner,
) -> RasterCounters {
    painter.begin_frame().expect("the frame begins");
    let counters = {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::walk::record_scene(
            owner.current(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("the scene records")
    };
    let mut encoder = crate::frame::encoder::FrameEncoder::new(device, None);
    painter
        .render_to_texture(target, &mut encoder)
        .expect("the scene draws");
    painter.submit_encoder(encoder).expect("submit");
    painter.finish_frame();
    counters
}

fn target(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    crate::tests::support::create_target(
        device,
        "Texture generations target",
        SIDE,
        SIDE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    )
}

/// An image animated over 60 frames, under a budget its frames exceed,
/// leaves the recording cache's other entries: each frame evicts the image
/// the frame before drew and still splices every static chunk.
///
/// Red-check: advance the recording epoch in `FramePainter::follow_eviction`
/// when the texture cache lost a placement, and every frame records the
/// static chunks again.
#[test]
fn an_image_animated_over_a_full_budget_keeps_the_other_recordings() {
    const STATIC: u32 = 8;
    const FRAMES: usize = 60;
    const ANIMATED_SIDE: u32 = 300;
    let (mut painter, device, _queue) = painter();
    let (target, _view) = target(&device);
    let mut owner = SceneOwner::new();
    let statics: Vec<Arc<Chunk>> = (0..STATIC)
        .map(|ordinal| {
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(f64::from(ordinal) * 8.0, 0.0, 6.0, 6.0),
                &Paint::fill(Color::BLUE),
            );
            chunk(&mut owner, ordinal, canvas)
        })
        .collect();
    let frame = |painter: &mut FramePainter, owner: &mut SceneOwner, shade: u8| {
        let image = solid(ANIMATED_SIDE, [shade, 0, 0, 255]);
        let mut canvas = Canvas::new();
        canvas.draw_image(image.clone(), Rect::from_xywh(0.0, 16.0, 32.0, 32.0), None);
        let animated = chunk(owner, STATIC, canvas);
        publish(owner, statics.iter().cloned().chain([animated]));
        (draw(painter, &device, &target, owner), image)
    };

    // The frames that admit the static chunks, then one that splices them.
    let mut shade = 0_u8;
    let mut previous = None;
    for _ in 0..=crate::record::cache::admission::DRAWS_TO_ADMIT {
        shade = shade.wrapping_add(1);
        let (_, image) = frame(&mut painter, &mut owner, shade);
        previous = Some(image);
    }
    let kept = painter.recording_cache.len();
    assert!(
        kept >= STATIC as usize,
        "precondition: every static chunk is kept ({kept})"
    );
    let held = painter.memory_snapshot();
    let others = held
        .total()
        .saturating_sub(held.transient)
        .saturating_sub(held.holder(MemoryHolderKind::Images));
    // Room for everything else and one and a half animated images: each
    // frame's new image puts the cache over it.
    let image = image_bytes(ANIMATED_SIDE);
    painter
        .memory_mut()
        .set_explicit_budget(Some(others + image + image / 2));

    for index in 0..FRAMES {
        shade = shade.wrapping_add(1);
        let (counters, image) = frame(&mut painter, &mut owner, shade);
        assert_eq!(
            (counters.chunks_recorded, counters.recording_cache_hits),
            (1, u64::from(STATIC)),
            "frame {index}: the animated chunk records, every static one splices"
        );
        assert_eq!(
            painter.recording_cache.len(),
            kept,
            "frame {index}: the kept recordings stay"
        );
        let evicted = previous.replace(image).expect("an earlier frame's image");
        assert!(
            !painter
                .texture_cache_mut()
                .textures_contains_test(&TextureKey::from_image(&evicted)),
            "frame {index}: the budget evicted the image the frame before drew"
        );
    }
}

/// The ledger's order evicts the image no draw used longest first: not the
/// one uploaded first, which a later draw used again.
///
/// Red-check: let `TextureCache::evict` take every entry older than the
/// current draw, newest first, rather than those before the tick the order
/// names, and the image drawn last goes. Either half alone keeps the order:
/// the ledger names the oldest tick, and the cache sorts its candidates.
#[test]
fn the_image_not_drawn_longest_is_evicted_first() {
    const IMAGE_SIDE: u32 = 300;
    let (mut painter, _device, _queue) = painter();
    let [first, second, third] =
        [[1, 0, 0, 255], [0, 1, 0, 255], [0, 0, 1, 255]].map(|rgba| solid(IMAGE_SIDE, rgba));
    let use_in_a_draw = |painter: &mut FramePainter, image: &Image| {
        painter.begin_frame().expect("the frame begins");
        let _ = painter
            .texture_cache_mut()
            .load_image(image)
            .expect("the image uploads");
        painter.finish_frame();
    };
    for image in [&first, &second, &third, &first] {
        use_in_a_draw(&mut painter, image);
    }
    let held = painter.memory_snapshot();
    assert_eq!(
        held.holder(MemoryHolderKind::Images),
        3 * image_bytes(IMAGE_SIDE),
        "precondition: three standalone images"
    );
    // One image over: the order takes exactly one.
    painter.memory_mut().set_explicit_budget(Some(
        held.total() - held.transient - image_bytes(IMAGE_SIDE) / 2,
    ));
    painter.begin_frame().expect("the frame begins");
    painter.finish_frame();

    let cache = painter.texture_cache_mut();
    let cached = [&first, &second, &third]
        .map(|image| cache.textures_contains_test(&TextureKey::from_image(image)));
    assert_eq!(
        cached,
        [true, false, true],
        "the second image, drawn longest ago, went alone"
    );
}

/// An atlas page is the cache's charge while it holds an image: an icon
/// alone charges its whole page, and the page's charge goes with it.
///
/// Red-check: leave the atlas pages out of `TextureCache::memory_bytes`,
/// and the icon charges nothing.
#[test]
fn an_atlas_page_is_in_the_accounting() {
    let (mut painter, _device, _queue) = painter();
    let icon = solid(8, [9, 9, 9, 255]);
    let page = painter
        .texture_cache_mut()
        .load_image(&icon)
        .expect("the icon uploads")
        .atlas_page();
    assert!(page.is_some(), "precondition: the icon is an atlas entry");
    assert_eq!(
        painter.memory_snapshot().holder(MemoryHolderKind::Images),
        image_bytes(2048),
        "the icon's 2048-texel page is charged whole"
    );

    painter.begin_frame().expect("the frame begins");
    painter.memory_mut().set_explicit_budget(Some(0));
    painter.finish_frame();
    assert!(
        !painter.texture_cache_mut().has_atlas_texture(),
        "precondition: the page went with its last entry"
    );
    assert_eq!(
        painter.memory_snapshot().holder(MemoryHolderKind::Images),
        0,
        "the page's charge went with it"
    );
}

/// A kept recording over an image evicted and placed again since is
/// recorded again, and draws the image: on an atlas page, whose old texels
/// another image took, and as a standalone texture uploaded anew.
///
/// Red-check: let `TextureCache::retain` check only that each key is
/// placed, and the recording splices rather than recording again.
#[test]
fn a_recording_over_an_image_placed_again_records_again_and_draws_it() {
    const RED: [u8; 4] = [255, 0, 0, 255];
    let rows = [("atlas", 8_u32), ("standalone", 300)];
    for (row, side) in rows {
        let (mut painter, device, queue) = painter();
        let (target, view) = target(&device);
        let image = solid(side, RED);
        let key = TextureKey::from_image(&image);
        let mut owner = SceneOwner::new();
        let mut canvas = Canvas::new();
        canvas.draw_image(image.clone(), Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
        let drawn = chunk(&mut owner, 0, canvas);
        publish(&mut owner, [drawn]);
        for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
            let _ = draw(&mut painter, &device, &target, &owner);
        }
        let counters = draw(&mut painter, &device, &target, &owner);
        assert_eq!(
            (counters.chunks_recorded, counters.recording_cache_hits),
            (0, 1),
            "{row}: precondition: the chunk's recording is kept"
        );

        // Between frames the image goes and comes back under a new
        // generation; on the atlas another image first takes its texels.
        let cache = painter.texture_cache_mut();
        let old_uv = cache.get(&key).expect("the image is cached").uv_rect;
        assert!(cache.evict_entry(&key), "{row}: the image is evicted");
        if row == "atlas" {
            let squatter = solid(side, [0, 255, 0, 255]);
            let squatter_uv = cache
                .load_image(&squatter)
                .expect("the other image uploads")
                .uv_rect;
            assert_eq!(
                squatter_uv, old_uv,
                "{row}: precondition: another image took the freed slot"
            );
        }
        let _ = cache.load_image(&image).expect("the image uploads again");

        crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLUE);
        let counters = draw(&mut painter, &device, &target, &owner);
        assert_eq!(
            (counters.chunks_recorded, counters.recording_cache_hits),
            (1, 0),
            "{row}: the recording over the old placement records again"
        );
        let pixels = crate::tests::support::readback_pixels(&device, &queue, &target, SIDE, SIDE);
        assert_eq!(
            pixels[(8 * SIDE + 8) as usize],
            RED,
            "{row}: the image draws from its new placement"
        );
    }
}
