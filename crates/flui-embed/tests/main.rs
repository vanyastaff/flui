//! `flui-embed`'s tests: an application's own loop, played by the test.

mod at_rest;
mod frames;
mod landing;
mod loop_time;
mod painter;
mod support;
mod surroundings;
mod tracks;

/// Counts what the test's own thread asks of the heap (`at_rest`).
#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

static_assertions::assert_not_impl_any!(flui_embed::EmbeddedUi: Send, Sync);
static_assertions::assert_impl_all!(flui_embed::EmbeddedFrame: Send);
static_assertions::assert_impl_all!(flui_embed::PaintLink: Send);
static_assertions::assert_not_impl_any!(flui_embed::EmbeddedPainter: Send, Sync);
