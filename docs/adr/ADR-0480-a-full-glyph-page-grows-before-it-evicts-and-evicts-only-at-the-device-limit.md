# ADR-0480: A full glyph page grows before it evicts, and evicts only at the device limit

- **Status:** Superseded (2026-12-24)
- **Date:** 2026-12-17
- **Superseded-by:** [ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)
  for the whole record: a page is made of tiles that go whole, and gets smaller by moving them. The
  order "grow before evicting" stays, stated there.
- **Supersedes:**
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1's
  clause "An atlas entry ages by queue submission" for the glyph atlas only (the submission stamp
  and the immunity of every glyph used since the oldest shown slot's latest frame);
  [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md) the order a full page makes room in only
  (every slot the current frame has not used is evicted before the page grows).
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §9 (the kept recordings and their key);
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (one memory ledger, which charges the pages' growth and frees it whole; a recording that
  checks the generation of each glyph slot it names, so an eviction retires only the recordings
  that name an evicted glyph); [ADR-0122](ADR-0122-validated-glyph-image.md) (what the atlas accepts from the
  rasterizer)
- **Sources:** `google/skia@c496445d src/gpu/graphite/DrawAtlas.cpp` (`addRect` at lines
  237–321, `compact` at 330–473, `kPlotRecentlyUsedCount` at 231, `kAtlasRecentlyUsedCount` at
  235); [flutter/flutter#195743](https://github.com/flutter/flutter/issues/195743) (Impeller's
  glyph atlas growth)

## Context and problem statement

One `GpuContext` owns one painter, and its glyph atlas serves every window and offscreen slot
(ADR-0305 §1). Each page (`R8Unorm` masks, `Rgba8Unorm` colour glyphs and distance fields) is
packed by `etagere`'s bucketed shelf allocator, starts at 512 or 256 texels and doubles to the
device's limit, capped at 4096 (`MAX_GLYPH_PAGE_DIMENSION`), copying its texels from a CPU
shadow so a grow moves no glyph (`crates/flui-engine/src/resources/glyph_atlas.rs`). A frame is
recorded, its uploads written, its work submitted and the atlas frame closed before the next
frame of any slot starts (`FramePainter::finish_frame`).

ADR-0067 evicted every slot the current frame had not used before a full page grew. With one
atlas for every window, two windows whose glyphs fit a page apart and overflow it together evict
each other's glyphs on every frame. Every eviction also retires the kept recordings, of any
window, that name an evicted glyph: each holds the generation of every glyph slot it placed, and
its splice misses once one was evicted (ADR-0461 §3), so the same frames record those chunks and
rasterize those glyphs again. ADR-0305 §1's
submission stamp, which was to keep each shown window's glyphs immune, was never built. In what
order does a full page make room, so that windows sharing it neither evict each other's glyphs
nor retire each other's recordings while the page can still grow?

## Decision drivers

- An eviction costs a rasterization and every kept recording, of any window, that names the
  evicted glyph: room made without an eviction keeps them.
- FLUI draws on damage: a window's ordinary frame is partial and reaches only the glyphs inside
  its damage, and a window showing a still page draws nothing. A rule that needs each window's
  visible glyphs stamped every frame has no frame to stamp them in.
- Glyphs the current frame recorded are named by work not yet submitted and cannot move.
- One owner for the state that decides room: no record per window, per frame or per shown slot.
- Memory is bounded by the page cap, and the worst case is stated with what holds it.

## Considered options

1. Allocate, else grow to the device limit, else at the limit evict the least recently used
   glyphs an earlier frame drew, else drop the glyph for the frame (Skia's `addRect` order).
2. Evict every glyph the current frame has not used before growing (ADR-0067's rule).
3. Evict the glyphs no frame used in the last 128 frames, else grow, else at the limit evict
   the least recently used.
4. A stamp floor: every glyph used at or after the start of the oldest shown slot's latest frame
   is immune (ADR-0305 §1 as accepted).
5. The stamp floor, with the immune glyphs evicted once a page is at its limit.
6. Each shown slot keeps the glyphs its latest submitted frame drew, listed per slot.
7. Option 1, with a second page per kind before eviction at the limit (Skia's `maxPages`).

## Decision

Chosen option: 1, because it is the only option in which a page with room left to grow evicts
nothing, so windows sharing it keep their glyphs and their recordings whatever their damage, with
no state beyond the page's recency list and the recordings the open frame spliced.

`GlyphAtlas::allocate` places a new glyph on its page in this order:

1. in the free space the packer already has;
2. else in a grown page: `Page::grow` doubles it, up to `max_page_dimension(device)`, and every
   slot keeps its texels, so an instance recorded before the grow still samples its glyph and no
   recording is retired;
3. else, at the limit, in the room left by evicting, oldest first from the page's intrusive
   recency list, the slots whose `last_used` is below the current atlas frame
   (`evict_until_allocated(places, self.frame, wanted)`), retrying the packer after each;
4. else nowhere: the glyph is dropped for this frame, a `SlotLog` that is open records the drop,
   and the frame's recordings are not kept.

While both pages are below the limit nothing but a reset takes a glyph away, so
`GlyphAtlas::retain` answers for all of a kept recording's glyphs by comparing the pages'
`PageGeneration`, which a reset renews: a warm frame does no work per glyph in the atlas. It does
not stamp them either. It keeps the recording's shared list of glyphs until the frame ends, and
the grow that brings a page to the limit stamps the glyphs of every list before anything is
evicted (`GlyphAtlas::mark_retained`), so that frame may evict from there on and never a
glyph it drew. From the limit on `retain` checks and stamps each glyph by its place.

The atlas frame counter advances in `GlyphAtlas::end_frame`, which `FramePainter::memory_pass`
calls once per frame of any slot: a window frame, each pass of a window frame that presents
twice, an offscreen slot's frame, a headless capture, and a window frame that ends before it
draws (`GpuContext::draw_slot` runs the pass for it). The counter only separates the
frame being recorded from frames already submitted; no age is measured with it. A slot an earlier
frame drew can be evicted: its texels are rewritten by `queue.write_texture`, which wgpu runs at
the next submit, after every submission that read them.

### Consequences

- Good, because two windows whose glyphs overflow a page together and fit apart grow it once and
  evict nothing, and each keeps its kept recordings across the other's frames that miss.
- Good, because the rule needs no per-window state: a partial frame, an idle window, an
  offscreen slot and a window that presents twice all leave the page as it is.
- Good, because at the limit the drawing frame takes room from older glyphs, so its text goes
  missing only when its own glyphs or the page's fragmentation leave none.
- Bad, because a page keeps the size it reached until the memory ledger frees the pages' growth
  whole (ADR-0461 §3): when the engine's memory passes the budget and the order, oldest first,
  reaches the atlas's growth, which a `Moderate` notice runs down to half the budget, or at a
  `Critical` notice, which frees it whole. Below the budget nothing shrinks it; the Web host
  delivers no memory notice (the `memory-pressure` row of
  `crates/flui-native/platform-parity.toml`), and a headless renderer only the one its caller
  passes.
  The worst case at the 4096 cap is 160 MiB: 16 MiB of mask texture and its 16 MiB shadow, 64 MiB
  of colour texture and its 64 MiB shadow. The colour page's last grow, from 2048, also holds
  the old 16 MiB texture until the submissions that read it finish, the old 16 MiB shadow while
  it is copied, and wgpu's 16 MiB staging copy of the old square, as flutter#195743 records for
  Impeller's atlas. Compaction, which Skia's `compact` does, is not built
  ([ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md) §5).
- Bad, because at the limit eviction frees glyphs one at a time on a shelf allocator: shelves keep
  their heights while a later shelf holds a glyph the current frame drew, so evicting every
  earlier glyph can leave no shelf tall enough for a large one. The glyph is dropped, the
  evictions stand, and every kept recording that names an evicted glyph is retired. Skia evicts
  a whole plot, whose room is one rectangle.
- Bad, because two windows whose glyphs overflow even the largest page evict each other's glyphs,
  and with them the kept recordings that name those glyphs, on every frame (option 7 is
  deferred).
- Bad, because a font-source switch (`FramePainter::select_font_source`, ordinary text against a
  development scene plugin's lent scene) replaces the atlas for every window and retires every
  recording; a plugin window drawn beside ordinary windows does so on every alternation
  ([ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md) §6).
- Neutral, because the recency order a page brings to its limit dates a glyph by the last frame
  that recorded it, not the last that spliced it, save for the recordings the frame that filled
  the page had spliced by then: an idle window's
  text can go before text its neighbour no longer draws, and is recorded again when it shows.
- Neutral, because the image cache keeps ADR-0305 §1's clause, which it does not follow yet
  ([gaps](../gaps.md#accepted-adr-sections-not-built-yet)).

### Confirmation

- `gpu_context::shared_glyph_atlas_tests` on wgpu's no-op backend, through the window frames of `RasterBackend::render`:
  - `two_windows_whose_glyphs_overflow_a_page_together_grow_it_once_and_rasterize_each_glyph_once`:
    the first frame that needs room grows the page and evicts nothing; with option 2 it evicts.
  - `the_recordings_each_window_keeps_survive_the_other_windows_misses_below_the_page_limit`:
    after 200 frames of the other window, a window replays its kept recording across the other's
    misses; with option 2 or option 3 it records its frame again.
  - `at_the_page_limit_a_frame_evicts_older_glyphs_and_drops_only_what_its_own_glyphs_leave_no_room_for`:
    at the limit a frame evicts an earlier frame's glyphs and none of its own.
  - `a_window_frame_that_presents_twice_closes_an_atlas_frame_per_pass`.
- `resources::glyph_atlas::rasterizer_tests::at_the_limit_a_glyph_no_freed_shelf_fits_is_dropped_and_the_evictions_stand`
  holds the fragmentation consequence and its contrast, a held glyph on the first shelf.
- `gpu_context::shared_glyph_atlas_tests::at_the_page_limit_an_earlier_frames_pixels_keep_the_glyphs_a_later_frame_evicted`
  reads back, on the machine's adapter (lavapipe on CI), a slot whose glyphs the next slot's
  frame evicted before the GPU was known to have run the first, and finds the pixels of that
  frame drawn alone. It holds the adapter to wgpu's queue order; no other backend has run it.
- `resources::glyph_atlas::rasterizer_tests::a_recording_visits_its_glyphs_only_when_a_page_can_evict`
  holds that a splice looks at no glyph below the limit and at each from it on, and
  `the_frame_that_brings_a_page_to_its_limit_keeps_what_it_drew` holds the frame in between, a scope
  rewound in it and each page alone at its limit.

## Pros and cons of the options

### 1. Allocate, grow, evict at the limit, drop (chosen)

- Good, because below the limit no glyph is evicted and no recording is retired.
- Good, because the state that decides room is the page's packer and its recency list alone.
- Bad, because pages grow to the cap with every glyph any frame has drawn and stay there until
  the ledger frees their growth (the memory consequence above).

### 2. Evict every glyph the current frame has not used before growing

- Good, because a page grows only for one frame's glyphs.
- Bad, because two windows whose glyphs overflow a page together evict each other's glyphs on
  every frame, rasterize them again, and retire every kept recording that names them on every
  frame.

### 3. Evict what aged out (128 frames), else grow, else evict at the limit

- Good, because a page grows only for glyphs drawn in the last 128 frames of any slot.
- Bad, because an eviction retires every kept recording that names an aged glyph: once the page
  holds glyphs older than the threshold, a frame with a miss evicts them, and a window that shows
  them again after a pause records their chunks and rasterizes them again, where option 1 keeps
  both until the page is at its limit.
- Bad, because the threshold counts the frames of every slot: with k windows drawing at 120 Hz
  128 frames last 128 / (120 k) seconds, so a time bar holds for one window and no other.
- Bad, because freeing aged glyphs one at a time can make no room on a shelf allocator, and the
  page then grows as well.
- Bad, because the order is not Skia's: `addRect` grows before it evicts, and Skia ages plots
  only in `compact`, over 32 flushes (`kPlotRecentlyUsedCount`); its 128
  (`kAtlasRecentlyUsedCount`) counts an idle atlas, not a glyph.

### 4. A stamp floor over the oldest shown slot's latest frame

- Good, because it needs only one floor, not a record per window.
- Bad, because a shown window that does not draw freezes the floor: every glyph drawn after it
  stays immune, the other windows' pages grow to the limit and then drop their glyphs.

### 5. The stamp floor, with immune glyphs evicted at the limit

- Good, because no glyph is dropped for another window's immunity.
- Bad, because an idle shown window still grows every page to the limit, and "shown" needs an
  owner across hosts, occlusion and released surfaces.

### 6. A list per shown slot of its latest frame's glyphs

- Good, because a glyph a window stopped drawing is evictable at its next frame.
- Bad, because a partial frame lists only the glyphs inside its damage, so the rest of what the
  window shows is evicted.
- Bad, because each frame stamps every glyph of every other shown slot's list, a cost that grows
  with all windows' glyphs whether or not a page is full, and at the limit the other windows'
  lists make the drawing window drop its own glyphs.
- Bad, because a frame that presents twice and a font-source switch leave the lists naming the
  wrong frame or an atlas that no longer exists.

### 7. A second page per kind before eviction at the limit

- Good, because two windows whose glyphs overflow the largest page would stop evicting each other
  while both fit two pages.
- Bad, because it doubles the worst case to 320 MiB, and a `GlyphSlot` and each glyph instance
  carry a page index the glyph shaders read through a second binding or a texture array.
- Deferred: no measured scene overflows a 4096 page with two windows' glyphs; a run that does
  reopens it.

## More information

- Skia's `compact` ages a plot only over flushes in which the atlas was used, so a blinking
  cursor does not age out every glyph between blinks; counted that way, a page whose text stopped
  drawing does not age while no text draws and keeps its memory. The compaction FLUI owes weighs
  that ([ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md) §5).
- A kept recording checks the generation of each glyph slot it names (ADR-0461 §3, after Skia's
  plot generations), so an eviction retires only the recordings that name the evicted glyphs, and
  option 3's cost is a rasterization and those recordings.
- Revisit when a run shows two windows overflowing the largest page (option 7), or a device's
  memory where the 160 MiB worst case matters before a pressure notice arrives (compaction).
