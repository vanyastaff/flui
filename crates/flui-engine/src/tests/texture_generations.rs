//! The texture cache and the glyph atlas under the memory ledger
//! (ADR-0461 §3), read through [`RetainedCapture`]: an eviction leaves the
//! recording cache's epoch, and a kept recording over an image or glyph
//! evicted or placed again since is recorded again rather than drawn from a
//! freed or reused texture.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{MemoryHolderKind, RenderId};
use flui_layer::{
    BoundaryContent, Chunk, DamageRegion, FullReason, Scene, SceneOp, SceneOwner, SurfaceKey,
};
use flui_painting::{
    Canvas,
    paint::{Image, Paint},
    styling::Color,
};

use crate::frame::protocol::RasterCounters;
use crate::record::cache::admission::DRAWS_TO_ADMIT;
use crate::resources::texture_cache::TextureKey;
use crate::tests::retained_capture::RetainedCapture;

const SIDE: u32 = 64;
const RED: [u8; 4] = [255, 0, 0, 255];

/// The bytes of one `side`-square RGBA8 image.
fn image_bytes(side: u32) -> u64 {
    u64::from(side) * u64::from(side) * 4
}

fn solid(side: u32, rgba: [u8; 4]) -> Image {
    Image::from_rgba8(side, side, rgba.repeat((side * side) as usize))
}

fn capture() -> Option<RetainedCapture> {
    let renderer = crate::tests::support::renderer_or_skip()?;
    Some(renderer.retained_capture((SIDE, SIDE)).expect("capture"))
}

/// A chunk at `ordinal` drawing `canvas`, under a content version of its own.
fn chunk(owner: &mut SceneOwner, ordinal: u32, canvas: Canvas) -> Arc<Chunk> {
    let version = owner
        .writer()
        .next_content_version()
        .expect("a content version");
    Arc::new(Chunk::new(
        RenderId::new(2),
        ordinal,
        version,
        canvas.finish(),
    ))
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
        .apply(SurfaceKey::new(
            (SIDE, SIDE),
            flui_foundation::SurfaceGeneration::ZERO,
        ))
        .expect("the scene applies");
}

/// One full frame of `owner`'s scene: what it recorded and replayed.
fn full_frame(capture: &mut RetainedCapture, owner: &SceneOwner) -> RasterCounters {
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the frame renders");
    capture.counters()
}

fn recorded_and_hit(counters: &RasterCounters) -> (u64, u64) {
    (counters.chunks_recorded, counters.recording_cache_hits)
}

/// An image animated over 60 frames, under a budget its frames exceed,
/// leaves the recording cache's other entries: each frame evicts the image
/// the frame before drew and still replays every static chunk.
///
/// Red-check: advance the recording epoch in `FramePainter::follow_eviction` when
/// the texture cache lost a placement, and every frame records the static chunks
/// again.
/// ```diff
/// src/painter/memory.rs
///                  .retain_placed_image_bindings(self.resources.texture_cache());
/// +            self.recording_cache.advance_epoch();
/// ```
#[test]
fn an_image_animated_over_a_full_budget_keeps_the_other_recordings() {
    const STATIC: u32 = 8;
    const FRAMES: usize = 60;
    const ANIMATED_SIDE: u32 = 300;
    let Some(mut capture) = capture() else {
        return;
    };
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
    let frame = |capture: &mut RetainedCapture, owner: &mut SceneOwner, shade: u8| {
        let image = solid(ANIMATED_SIDE, [shade, 0, 0, 255]);
        let mut canvas = Canvas::new();
        canvas.draw_image(image.clone(), Rect::from_xywh(0.0, 16.0, 32.0, 32.0), None);
        let animated = chunk(owner, STATIC, canvas);
        publish(owner, statics.iter().cloned().chain([animated]));
        (full_frame(capture, owner), image)
    };

    // The frames that admit the static chunks, then one that replays them.
    let mut shade = 0_u8;
    let mut previous = None;
    for _ in 0..=DRAWS_TO_ADMIT {
        shade = shade.wrapping_add(1);
        let (_, image) = frame(&mut capture, &mut owner, shade);
        previous = Some(image);
    }
    let (kept, _) = capture.recording_cache_work();
    assert!(
        kept >= STATIC as usize,
        "precondition: every static chunk is kept ({kept})"
    );
    let held = capture.painter_mut().memory_snapshot();
    let others = held
        .total()
        .saturating_sub(held.transient)
        .saturating_sub(held.holder(MemoryHolderKind::Images));
    // Room for everything else and one and a half animated images: each
    // frame's new image puts the whole over it.
    let image = image_bytes(ANIMATED_SIDE);
    capture.set_memory_budget(others + image + image / 2);

    for index in 0..FRAMES {
        shade = shade.wrapping_add(1);
        let (counters, image) = frame(&mut capture, &mut owner, shade);
        assert_eq!(
            recorded_and_hit(&counters),
            (1, u64::from(STATIC)),
            "frame {index}: the animated chunk records, every static one replays"
        );
        assert_eq!(
            capture.recording_cache_work().0,
            kept,
            "frame {index}: the kept recordings stay"
        );
        let evicted = previous.replace(image).expect("an earlier frame's image");
        assert!(
            !capture
                .painter_mut()
                .texture_cache_mut()
                .textures_contains_test(&TextureKey::from_image(&evicted)),
            "frame {index}: the budget evicted the image the frame before drew"
        );
    }
}

/// The ledger's order evicts the image no frame drew longest first: not the
/// one drawn first, which a later frame drew again.
///
/// Red-check: let `TextureCache::evict` take every entry older than the current
/// draw, newest first, rather than those before the tick the order names, and the
/// image drawn last goes. Either half alone keeps the order: the ledger names the
/// oldest tick, and the cache sorts its candidates.
/// ```diff
/// src/resources/texture_cache.rs
/// -            .filter(|(_, t)| t.last_used < before)
/// +            .filter(|(_, t)| t.last_used < self.now)
/// @@
/// -        stale.sort_short_by_key(|(tick, _)| *tick);
/// +        stale.sort_short_by_key(|(tick, _)| std::cmp::Reverse(*tick));
/// ```
#[test]
fn the_image_not_drawn_longest_is_evicted_first() {
    const IMAGE_SIDE: u32 = 300;
    let Some(mut capture) = capture() else {
        return;
    };
    let [first, second, third] =
        [[1, 0, 0, 255], [0, 1, 0, 255], [0, 0, 1, 255]].map(|rgba| solid(IMAGE_SIDE, rgba));
    let mut owner = SceneOwner::new();
    let mut draw = |capture: &mut RetainedCapture, image: Option<&Image>| {
        let mut canvas = Canvas::new();
        if let Some(image) = image {
            canvas.draw_image(image.clone(), Rect::from_xywh(0.0, 0.0, 32.0, 32.0), None);
        }
        let drawn = chunk(&mut owner, 0, canvas);
        publish(&mut owner, [drawn]);
        let _ = full_frame(capture, &owner);
    };
    for image in [&first, &second, &third, &first] {
        draw(&mut capture, Some(image));
    }
    let held = capture.painter_mut().memory_snapshot();
    assert_eq!(
        held.holder(MemoryHolderKind::Images),
        3 * image_bytes(IMAGE_SIDE),
        "precondition: three standalone images"
    );
    // One image over: the order takes exactly one.
    capture.set_memory_budget(held.total() - held.transient - image_bytes(IMAGE_SIDE) / 2);
    draw(&mut capture, None);

    let cache = capture.painter_mut().texture_cache_mut();
    let cached = [&first, &second, &third]
        .map(|image| cache.textures_contains_test(&TextureKey::from_image(image)));
    assert_eq!(
        cached,
        [true, false, true],
        "the second image, drawn longest ago, went alone"
    );
}

/// An atlas page is the cache's charge while it holds an image: an icon
/// alone charges its whole page. When the budget evicts the icon the page
/// goes, with its charge and the replay's shared bind group over it.
///
/// Red-check: leave the atlas pages out of `TextureCache::memory_bytes`, and the
/// icon charges nothing; drop the page step from
/// `ImageBindGroupCache::retain_placed`, and the evicted page's bind group stays.
/// ```diff
/// src/resources/texture_cache.rs
/// -        self.standalone_bytes.saturating_add(self.atlas_bytes)
/// +        self.standalone_bytes
/// ```
/// ```diff
/// src/replay/flush.rs
/// -        self.atlas_pages.retain(|page, _| cache.holds_page(*page));
/// ```
#[test]
fn an_atlas_page_is_in_the_accounting_and_its_binding_goes_with_it() {
    let Some(mut capture) = capture() else {
        return;
    };
    let icon = solid(8, [9, 9, 9, 255]);
    let mut owner = SceneOwner::new();
    let mut canvas = Canvas::new();
    canvas.draw_image(icon.clone(), Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
    let drawn = chunk(&mut owner, 0, canvas);
    publish(&mut owner, [drawn]);
    let _ = full_frame(&mut capture, &owner);

    let painter = capture.painter_mut();
    let page = painter
        .texture_cache_mut()
        .get(&TextureKey::from_image(&icon))
        .expect("the icon is cached")
        .atlas_page_generation();
    assert!(page.is_some(), "precondition: the icon is an atlas entry");
    assert_eq!(
        painter.memory_snapshot().holder(MemoryHolderKind::Images),
        image_bytes(2048),
        "the icon's 2048-texel page is charged whole"
    );
    assert_eq!(
        painter.cached_atlas_page_bind_group_count(),
        1,
        "precondition: the page's shared bind group"
    );

    capture.set_memory_budget(0);
    publish(&mut owner, []);
    let _ = full_frame(&mut capture, &owner);
    let painter = capture.painter_mut();
    assert!(
        !painter.texture_cache_mut().has_atlas_texture(),
        "precondition: the page went with its last entry"
    );
    // The ledger keeps counting the page until the submissions that read it
    // complete; the cache's own charge goes now.
    assert_eq!(
        painter.texture_cache_mut().memory_bytes(),
        0,
        "the page's charge went with it"
    );
    assert_eq!(
        painter.cached_atlas_page_bind_group_count(),
        0,
        "and so did the bind group over its texture"
    );
}

/// A kept recording over an image evicted and placed again since is
/// recorded again, and draws the image: on an atlas page, whose old texels
/// another image took, and as a standalone texture uploaded anew.
///
/// Red-check: let `TextureCache::retain` check only that each key is placed, and
/// the recording replays rather than recording again.
/// ```diff
/// src/resources/texture_cache.rs
/// -                .filter(|cached| cached.generation == generation)
/// ```
#[test]
fn a_recording_over_an_image_placed_again_records_again_and_draws_it() {
    for (row, side) in [("atlas", 8_u32), ("standalone", 300)] {
        let Some(mut capture) = capture() else {
            return;
        };
        let image = solid(side, RED);
        let key = TextureKey::from_image(&image);
        let mut owner = SceneOwner::new();
        let mut canvas = Canvas::new();
        canvas.draw_image(image.clone(), Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
        let drawn = chunk(&mut owner, 0, canvas);
        publish(&mut owner, [drawn]);
        for _ in 0..DRAWS_TO_ADMIT {
            let _ = full_frame(&mut capture, &owner);
        }
        assert_eq!(
            recorded_and_hit(&full_frame(&mut capture, &owner)),
            (0, 1),
            "{row}: precondition: the chunk's recording is kept"
        );

        // Between frames the image goes and comes back under a new
        // generation; on the atlas another image first takes its texels.
        let cache = capture.painter_mut().texture_cache_mut();
        let old_uv = cache.get(&key).expect("the image is cached").uv_rect;
        assert!(cache.evict_entry(&key), "{row}: the image is evicted");
        if row == "atlas" {
            let squatter_uv = cache
                .load_image(&solid(side, [0, 255, 0, 255]))
                .expect("the other image uploads")
                .uv_rect;
            assert_eq!(
                squatter_uv, old_uv,
                "{row}: precondition: another image took the freed slot"
            );
        }
        let _ = cache.load_image(&image).expect("the image uploads again");

        assert_eq!(
            recorded_and_hit(&full_frame(&mut capture, &owner)),
            (1, 0),
            "{row}: the recording over the old placement records again"
        );
        let pixels = capture.read_rgba().expect("readback");
        let at = ((8 * SIDE + 8) * 4) as usize;
        assert_eq!(
            pixels[at..at + 4],
            RED,
            "{row}: the image draws from its new placement"
        );
    }
}

/// A kept text recording records again at its splice once its glyphs left
/// the atlas: evicted, or placed again at other texels by a chunk drawn
/// before it, under a new generation. Either way the frame draws what a
/// fresh renderer draws.
///
/// Red-check: splice in `FramePainter::begin_chunk` whatever `GlyphAtlas::retain`
/// answers, and the recording replays the old texels.
/// ```diff
/// src/painter/chunk_scope.rs
/// -                && self.glyph_atlas.retain(recording.glyph_placements())
/// +                && (self.glyph_atlas.retain(recording.glyph_placements()) || true)
/// ```
#[test]
fn a_text_recording_records_again_once_its_glyphs_were_evicted_or_placed_again() {
    let word = |canvas: &mut Canvas, top: f64| {
        super::version_readback::paint_text(canvas, "Kept", Offset::new(4.0, top));
    };
    for (row, placed_again_first) in [("evicted", false), ("placed again", true)] {
        let Some(mut capture) = capture() else {
            return;
        };
        let mut owner = SceneOwner::new();
        let mut canvas = Canvas::new();
        word(&mut canvas, 4.0);
        let kept = chunk(&mut owner, 1, canvas);
        // A chunk before it that changes every frame, drawing the same word
        // elsewhere: it places the glyphs again before the kept one splices.
        let frame = |capture: &mut RetainedCapture, owner: &mut SceneOwner| {
            let mut chunks = Vec::new();
            if placed_again_first {
                let mut canvas = Canvas::new();
                word(&mut canvas, 34.0);
                chunks.push(chunk(owner, 0, canvas));
            }
            chunks.push(Arc::clone(&kept));
            publish(owner, chunks);
            full_frame(capture, owner)
        };
        let changing = u64::from(placed_again_first);
        for _ in 0..DRAWS_TO_ADMIT {
            let _ = frame(&mut capture, &mut owner);
        }
        assert_eq!(
            recorded_and_hit(&frame(&mut capture, &mut owner)),
            (changing, 1),
            "{row}: precondition: the text's recording is kept"
        );

        capture.painter_mut().reset_glyph_atlas();
        assert_eq!(
            recorded_and_hit(&frame(&mut capture, &mut owner)),
            (changing + 1, 0),
            "{row}: the text records again"
        );
        let drawn = capture.read_rgba().expect("readback");

        let Some(mut fresh) = self::capture() else {
            return;
        };
        let _ = full_frame(&mut fresh, &owner);
        assert_eq!(
            drawn,
            fresh.read_rgba().expect("readback"),
            "{row}: the frame draws what a fresh renderer draws"
        );
    }
}

/// The replay takes an image's texture only at the generation its draw was
/// recorded against: another placement of the same image answers nothing.
///
/// Red-check: drop the generation filter from `TextureCache::get_at`, and the old
/// generation answers the new placement.
/// ```diff
/// src/resources/texture_cache.rs
/// -            .filter(|cached| cached.generation == generation)?;
/// +            .filter(|_| true)?;
/// ```
#[test]
fn a_draw_of_another_placement_takes_no_texture() {
    let Some(mut capture) = capture() else {
        return;
    };
    let image = solid(300, RED);
    let key = TextureKey::from_image(&image);
    let cache = capture.painter_mut().texture_cache_mut();
    let first = cache
        .load_image(&image)
        .expect("the image uploads")
        .generation;
    assert!(
        cache.evict_entry(&key),
        "precondition: the image is evicted"
    );
    let again = cache
        .load_image(&image)
        .expect("the image uploads again")
        .generation;
    assert_ne!(first, again, "precondition: a new placement");
    assert!(
        cache.get_at(&key, first).is_none(),
        "the first placement's draw takes no texture"
    );
    assert!(cache.get_at(&key, again).is_some());
}

/// An atlas page whose last entry was evicted is released on its own, with its
/// 16 MiB charge and its shared bind group, even while another atlas page
/// keeps a live entry.
///
/// Red-check: release an atlas page only when no atlas entry remains on any page,
/// and the emptied first page stays charged.
/// ```diff
/// src/resources/texture_cache.rs
///          self.atlas_full[levels as usize] = false;
/// -        if self.atlas_pages[page_idx].is_empty() {
/// +        if self.atlas_pages.iter().all(TextureAtlas::is_empty) {
/// ```
#[test]
fn an_emptied_atlas_page_is_released_individually_while_another_page_keeps_live_entries() {
    const ENTRY_SIDE: u32 = 256;
    const FIRST_PAGE_SLOTS: usize = 49;
    const GREEN: [u8; 4] = [0, 255, 0, 255];

    let Some(mut capture) = capture() else {
        return;
    };
    let first_page_images: Vec<Image> = (0..FIRST_PAGE_SLOTS)
        .map(|idx| solid(ENTRY_SIDE, [(idx as u8).saturating_add(1), 10, 20, 255]))
        .collect();
    let second_page_image = solid(ENTRY_SIDE, GREEN);

    let mut owner = SceneOwner::new();
    let mut first_canvas = Canvas::new();
    for image in &first_page_images {
        first_canvas.draw_image(image.clone(), Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
    }
    let first_chunk = chunk(&mut owner, 0, first_canvas);
    publish(&mut owner, [first_chunk]);
    let _ = full_frame(&mut capture, &owner);

    let first_page_gen = capture
        .painter_mut()
        .texture_cache_mut()
        .get(&TextureKey::from_image(&first_page_images[0]))
        .expect("first page image is cached")
        .atlas_page_generation()
        .expect("256x256 image packs into atlas page 0");
    assert_eq!(
        capture.painter_mut().texture_cache_mut().memory_bytes(),
        image_bytes(2048),
        "precondition: 49 256x256 entries fill one 2048x2048 atlas page"
    );

    let mut second_canvas = Canvas::new();
    second_canvas.draw_image(
        second_page_image.clone(),
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        None,
    );
    let second_chunk = chunk(&mut owner, 0, second_canvas);
    publish(&mut owner, [second_chunk]);
    let _ = full_frame(&mut capture, &owner);

    let second_page_gen = capture
        .painter_mut()
        .texture_cache_mut()
        .get(&TextureKey::from_image(&second_page_image))
        .expect("second page image is cached")
        .atlas_page_generation()
        .expect("50th 256x256 image spills onto atlas page 1");
    assert_ne!(
        first_page_gen, second_page_gen,
        "precondition: two distinct atlas pages"
    );
    assert_eq!(
        capture.painter_mut().texture_cache_mut().memory_bytes(),
        2 * image_bytes(2048),
        "precondition: two 2048x2048 atlas pages are charged"
    );
    assert_eq!(
        capture.painter_mut().cached_atlas_page_bind_group_count(),
        2,
        "precondition: both atlas pages have cached bind groups"
    );

    // Lower the budget so one 16 MiB page has to leave; the next frame draws
    // only the second page's image, making it immune at the current tick while
    // every entry on the first page is from an older draw.
    let held = capture.painter_mut().memory_snapshot();
    capture.set_memory_budget(held.total() - held.transient - image_bytes(2048) / 2);
    let mut keep_canvas = Canvas::new();
    keep_canvas.draw_image(
        second_page_image.clone(),
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        None,
    );
    let keep_chunk = chunk(&mut owner, 0, keep_canvas);
    publish(&mut owner, [keep_chunk]);
    let _ = full_frame(&mut capture, &owner);

    let painter = capture.painter_mut();
    assert_eq!(
        painter.texture_cache_mut().memory_bytes(),
        image_bytes(2048),
        "the emptied first page went on its own while the second page stayed"
    );
    assert_eq!(
        painter.cached_atlas_page_bind_group_count(),
        1,
        "the emptied first page's bind group went with it"
    );
    assert_eq!(
        painter
            .texture_cache_mut()
            .get(&TextureKey::from_image(&second_page_image))
            .expect("the second page's image stays cached")
            .atlas_page_generation(),
        Some(second_page_gen),
        "the second page keeps its placement generation"
    );
    let pixels = capture.read_rgba().expect("readback");
    let at = ((8 * SIDE + 8) * 4) as usize;
    assert_eq!(pixels[at..at + 4], GREEN);
}

/// An image upload that would take the ledger past the hard limit is refused
/// before `create_texture`, leaves the cache clean, and uploads once the
/// budget rises.
///
/// Red-check: upload a standalone image without asking the ledger, and the frame
/// allocates the texture past the hard limit instead of returning
/// `Error::PreparedResourceLimit`.
/// ```diff
/// src/resources/texture_cache.rs
/// -        admit_ledger(ledger, "standalone image texture bytes", total_admit as u64)?;
/// ```
#[test]
fn texture_cache_refuses_upload_past_hard_limit_without_corrupting_cache() {
    let Some(mut capture) = capture() else {
        return;
    };
    // A 64 KiB budget sets a 256 KiB hard limit, smaller than a 300x300 RGBA8
    // standalone image (360_000 bytes) and larger than the 64x64 target's own
    // foreground work.
    capture.set_memory_budget(64 * 1024);
    let image = solid(300, RED);
    let key = TextureKey::from_image(&image);

    let mut owner = SceneOwner::new();
    let mut canvas = Canvas::new();
    canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
    let drawn = chunk(&mut owner, 0, canvas);
    publish(&mut owner, [drawn]);

    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    let refused = capture.render_scene(&Scene::from_version(owner.current().clone()));
    assert!(
        matches!(
            refused,
            Err(crate::error::Error::PreparedResourceLimit {
                resource: "standalone image texture bytes",
                ..
            })
        ),
        "expected hard-limit refusal before create_texture, got {refused:?}"
    );
    let cache = capture.painter_mut().texture_cache_mut();
    assert!(
        !cache.textures_contains_test(&key),
        "refused upload leaves no partial entry in the cache"
    );
    assert_eq!(cache.memory_bytes(), 0);

    // Raising the budget lets the next frame upload and draw the same image.
    capture.set_memory_budget(16 * 1024 * 1024);
    let _ = full_frame(&mut capture, &owner);
    assert!(
        capture
            .painter_mut()
            .texture_cache_mut()
            .textures_contains_test(&key),
        "raising the budget admits and caches the image"
    );
    let pixels = capture.read_rgba().expect("readback");
    let at = ((8 * SIDE + 8) * 4) as usize;
    assert_eq!(pixels[at..at + 4], RED);
}
