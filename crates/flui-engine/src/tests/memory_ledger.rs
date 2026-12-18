//! The memory ledger read through `HeadlessRenderer` (ADR-0461): what a
//! pressure level leaves, an image charged at its own bytes, and the budget
//! held inside a frame.

use flui_foundation::MemoryHolderKind;
use flui_foundation::geometry::Rect;
use flui_foundation::memory::MemoryPressureLevel;
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{Image, ImagePixels, Paint},
    styling::Color,
};

use crate::tests::support::renderer_or_skip;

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
