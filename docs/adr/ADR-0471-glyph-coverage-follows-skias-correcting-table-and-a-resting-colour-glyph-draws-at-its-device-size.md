# ADR-0471: Glyph coverage follows Skia's correcting table, and a resting colour glyph draws at its device size

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Supersedes on acceptance:** [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  §1 in one sentence, "A colour glyph keeps its colour image on either route", for a colour glyph
  at rest (§2). ADR-0430's router, its motion rule and its Targets stay.
- **Related:** [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) (the rasteriser),
  [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md) (the atlas),
  [ADR-0256](ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md) §3 and
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (blending in sRGB encoding; `Color` channels may lie outside `0.0..=1.0`)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A mask glyph's coverage becomes alpha unchanged, in both glyph shaders | `crates/flui-engine/src/shaders/glyph_instanced.wgsl:132-133`, `glyph_compact_z.wgsl` `fs_main` |
| Blending runs in sRGB encoding (ADR-0256 §3) | ADR-0256 §3 |
| A distance-field glyph's coverage is an analytic ramp with an edge bias, and no luminance term | `glyph_instanced.wgsl:137-156` |
| A colour glyph keeps "its colour image on either route", which on the field route is its 48 px image scaled by `font_size / 48` | ADR-0430 §1; `crates/flui-engine/src/record/batches/text.rs:160-211` |
| A run whose device size is above 64 px takes the field route even at rest | ADR-0430 §1 (`MASK_MAX_DEVICE_SIZE`) |
| The field route's key carries no foreground colour; the grid route's COLR key carries the span's colour, and a COLR foreground without one draws grey | `text.rs:175-179`, `crates/flui-painting/src/display_list/paragraph.rs:424-432`, `glyphs/colr.rs:36` |

An encoded-space blend of linear coverage weights an edge pixel differently from a linear-light
blend: at coverage 0.5, black on white lands at encoded 0.5 (linear 0.21), darker than the
linear-light 0.5, and white on black lands at encoded 0.5, dimmer than linear-light 0.5. So dark
text on light reads heavy and light text on dark reads thin. A 128 px emoji at rest is its 48 px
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
   luminance, sampled in the glyph shaders.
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
pub(crate) struct CoverageTable([[u8; 256]; 8]);
impl CoverageTable {
    /// Built with gamma sRGB and contrast 0.5, Skia's defaults.
    pub(crate) fn skia_default() -> CoverageTable;
}
```

The table is built once per device and uploaded as an `R8Unorm` texture of 256 by 8. Each row is
`SkTMaskGamma_build_correcting_lut` for one text luminance: the coverage that, blended in encoded
space, gives the linear-light blend of the text over its luminance-opposite background, with
Skia's contrast scaled by that background's linear luminance. At mid-grey text the row is the
identity.

A WGSL function, `glyph_coverage(c, l)`, in one file that both `glyph_instanced.wgsl` and
`glyph_compact_z.wgsl` include, reads the table with `l` the Rec. 709 luma of the instance's
encoded colour, clamped to `0.0..=1.0`, since ADR-0470 lets a channel lie outside it. Both routes
apply it: a mask's coverage, and a distance field's coverage after its ramp. It does not apply to
a colour glyph's texels, or to a silhouette drawn for a text shadow, whose blur and colour are
applied later. The luminance is the instance's recorded colour; a colour filter or mask above the
text changes the final colour after the correction, and the correction does not follow it.

### §2. A colour glyph at rest draws at its device size, up to 256 px

A colour glyph in a run at rest, whose `Ctm` has a `Direct` grid with agreeing scales (ADR-0430
§1's grid conditions apart from the size), draws on the grid at its device size, whatever its
run's route:
- up to 256 px a side it is rasterised at that size into the colour atlas page, keyed like a grid
  glyph;
- above 256 px it draws its 256 px image scaled up, the one case of magnification;
- a bitmap strike is taken from the smallest strike at or above the size, area-filtered down;
  above its largest strike it is magnified;
- a glyph the atlas cannot place draws its field-route 48 px image, as today, and is counted
  under `colour_glyphs_unplaced`.

In motion, and under rotation, skew or non-uniform scale, a colour glyph keeps ADR-0430's field
image, so a zoom changes no key. Both routes key a colour glyph's foreground as ADR-0413 §2 states:
the text's colour made opaque, only for a glyph whose `COLR` paint reads it, and none for a
shadow.

### Consequences

- Good, because dark and light text come closer in weight, by Skia's published correction.
- Good, because a resting emoji up to 256 px is sharp.
- Bad, because every text oracle changes once, in the change that builds §1.
- Bad, because a glyph fragment samples one more texture.
- Bad, because the key of a `COLR` glyph whose paint reads the foreground changes with the
  text's colour, so a colour animation of that glyph rasterises each colour; a fade, which
  changes only alpha, rasterises nothing again.
- Neutral: LCD masks are decided by ADR-0475 (text stays grayscale) and SVG glyphs by ADR-0476.

### Confirmation

- `coverage_table_matches_skia_at_sampled_points`: entries at coverage 0, 64, 128, 192 and 255 of
  rows 0, 3 and 7 equal values computed from Skia's formula in the test, within one code.
- `coverage_table_is_identity_at_its_ends`: every row maps 0 to 0 and 255 to 255.
- `text_ink_gap_between_light_and_dark_narrows`: one string black on white and white on black,
  ink measured in linear light; the gap between the two is less than half the uncorrected gap.
- `both_glyph_pipelines_apply_one_correction`: one string through the instanced and the
  compact-Z pipelines reads within one code.
- `extended_text_colour_clamps_its_luminance`: a `Color::display_p3` text colour reads as a
  clamped row.
- `a_resting_colour_glyph_draws_at_its_device_size`: a 128 px COLR glyph at rest samples a 128 px
  atlas entry; the same glyph in a zoom samples the 48 px field entry, and
  `a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place` still holds with an emoji
  in its string.
- `an_unplaced_colour_glyph_draws_its_field_image`.
- `a_text_shadow_silhouette_is_not_corrected`.

## Pros and cons of the options

### 1. Linear coverage

- Good, because nothing changes.
- Bad, because weight depends on the background.

### 2. Skia's preblend in the rasteriser

- Good, because the shader does nothing more.
- Bad, because the atlas holds a mask per luminance bucket.

### 3. Skia's table sampled in the shader

- Good, because it is Skia's correction, checked as data, and the atlas stays colour-independent.
- Bad, because one more texture is sampled per glyph fragment.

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
from Core Text are tracked as flutter/flutter#197778, #197496 and #190340; whether Apple
platforms need a different table is a parity row of the code change.
