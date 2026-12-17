# ADR-0471: Glyph coverage is corrected for the text's luminance in the shader, and a colour glyph draws from a size bucket

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) (the rasteriser),
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (the two routes; this record changes its rule for colour glyphs),
  [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md) (the atlas),
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (the working encoding blending happens in)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A mask glyph's coverage becomes the fragment's alpha unchanged, and blending runs in sRGB-encoded space (ADR-0256 §3) | `crates/flui-engine/src/shaders/glyph_instanced.wgsl:132-133` |
| A distance-field glyph's coverage is an analytic ramp with an edge bias for synthetic bold, and no luminance term | `glyph_instanced.wgsl:137-156` |
| The rasteriser hints for a horizontal LCD layout, and every mask is one channel | `crates/flui-painting/src/glyphs/rasterizer.rs:20-21` |
| A colour glyph on the field route is its 48 px image scaled by `font_size / 48` | `crates/flui-engine/src/record/batches/text.rs:160-211` |
| A colour glyph above 64 px at rest takes the field route too (ADR-0430) | ADR-0430 §1 |
| A COLR glyph is rasterised on the CPU, up to 2048 px a side | `crates/flui-painting/src/glyphs/colr.rs:925` |
| A font's `SVG ` table is not read | no `svg` in `crates/flui-painting/src/glyphs` |

So dark text on a light background renders thin and light text on a dark one renders heavy, since
an encoded-space blend of linear coverage brightens the edge of dark text and darkens the edge of
light text. A colour glyph at 128 px is a 48 px image magnified, and a colour glyph in a font that
also carries an `SVG ` table draws its fallback without saying so.

The question: how is a glyph's coverage corrected, how does a colour glyph reach the size it is
drawn at, and what of LCD and SVG glyphs?

## Decision drivers

- **Dark-on-light and light-on-dark text of one font read as one weight.**
- **The atlas stays independent of the text's colour,** so a colour animation creates no entries.
- **The resting and moving routes agree,** so a glyph does not change weight when it starts to
  move.
- **A colour glyph is never magnified** by more than one bucket step.
- **Memory stays bounded:** a large colour glyph is charged to ADR-0461's ledger.

## Considered options

1. Keep linear coverage.
2. A coverage table applied in the rasteriser and keyed by the text's luminance, as Skia's
   preblend (`SK_GAMMA_EXPONENT`, `SK_GAMMA_CONTRAST` 0.5, `include/core/SkTypes.h:84-93` on Skia
   `main`; luminance quantised to 3 bits in `src/core/SkScalerContext.cpp`) and WebRender's port
   (`wr_glyph_rasterizer/src/gamma_lut.rs`) do.
3. The same correction computed in the glyph shader from the instance's colour, as DirectWrite's
   rendering parameters (gamma, enhanced contrast) and GPUI's defaults (`ZED_FONTS_GAMMA` 1.8,
   `ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST` 1.0, `docs/src/linux.md` in zed-industries/zed) expose.
4. Blend text in linear light.

## Decision

Chosen option: 3. Option 2 multiplies atlas entries by eight luminance buckets and adds an entry
on a colour animation. Option 4 changes the working encoding ADR-0256 §3 and ADR-0470 keep for
every draw, and every oracle that pins text.

### §1. Coverage correction in the shader

The glyph shader corrects a mask's and a distance field's coverage `c` for the text's luminance
`l` (Rec. 709 luma of the instance's encoded colour) before it becomes alpha:

```wgsl
// Contrast first, then the encoded-blend correction, as WebRender's gamma_lut.rs orders them.
fn glyph_coverage(c: f32, l: f32) -> f32 {
    let boosted = c + (1.0 - c) * TEXT_CONTRAST * (1.0 - l) * c;
    return pow(boosted, mix(1.0 / TEXT_GAMMA, TEXT_GAMMA, l));
}
```

`TEXT_CONTRAST` is `0.5` and `TEXT_GAMMA` is `1.8`, the values Skia and GPUI ship. Both are
engine constants, not settings. The same function runs on the mask and the field route, so the
weight does not jump when a glyph moves. A colour glyph's texels are not corrected. The edge bias
of synthetic bold stays as it is.

### §2. A colour glyph draws from a size bucket

A colour glyph, COLR or bitmap strike, is rasterised at a bucket size: `16 · 2^(k/2)` px for
`k ≥ 0`, the smallest bucket at or above its device size, at rest and in motion alike. It is drawn
scaled down from that bucket, so it is never magnified, and a size tween crosses a bucket at most
every factor of `√2`.
- Buckets up to 256 px go to the colour atlas page.
- A larger bucket, up to 2048 px a side (`colr.rs:925`), is a texture-cache entry charged to
  ADR-0461's ledger and drawn as an image.
- A bitmap strike is resampled into the bucket with an area filter.

This replaces ADR-0430's rule that a colour glyph above 64 px, or in motion, takes the field route.

### §3. LCD is off until its conditions hold

Masks stay one channel. A three-channel mask is drawn only where every condition holds: the
display reports its subpixel order, the target is opaque, the glyph is on the resting grid with no
rotation, and it is 48 px or less (Skia's `SK_MAX_SIZE_FOR_LCDTEXT`). Chromium's default is also
no subpixel rendering (`ui/gfx/font_render_params.h:74`). Building it needs the subpixel order in
`DisplayDescription`, which no host reports yet.

### §4. SVG glyphs draw their fallback, and say so

A glyph whose font has an `SVG ` table draws its COLR or outline form. A run that meets one counts
`svg_glyphs_drawn_as_fallback` once per face on `flui.text`. Drawing the SVG document needs an
SVG renderer, which is a dependency a later record weighs.

### Consequences

- Good, because text keeps one weight across backgrounds, and the atlas is colour-independent.
- Good, because a 128 px emoji is sharp, and a size tween rasterises a colour glyph at most once
  per `√2`.
- Bad, because every text oracle changes once, by the correction.
- Bad, because a fragment of a mask glyph runs a `pow`.
- Bad, because a large colour glyph costs a texture-cache entry.

### Confirmation

- `text_reads_one_weight_on_light_and_dark`: one string drawn black on white and white on black;
  the mean coverage of the two inverted images differs by less than 3 %, where linear coverage
  differs by more than 10 %.
- `glyph_coverage_is_identity_at_its_ends`: `glyph_coverage(0, l) == 0` and
  `glyph_coverage(1, l) == 1` for every `l`.
- `a_glyph_keeps_its_weight_when_it_starts_to_move`: one glyph at rest and on the field route
  differs by less than 2 % in mean coverage.
- `a_colour_glyph_is_never_magnified`: a 128 px COLR glyph samples a 128 px or larger bucket.
- `a_size_tween_rasterises_a_colour_glyph_once_per_bucket`: a tween from 32 to 64 px creates at
  most three colour entries.
- `a_large_colour_glyph_is_charged_to_the_ledger`: a 512 px emoji's entry is in ADR-0461's ledger.
- `an_svg_glyph_draws_its_fallback_and_counts_once`.
- The golden oracles that pin text are regenerated once, in the change that builds §1, and the PR
  says so.

## Pros and cons of the options

### 1. Linear coverage

- Good, because nothing changes.
- Bad, because weight depends on the background.

### 2. A table in the rasteriser

- Good, because the shader does nothing more.
- Bad, because the atlas grows eightfold by luminance, and a colour change creates entries.

### 3. In the shader

- Good, because the atlas stays colour-independent, and both routes share one function.
- Bad, because a mask fragment runs a `pow`.

### 4. Linear blending

- Good, because the blend is physically right.
- Bad, because it changes every draw and every oracle.

## More information

Read 2026-12-16: Skia `include/core/SkTypes.h`, `src/core/SkScalerContext.cpp`,
`src/text/gpu/SubRunControl.cpp` on `main`; WebRender `wr_glyph_rasterizer/src/gamma_lut.rs` on
`master`; Chromium `ui/gfx/font_render_params.h` and `font_render_params_win.cc`; Flutter
`impeller/typographer/backends/skia/typographer_context_skia.cc`; Microsoft's
`IDWriteFactory::CreateCustomRenderingParams` page; zed-industries/zed `docs/src/linux.md`.
