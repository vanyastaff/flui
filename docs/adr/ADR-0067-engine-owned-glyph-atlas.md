# ADR-0067: Engine-owned glyph atlas

*Text is a batch of its draw segment. The engine rasterises glyphs through
a painting door and owns the atlas; glyphon and the shaped buffer on the
wire are gone.*

---

- **Status:** Implemented (2026-09-18)
- **Superseded-by:** [ADR-0122](ADR-0122-validated-glyph-image.md), only the
  producer/atlas byte-layout validation boundary; other decisions remain in force.
- **Amended by:** [ADR-0092](ADR-0092-per-realm-text-over-parley.md) (`GlyphKey` names a font
  blob and face, and the atlas rasterizes through `FontRasterizer` behind `GlyphRasterizer`)
- **Date:** 2026-09-18
- **Amended:** 2026-10-11 — original cosmic-text surfaces are identified as historical; ADR-0092 owns current neutral runs and font identity.
- **Amended:** 2026-11-03 — by
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1: one
  atlas per `GpuContext` serves every window.
- **Revised:** 2026-12-17 — the growth rule: a full page evicts the slots that aged out, else
  grows, and at the device limit evicts any slot the current frame has not used, where it evicted
  every such slot before growing; with one atlas serving every window, that rule made two windows
  that overflow a page together evict each other's glyphs on every frame (ADR-0305 §1 weighs the
  options).
- **Deciders:** @vanyastaff
- **Original scope (2026-09-18):** `flui_painting::{TextLayout::placed_glyphs, SharedFontSystem::rasterize, GlyphKey, PlacedGlyph, GlyphImage}`;
  `flui_engine::{resources::glyph_atlas, record::batches::text, GlyphInstance, DrawSegment::glyph_batch, Phase::Glyph}`.
  Completes [ADR-0065](ADR-0065-painting-owns-shaping-text-crosses-the-display-list-shaped.md)
  (which named this as its end state) and amends
  [ADR-0016](https://github.com/vanyastaff/flui/blob/6af2cf426809dbf8a33bbb415e904f0bfdc847c4/docs/adr/ADR-0016-unified-font-system-registration.md) (the glyphon↔cosmic-text
  version coupling is gone).

---

## Context

After ADR-0065 the engine rasterised through glyphon, and glyphon consumes
a `cosmic_text::Buffer`. Four costs followed, each verified in the tree on
2026-09-18:

1. **Text lived outside the Command IR.** Every other primitive is an
   instance in a `DrawSegment`; a paragraph was an entry in a side batch,
   and each segment carried a `text_start..text_end` range into it. Replay
   drew those ranges in a separate render pass per segment, tracked
   "claimed" ranges through opacity-layer recursion, and drew whatever was
   left — text captured by a filter's input or an advanced shape — in
   trailing "gap passes" over everything. The recorder sealed a segment at
   the head of every geometry method (`seal_text_tail`) to keep order.
2. **Text got less paint state than a rect.** glyphon's `TextArea` takes a
   scissor rectangle and a uniform scale: no per-instance SDF clip (a
   `ClipRRect` let labels through its rounded corners), no opacity on the
   record path, no transform beyond the origin.
3. **Colour was wrong on mid-tones.** glyphon's `ColorMode::Accurate`
   converts the text colour sRGB→linear in its vertex shader, assuming an
   sRGB surface. The engine draws in gamma space onto `Unorm` surfaces
   (`Renderer::select_surface_format`, Impeller parity), so `#808080` text
   rendered as `#373737`; black and white, being fixed points, hid it.
4. **A version pin and a leaked type.** `TextLayout::buffer()` put
   `cosmic_text::Buffer` on the crate surface, and glyphon's own cosmic-text
   dependency had to equal flui-painting's or the shared `FontSystem` type
   split (ADR-0016's accepted coupling).

The market: Skia (`SkTextBlob` → `GrTextBlobCache`), Impeller (`TextFrame`
→ `GlyphAtlas`), vello (`draw_glyphs`), GPUI (`ShapedRun` → its own atlas)
all put glyph runs on the wire and own the atlas in the renderer. Iced
carries `Arc<Buffer>` for the same reason FLUI did: glyphon.

## Decision

### Painting exposes glyphs and one rasterisation door

- `TextLayout::placed_glyphs(origin, scale) -> impl Iterator<Item = PlacedGlyph>`:
  each glyph in device pixels (`x` the raster origin column, `y` the
  baseline row, the paragraph's origin folded in, fractional position
  binned into the key), with its span colour when it has one.
- `GlyphKey`: opaque newtype over cosmic-text's cache key. `Copy + Eq +
  Hash`; stable for the process because the font database is append-only.
- `SharedFontSystem::rasterize(GlyphKey) -> Option<GlyphImage>`: the bitmap
  (bearings, size, `Mask` or `Color` content, texels), rasterised under the
  font lock with a scaler kept beside the database. Not cached there — the
  engine's atlas is the cache.
- `TextLayout::buffer()` is deleted; `Shaper::font_system()` is
  crate-private; the `FontSystem` re-export is gone. The engine names no
  cosmic-text type, and `the_engine_does_not_shape` pins both the source and
  the manifest.

**Amended by ADR-0092 §10 step 4.** The door is `flui_painting::glyphs`
now: runs of a `ShapedParagraph` place their glyphs
(`ShapedRun::placed_glyphs`), `GlyphKey` names a face by font blob id and face
index, and the engine's atlas is `GlyphAtlas<FontRasterizer>`, whose registry
holds the faces the runs carry. `TextLayout::placed_glyphs`,
`SharedFontSystem::rasterize` and the cosmic-text `GlyphKey` are gone, and
rasterization takes no font lock. The atlas, its pages and the upload guard
below are unchanged.

**Superseded in part by ADR-0122.** `GlyphImage` now establishes its byte-layout
invariant through a fallible constructor and exposes read-only accessors. The
engine consumes that invariant rather than repeating data-length validation.
Atlas placement, device limits and allocation lifetime remain
the engine's responsibility.

Originally rasterization sat behind painting's font-system door to keep
cosmic-text and its lock in one crate, the boundary retired ADR-0016 sought.
The current ADR-0416 contract uses neutral run faces and a rasterizer-owned registry,
outside shaping and without that font lock; it does not restore the old ambient door.

### The engine owns the atlas; glyphs are a batch of the segment

- `GlyphAtlas`: two pages — `R8Unorm` coverage masks, `Rgba8Unorm` colour
  bitmaps — packed by `etagere`'s bucketed shelf allocator, keyed by
  `GlyphKey` in an `FxHashMap`. A slot is stamped with the frame it was last
  used in, and `end_frame` advances the counter once per frame of any slot
  the atlas serves (ADR-0305 §1). A page with no room for a new glyph evicts,
  oldest first, the slots no frame used in the last `AGE_OUT_FRAMES` (128)
  frames; if that makes no room, the page grows (doubling to the device
  limit), its texels copied from its CPU copy to the positions they hold; at
  the limit it evicts, oldest first, any slot the current frame has not used,
  and drops the glyph for the frame only when the current frame's own glyphs
  fill the page. A page shrinks only when memory pressure resets the atlas.
- `DrawBatcher::draw_paragraph` records a `GlyphInstance` per inked glyph
  into `DrawSegment::glyph_batch` under the active scissor run, the SDF clip
  (`active_clip` interned into `ClipTable`), matching every other instanced
  family; a layer's opacity is applied to its group, not to a glyph. Glyphs fully outside the scissor are left out: at recording, or, for a
  chunk captured for the recording cache, where its recording is spliced, under
  the scissor it is entered with there (ADR-0306 §2).
- `Phase::Glyph` is the last phase, so a label on its background never
  seals; `flush_segment` draws the batch at the end of the instanced pass
  when nothing sits between the arcs and the glyphs, and in its own pass
  otherwise. The glyph shader samples the page named per instance; no
  colour conversion.
- Deleted: `text.rs` (`TextRenderer`, `TextPlacement`), the glyph ranges on
  `DrawSegment`, `seal_text_tail`/`claim_text_entry`, the claimed-text
  bookkeeping and gap passes in `replay` and `layer_offscreen`,
  `flui_engine::Error::{TextPrepare, TextRender}`, the glyphon dependency, and the
  `RUSTSEC-2026-0253` (`lru` via glyphon) ignore in `deny.toml`.

## Consequences

- **Faster.** `text_throughput` (40 shaped rows over striped backgrounds,
  record → encode → submit → wait, 1 950 glyphs): steady state 470 → 400 µs
  (−15%), cold rows 762 → 645 µs (−15%), measured on the reference machine
  against the glyphon build of the same bench. The win is one render pass
  per text-bearing segment instead of two; a first cut that opened its own
  glyph pass and `discard`ed transparent texels measured +25% and was
  fixed before landing.
- **Correct where glyphon was not:** a rounded clip rounds text
  (red without the SDF slot); mid-tone
  colours land as recorded (`glyph_colour_lands_as_recorded`, red under a
  linear conversion); text inside a filter input or advanced shape renders
  in that op's frame with the rest of its segment instead of over
  everything.
- A text-only opacity layer is non-empty by the ordinary `is_empty`
  predicate; `is_geometry_empty` is gone.
- **Transforms reach text.** Glyphs are rasterised at the CTM's
  `max_scale`; under a uniform CTM they snap to the device grid exactly as
  before, and under a rotated or anisotropic CTM each quad carries the
  CTM's linear part over that scale and is resampled (bilinear) into the
  transformed shape. The old "stretched uniformly by the larger axis" limit
  is gone.
- The engine gains one dependency (`etagere`, already in the lock through
  glyphon) and `rustc-hash`; it loses glyphon and, transitively, `lru 0.16`.

## Alternatives rejected

- **Rasterise in the engine with cosmic-text as an engine dependency.**
  Puts cosmic-text on two crates again and keeps a `&mut FontSystem` on the
  painting surface; the boundary argument above.
- **Keep glyphon and fix colour with `ColorMode::Web`.** Fixes fact 3 alone;
  leaves text outside the IR, without the SDF clip, with the version pin.
- **A per-glyph `Vec<u8>` on the wire (pre-rasterised).** The recorder would
  rasterise every frame it paints; the atlas exists so a glyph is
  rasterised once per (face, size, subpixel bin) for the life of the
  process.
- **Evict every slot the current frame has not used before growing.** A page
  grows only for one frame's glyphs, but two windows sharing the atlas whose
  glyphs overflow a page together evict each other's on every frame; ADR-0305
  §1 weighs this and the other rules for making room.
- **A separate glyph pass always.** Simpler flush; measured as the 25%
  regression.

## Replacement tests

`rasterized_glyphs_land_and_equal_keys_share_a_slot`
(`crates/flui-engine/src/resources/glyph_atlas.rs`); `glyph_colour_lands_as_recorded`
and the strengthened `the_engine_does_not_shape`
(`crates/flui-engine/src/tests/paragraph_readback.rs`). The
benchmark is `crates/flui-engine/benches/text_throughput.rs`.
