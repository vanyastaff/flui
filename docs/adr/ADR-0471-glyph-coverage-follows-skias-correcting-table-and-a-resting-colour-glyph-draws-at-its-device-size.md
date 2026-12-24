# ADR-0471: Glyph coverage follows Skia's correcting table, and a resting colour glyph draws at its device size

- **Status:** Accepted (2026-12-18)
- **Date:** 2026-12-16
- **Supersedes:** [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  §1 only (its sentence "A colour glyph keeps its colour image on either route", for a colour glyph
  at rest on the device grid, §2 below). ADR-0430's router, its motion rule and its targets stay.
- **Related:** [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) (the rasteriser),
  [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md) (the atlas),
  [ADR-0256](ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md) §3 and
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (blending in sRGB encoding; `Color` channels may lie outside `0.0..=1.0`)
- **Revised:** 2026-12-18: accepted with its code; the record states the row lookup, the typed
  page, the pre-raster cull by the image's own box, the size an oversized image is drawn at and
  the counter as built.
- **Revised:** 2026-12-24: the glyph pipeline of ADR-0509, which draws a text in a gradient, applies the
  correction to the gradient's colour, and the page lane has a bit for its quads.

## Context and problem statement

Before this record:

| Fact | Evidence |
|---|---|
| A mask glyph's coverage became alpha unchanged, in both glyph shaders | `glyph_instanced.wgsl` and `glyph_compact_z.wgsl`, `fs_main` |
| Blending runs in sRGB encoding | ADR-0256 §3 |
| A distance-field glyph's coverage is an analytic ramp with an edge bias, and no luminance term | `glyph_instanced.wgsl`, the MSDF branch |
| A colour glyph kept "its colour image on either route", which on the field route is its 48 px image scaled by `font_size / 48` | ADR-0430 §1; `record/batches/text.rs` |
| A run whose device size is above 64 px takes the field route even at rest | ADR-0430 §1 (`MASK_MAX_DEVICE_SIZE`) |

An encoded-space blend of linear coverage weights an edge pixel differently from a linear-light
blend: at coverage 0.5, black on white lands at encoded 0.5 (linear 0.21), darker than the
linear-light 0.5, and white on black lands at encoded 0.5, dimmer than linear-light 0.5. So dark
text on light reads heavy and light text on dark reads thin. A 128 px emoji at rest was its 48 px
image magnified.

The question: how is a mask glyph's coverage corrected for the blend it lands in, and what does a
colour glyph larger than 64 px draw at rest?

## Decision drivers

- **Dark-on-light and light-on-dark text of one font come closer in weight,** measured in linear
  light.
- **The correction matches a published reference** at sampled points, so it is checked in Rust,
  not only in a readback.
- **The atlas stays independent of the text's colour** for mask glyphs.
- **Every glyph pipeline applies the same correction.**
- **ADR-0430's zoom target holds:** a moving glyph changes no key.

## Considered options

1. Keep linear coverage.
2. Skia's preblend: a table built per text luminance and applied in the rasteriser, so the atlas
   holds one mask per luminance bucket (`SK_GAMMA_EXPONENT` 0, meaning sRGB, and
   `SK_GAMMA_CONTRAST` 0.5 in `include/core/SkTypes.h`; `SkTMaskGamma_build_correcting_lut` in
   `src/core/SkMaskGamma.cpp`, on Skia `main`; WebRender's `gamma_lut.rs` is its port).
3. The same Skia table, built once on the CPU as a small texture indexed by coverage and text
   luminance, read in the glyph shaders.
4. A closed-form curve in the shader: GPUI's `enhance_contrast` and its DirectWrite alpha
   polynomial (`crates/gpui_wgpu/src/shaders.wgsl` in zed-industries/zed; its Linux defaults,
   gamma 1.8 and enhanced contrast 1.0, in `docs/src/linux.md`).
5. Blend text in linear light.

## Decision

Chosen option: 3. It gives Skia's correction exactly, which option 4 approximates by another
formula, and the table is plain data a Rust test compares with Skia's at sampled points. Option 2
multiplies mask entries by the luminance buckets. Option 5 changes the working encoding
ADR-0256 §3 and ADR-0470 keep for every draw.

### §1. One coverage table, every glyph pipeline

```rust
// crates/flui-engine/src/resources/glyph_coverage.rs, beside the glyph atlas
/// Skia's correcting table: 8 text-luminance rows of 256 coverage entries.
pub(crate) struct CoverageTable([[u8; 256]; CoverageTable::ROWS]);
impl CoverageTable {
    pub(crate) const ROWS: usize = 8;
    /// Built with gamma sRGB and contrast 0.5, Skia's defaults.
    pub(crate) fn skia_default() -> Self;
}
```

The glyph atlas builds the table when it is made and uploads it as an `R8Unorm` texture of 256 by
8, bound at binding 3 of the glyph atlas's bind group. Row `i` is
`SkTMaskGamma_build_correcting_lut` for the text luminance `sk_t_scale255<3>(i)` (the three bits
repeated through a byte, so row 0 is 0 and row 7 is 255): the coverage that, blended in encoded
space, lands where the linear-light blend of the text over its luminance-opposite background
does, with Skia's contrast scaled by that background's linear luminance. No row is the identity,
since text and background luminance never meet at a row; rows 3 and 4, either side of mid-grey,
lie closest to it. Every row maps 0 to 0 and 255 to 255.

`glyph_coverage(coverage, color)` in `shaders/include/glyph_coverage.wgsl`, prepended to every
glyph shader (`glyph_instanced.wgsl`, `glyph_compact_z.wgsl` and the `glyph_gradient.wgsl` of
ADR-0509), picks the row from the Rec. 709 luma of the instance's encoded colour as recorded, or
of the gradient's under the fragment, clamped to `0.0..=1.0` afterwards, as Skia's `preBlend`
takes its top three bits of a byte. A colour ADR-0470 lets lie outside `0.0..=1.0` keeps the row
its channels give: clamping each channel first would pick another row (a Display P3 green reads
row 4, not 5). Skia clamps the channels, since its `SkColor` holds bytes; FLUI keeps the
extended value the blend uses. Between two entries the shader interpolates linearly, reading both
with `textureLoad`: a distance field's ramp and a resampled mask lie between the bytes, and a
load takes no derivative.

Both routes apply it, in every glyph pipeline: a mask's coverage, and a distance field's coverage
after its ramp. It does not apply to a colour glyph's texels, or to a silhouette drawn for a text
shadow, whose blur and colour come later. The instance's page is a `GlyphPage`, a kind (mask,
colour, colour silhouette, distance field) and whether its coverage is drawn uncorrected, written
to its lane as the kind in bits 0 and 1 and bit 2 for uncorrected (bit 3 says that the quad is in
a gradient, ADR-0509 §5); `GlyphPage::silhouette` sets the uncorrected bit, and the shaders read
`page & 3u` and `page & 4u`. The luminance is that of the recorded colour, the instance's or the
gradient's; a colour filter or mask above the text changes the final colour after the correction,
and the correction does not follow it.

### §2. A colour glyph at rest draws at its device size, up to 256 px

A colour glyph in a run whose `Ctm` has a `Direct` grid with agreeing scales (ADR-0430 §1's grid
conditions apart from the size) draws on the grid at its device size, whatever its run's route.
A `Direct` grid is at rest up to a translation carried in whole pixels, so a glyph whose
translation moves (a slide, a scroll) draws this way too, at the same keys on every frame. On the
grid route it already does; on the field route the recorder places the run as the grid route
would (`ShapedRun::grid_placement`, `GridPlacement::place`) and asks the face whether the glyph
draws in colour (`FontRegistry::is_color_glyph`) before any key, so a resting colour glyph leaves
no 48 px field entry:

- up to `COLOR_MAX_DEVICE_SIZE`, 256 px, it is rasterised at its device size into the colour
  atlas page, keyed like a grid glyph;
- above 256 px it draws its 256 px image scaled up about its pen;
- where the image at that size is wider or taller than the 512 pixels the `COLR` compositor draws,
  the rasteriser would draw the glyph's outline as a mask in the text colour; the recorder asks
  instead for the largest size whose image fits and magnifies it, and a glyph no size fits draws
  its field image. A colour glyph is never drawn as a mask;
- a bitmap strike is taken from the smallest strike at or above the size and area-filtered down;
  above its largest strike it is magnified;
- before it is rasterised it is tested against the scissor by the box the rasteriser will place
  its image at: `FontRasterizer::color_image` reads it from the same strike, `COLR` paint,
  variation location, synthetic skew and subpixel offset the raster uses, without compositing it,
  and keeps the answer per key. A glyph whose image misses the scissor costs no raster and no
  instance;
- a glyph the atlas cannot place draws its field-route 48 px image, and once that image is
  recorded it is counted in `RasterCounters::color_glyphs_unplaced`, a count of the GPU context
  like `pipeline_builds`. A glyph whose field image the atlas cannot place either is drawn nowhere
  and not counted.

Under a moving scale or rotation, and under a rotation, skew or non-uniform scale, a colour glyph
keeps ADR-0430's field image, so a zoom changes no key. Both routes key a colour glyph's
foreground as ADR-0413 §2 states: the text's colour made opaque, only for a glyph whose `COLR`
paint or `SVG ` glyph reads it (ADR-0476 §1), and none for a shadow.

### Consequences

- Good, because dark and light text come closer in weight, by Skia's published correction.
- Good, because a resting emoji up to 256 px is sharp.
- Bad, because every text golden changes once, in the change that builds §1.
- Bad, because a glyph fragment loads two more texels.
- Bad, because the key of a `COLR` glyph whose paint reads the foreground changes with the
  text's colour, so a colour animation of that glyph rasterises each colour; a fade, which
  changes only alpha, rasterises nothing again.
- Neutral: whether Apple hosts need another table is the parity row "Text weight against the
  platform's own text" (`docs/platform-parity.md`).
- Neutral: LCD masks are decided by ADR-0475 (text stays grayscale) and SVG glyphs by ADR-0476.

### Confirmation

- `coverage_table_matches_skia_at_sampled_points`: entries at coverage 0, 64, 128, 192 and 255 of
  rows 0, 3 and 7 equal values computed from Skia's formula in the test, within one code.
- `coverage_table_is_identity_at_its_ends`: every row maps 0 to 0 and 255 to 255.
- `extended_text_colour_clamps_its_luminance`: the shader's answer for a Display P3 green reads
  row 4, a P3 white brighter than sRGB's row 7, an sRGB grey its own row.
- `coverage_between_entries_reads_between_them`: a coverage a quarter and a half of the way
  between two entries reads that share of their difference, within a tenth of a code.
- `text_ink_gap_between_light_and_dark_narrows`: one string black on white and white on black,
  on the grid and under a rotation, ink measured in linear light; the gap between the two is less
  than half the uncorrected gap.
- `both_glyph_pipelines_apply_one_correction`: one string through the instanced and the
  compact-Z pipelines reads within one code, and the compact one reads the table.
- `a_gradient_of_one_colour_is_corrected_as_the_colour_is`: the gradient pipeline, on the grid and
  under a rotation, reads within two codes of the plain one, and reads the table.
- `a_text_shadow_silhouette_is_not_corrected`: on the grid and under a rotation.
- `a_text_shadow_over_an_opaque_rectangle_is_the_instanced_shadow`: the compact-Z shader's
  shadow is the instanced shader's within one code and reads no table.
- `a_compact_glyph_is_axis_aligned_and_keeps_no_edge_bias` and
  `a_glyph_page_reads_back_from_its_lane` (`replay/flush/early_z.rs`).
- `a_resting_colour_glyph_draws_at_its_device_size`: a 128 px `COLR` glyph at rest, and under a
  moving translation, is rasterised once at 128 px and drawn on the grid from the colour page; at
  320 px it is the 256 px image scaled by 1.25 about the pen its quarter-pixel bin places, its
  quad the image's box; in a zoom and under a rotation it is the 48 px field image.
- `an_oversized_colour_glyph_draws_the_largest_image_that_fits`: at 600 px a glyph whose 256 px
  image is wider than 512 pixels draws a smaller size's colour image, magnified.
- `a_resting_colour_glyph_is_culled_by_the_box_its_image_lies_in`: a `COLR` glyph, the same under
  synthetic italic, a variation instance and a face of two bitmap strikes are each drawn by a
  scissor showing two columns of the image's edge and neither drawn nor rasterised a pixel past it.
- `a_resting_colour_glyph_outside_the_scissor_is_not_rasterized`.
- `a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place` holds with a `COLR`
  glyph ending its string, whose edge sets the ink box.
- `an_unplaced_colour_glyph_draws_its_field_image`: pixel for pixel the moving frame's image, with
  `color_glyphs_unplaced` at 1; `a_colour_glyph_neither_image_of_which_is_placed_is_not_counted`
  and `an_unplaced_count_outlives_the_atlas_a_font_source_replaces`.
- `the_face_names_its_color_glyphs` and `a_color_image_lies_where_its_raster_lies`
  (`flui-painting`).

## Pros and cons of the options

### 1. Linear coverage

- Good, because nothing changes.
- Bad, because weight depends on the background.

### 2. Skia's preblend in the rasteriser

- Good, because the shader does nothing more.
- Bad, because the atlas holds a mask per luminance bucket.

### 3. Skia's table read in the shader

- Good, because it is Skia's correction, checked as data, and the atlas stays colour-independent.
- Bad, because two more texels are loaded per glyph fragment.

### 4. A closed-form curve

- Good, because no texture.
- Bad, because it approximates another reference, and its constants need tuning per platform.

### 5. Linear blending

- Good, because the blend is physically right.
- Bad, because it changes every draw and every oracle.

## More information

Read 2026-12-16: Skia `include/core/SkTypes.h` and `src/core/SkMaskGamma.cpp` on `main`;
WebRender `wr_glyph_rasterizer/src/gamma_lut.rs` on `master`; zed-industries/zed
`crates/gpui_wgpu/src/shaders.wgsl` and `docs/src/linux.md`. Impeller's text weight differences
from Core Text are tracked as flutter/flutter#197778, #197496 and #190340.
