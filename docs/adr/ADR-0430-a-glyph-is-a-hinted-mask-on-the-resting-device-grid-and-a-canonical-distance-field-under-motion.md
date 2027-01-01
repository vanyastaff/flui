# ADR-0430: A glyph is a hinted mask on the resting device grid and a canonical distance field under motion

- **Status:** Implemented (2026-12-26)
- **Date:** 2026-12-10
- **Revised:** 2026-12-30 (§1: the size of a field)
- **Superseded-by:** [ADR-0471](ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  for §1 only (its sentence "A colour glyph keeps its colour image on either route": a colour
  glyph at rest on the device grid draws at its device size, ADR-0471 §2);
  [ADR-0620](ADR-0620-a-letter-of-thin-strokes-has-a-distance-field-as-fine-as-its-outline-takes.md)
  for §1 only (the size of a field: a letter of thin strokes has more than 48 texels an em)
- **Related:** [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (the motion each transform states and the `Ctm` grid the router reads),
  [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) (§3, the MSDF fields and the
  `GlyphKey` flag the field route asks for),
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (§4, the shaped runs the engine places)
- **Sources:** `google/skia` `chrome/m115` `src/text/gpu/SDFTControl.cpp` (`isSDFT`,
  `kLargeDFFontLimit = 162`, perspective admitted below the minimum); `linebender/vello`
  `vello_common` 0.0.7 `src/glyph.rs` (hinting only under a uniform scale with no vertical skew);
  `zed-industries/zed` `crates/gpui/src/text_system.rs` (`RenderGlyphParams`: font size, subpixel
  variant and scale factor in the raster key); Eric Lengyel, "A Decade of Slug"
  (terathon.com, 2026; the patent dedicated to the public domain on 2026-03-17) and JCGT 6(2),
  2017

## Context and problem statement

`DrawBatcher::draw_paragraph` (`crates/flui-engine/src/record/batches/text.rs`) chose a
paragraph's placement from the transform's linear part alone. A uniform linear part rasterized
every glyph as a hinted `R8Unorm` mask at `font_size × scale`; any other drew the glyph's
canonical MSDF slot at `MSDF_CANONICAL_SIZE` (48 texels per em) through the affine placement.
Two defects followed:

| Fact | Evidence on `main` at 4e1bd09 |
|---|---|
| A smooth uniform zoom of a 16 px label from 1.0x to 4.0x over 60 frames rasterized 216 glyphs after its second frame, three per frame: every frame was a new raster size | `a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place` run against the old `text.rs` (223 misses against 7) |
| The `GlyphSlotKind::Msdf` arm of the uniform placement was unreachable: `ShapedRun::placed_glyphs` keys every glyph with `msdf: false` | `crates/flui-painting/src/display_list/paragraph.rs`, `placed_glyphs` |
| A field glyph outside the scissor still cost an instance; only the mask placement culled | `outside_scissor` called from the uniform arm only |

ADR-0425 §2 made each transform state its `TransformMotion`, and §3 gave the engine one `Ctm` whose grid
is `Direct` only for a rest frame of translations and positive axis-aligned scales, a moving
translation carried in whole pixels. A moving scale or rotation, a rotated rest frame and a
projection all leave the grid `Off`. Which representation does a glyph take, and from what?

## Decision drivers

- A transform animation asks the atlas for nothing new after its first frame off the identity:
  no rasterization and no eviction, at any scale the motion passes through.
- Static text at the sizes an interface uses (up to 64 device pixels per em) keeps hinted masks
  on the device grid: a distance field softens stems at small sizes and has no hinting.
- The decision is a function of state the engine already owns (the `Ctm`), not a heuristic over
  frame history: ADR-0425 §7 gives the motion one owner per level.
- One atlas key per glyph and face for every field placement, so memory does not grow with the
  number of scales a session shows.
- No new pipeline or shader: the field path and its sampling exist (ADR-0413 §3).

## Considered options

1. Route by the `Ctm`'s grid and the run's device size (chosen).
2. Masks at the device size on every frame, the old uniform placement (GPUI and Zed key a raster
   by font size, subpixel variant and scale factor).
3. Masks in power-of-two scale buckets, drawn scaled between buckets.
4. Route by device size alone, Skia's `isSDFT`: distance fields from 162 px per em or under a
   perspective matrix.
5. Glyphs drawn from their curves per pixel with no atlas (Slug), or as paths rasterized each
   frame with hinting only under a uniform scale (Vello).

## Decision

Chosen option: 1, because it is the only one that holds all drivers: the motion that ADR-0425
already carries decides the representation, so a zoom never changes a key and a label at rest
keeps its hinted masks.

### §1 The router

```rust
// flui-engine, crate-private: record/batches/text/route.rs
pub(super) const MASK_MAX_DEVICE_SIZE: f32 = 64.0;
pub(super) enum GlyphRoute {
    Grid { scale: f32, whole: (f64, f64), offset: (f64, f64) },
    Field { linear: [f32; 4], origin: [f32; 2] },
}
impl ParagraphRoute {
    pub(super) fn of(state: &GpuStateStack, position: Point<f64>) -> Self;
    pub(super) fn for_run(&self, font_size: f32) -> GlyphRoute;
}
```

A run takes `Grid` when the `Ctm` has a `PixelFrame` (its grid is `Direct`: at rest, or moving
only by translations it carries in whole pixels) whose two scales agree, and the run's device
size `font_size × scale` is at most `MASK_MAX_DEVICE_SIZE`. Its glyphs are hinted masks at that
size rounded to `GlyphKey::SIZE_STEP`, placed by
`placed_glyphs` from the frame's whole pixels and the rest frame's fraction, the bits the
recording key uses (ADR-0425 §3). Every other run takes `Field`: a moving scale, rotation or
skew, a rotation, skew, reflection or non-uniform scale at rest, a projection, or a device size
above 64. Its glyphs are MSDF slots, one each, of 48 texels per em or, for a letter of thin strokes, two or four
times as fine (ADR-0620 §1), one key per face, glyph, variation and
synthesis whatever the transform, placed by the linear part about the paragraph's device origin.
A colour glyph keeps its colour image on either route. A paragraph decides per run, so a heading
and its caption under one transform can take different routes.

The identity is on the grid: a moving matrix that samples the identity is a translation by zero
(ADR-0425 §3), so a zoom's first frame draws masks and its second places the fields.

### §2 Field glyphs are culled at the scissor

A field glyph whose quad, mapped by the run's linear part and rounded outward to device pixels,
shares no pixel with the active scissor records no instance, as a grid glyph outside it does not.
A quad with a non-finite corner is not culled and records as before.

### §3 At rest again

When a motion ends at a transform the grid admits, the next frame draws masks: a glyph's row and
column can land up to one device pixel from where the field placed it (ADR-0425 §7). A motion that
ends off the grid keeps its fields, and nothing moves.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Atlas misses during a 60-frame zoom 1.0x to 4.0x, uniform and sheared, after its second frame | 0 misses, 0 evictions | `a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place`, `an_affine_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place` (`crates/flui-engine/src/tests/text_zoom_readback.rs`) |
| Ink box of the last moving frame against the settled frame | within 1 device pixel on each edge | the same tests |
| Route per transform and size | as §1, six rows | `each_run_takes_the_route_its_transform_and_size_give_it` (`crates/flui-engine/src/painter/tests/glyph_route.rs`) |
| Field glyphs outside the scissor | 0 instances | `a_field_glyph_outside_the_scissor_records_no_instance` |

### Consequences

- Good, because a zoom, a spin and a card flip cost the atlas one slot per glyph for their whole
  run, and the atlas never evicts the masks other text holds to make room for scale steps.
- Good, because the dead `Msdf` arm of the grid placement is gone: a grid key can only produce a
  mask or a colour image.
- Bad, because small text under a moving scale is a minified 48-texel field: softer than a hinted
  mask until the motion rests, as in Chrome while a pinch zoom runs.
- Bad, because static text above 64 px per em is unhinted. At that size a hinted stem differs from
  an unhinted one by less than a device pixel's coverage.
- Neutral, because a motion that ends at a grid transform changes representation once, which
  ADR-0425 §7 already allows for the row placement.

### Confirmation

The four tests in Targets, each failing against the old `text.rs`: the zoom test counts the
atlas's misses and evictions (`GlyphAtlas::churn`, test builds only), the route table reads the
recorded instances' page and linear part, and the cull test records a rotated paragraph inside,
outside and without a scissor.

## Pros and cons of the options

### 1. Route by the `Ctm`'s grid and device size (chosen)

- Good, because the inputs are the motion and the rest frame ADR-0425 already maintains.
- Good, because it bounds the atlas to one field slot per glyph for every transform off the grid.
- Bad, because a representation change at rest can move a row by a pixel.

### 2. Masks at the device size on every frame

- Good, because every frame is as sharp as a static frame.
- Bad, because every frame of a zoom is a new key: 216 rasterizations in the 60-frame zoom above,
  and evictions once the page fills. GPUI's `RenderGlyphParams` carries the same cost.

### 3. Masks in power-of-two buckets

- Good, because misses are bounded by the number of buckets crossed.
- Bad, because a mask scaled up to twice its raster size blurs, and each bucket still misses on
  the frame it is entered; a rotation still needs another path.

### 4. Route by device size alone

- Good, because it is stateless and Skia has shipped it for a decade.
- Bad, because a label animated from 16 to 64 px stays below every threshold and re-rasterizes on
  each frame, the defect this record removes; Skia's threshold of 162 px reflects mask quality,
  not motion.

### 5. Curves per pixel (Slug), or paths each frame (Vello)

- Good, because neither has an atlas to miss: any scale and any projection is exact. Slug is free
  to implement since its patent was dedicated to the public domain in March 2026.
- Bad, because both need a new pipeline: Slug a per-glyph band structure and a curve-evaluation
  fragment shader, Vello a compute rasterizer FLUI does not have; hinting at small sizes is lost
  either way. Slug is the candidate to replace the field route if fields prove too soft:
  a field follows a glyph's outline to 0.05 of a canonical texel (ADR-0620), half a pixel at 480 px.

## More information

- A projected card (`CardScene3d`) draws its text into a picture's texture first, by this record's field
  route, at the density
  [ADR-0543](ADR-0543-a-3d-cards-picture-is-rasterised-for-the-part-the-camera-shows-at-the-density-it-shows-it.md)
  gives it.
