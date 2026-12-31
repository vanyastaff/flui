# ADR-0413: Glyph rasterization runs on `skrifa` and `zeno`, retiring `swash`

- **Status:** Implemented (2026-12-06)
- **Date:** 2026-12-06
- **Supersedes:** [ADR-0092](ADR-0092-per-realm-text-over-parley.md) §5's `swash` rasterizer choice only (`GlyphKey`, `FontRegistry`, `GlyphRasterizer` and Parley shaping remain in force)
- **Related:** [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md) (the two-page glyph atlas), [ADR-0122](ADR-0122-validated-glyph-image.md) (`GlyphImage` construction and bounds)
- **Sources:** `googlefonts/fontations` (`skrifa` 0.49, `OutlineGlyphCollection`, `ColorGlyphCollection`, `BitmapStrikes`); `linebender/parley` 0.13 (`Cargo.toml` pins `skrifa` 0.49 and `read-fonts` 0.46); `dfrg/swash` 0.2.10 (`Cargo.toml` caps `skrifa` at 0.44 and `read-fonts` at 0.41); Viktor Chlumsky, *Shape Decomposition for Multi-Channel Distance Fields* (Master's thesis, Czech Technical University in Prague, 2015)

## Context and problem statement

`flui-painting` shapes text on Parley 0.13, which links `skrifa` 0.49 and `read-fonts` 0.46, while ADR-0092 §5 used `swash` 0.2.10 (`SwashRasterizer`) to rasterize glyphs. Because `swash` 0.2.10 caps `skrifa` at 0.44, every FLUI binary linked two copies of `skrifa` and two copies of `read-fonts` (`perf/size.toml`), and `swash` had no `COLRv1` paint-graph renderer and no multi-channel signed distance field (`MSDF`) generator for scaled display typography.

Which crate set owns outline hinting, colour vector emoji (`COLRv0` and `COLRv1`), embedded bitmap strikes (`CBDT`, `sbix`, `EBDT`) and `MSDF` generation behind `flui_painting::glyphs::GlyphRasterizer`?

## Decision drivers

- One copy of `skrifa` and `read-fonts` in the dependency graph (`perf/size.toml`).
- Deterministic, lock-free rasterization on any thread that owns the `GlyphAtlas`, with bounded memory on malformed font tables and embedded PNG strikes.
- Support for `COLRv0` and `COLRv1` colour paint graphs, `CBDT`/`sbix` bitmap strikes, hinted coverage masks and 3-channel Chlumsky `MSDF` fields from the same parsed face.
- Build and pass on every target, including `wasm32-unknown-unknown`.

## Considered options

1. **`FontRasterizer` in `flui-painting` over Parley's `skrifa` 0.49, `zeno` and `yazi`.**
2. **Keep `swash` 0.2.10 until an upstream release upgrades `skrifa`.**
3. **Adopt `glifo` or `vello_cpu` for glyph rasterization.**

## Decision

Chosen option: 1, because `skrifa` 0.49 already parses outlines, `HintingInstance` bytecode, `COLRv0`/`COLRv1` `ColorPainter` graphs and `BitmapStrikes` inside `flui-painting`'s existing dependency tree, and `zeno` + `yazi` were the only raster and zlib primitives `swash` itself wrapped.

- **§1. `FontRasterizer` replaces `SwashRasterizer`.** `flui_painting::glyphs::FontRasterizer` implements `GlyphRasterizer<Key = GlyphKey>`, caching `HintingInstance` entries per `(blob_id, face_index, size, coords)` (bounded at 64 instances per outline format) and reusing scratch `OutlineBuf` and `Mask` buffers. `SwashRasterizer` and the `swash` dependency are removed from the workspace.
- **§2. Colour emoji and bitmap strikes share the `Rgba8Unorm` atlas page.** `FontRasterizer` tries a glyph's `COLRv0`/`COLRv1` paint, then its `SVG ` glyph (ADR-0476), then its bitmap strike, then its outline: it dispatches `COLR` glyphs through `skrifa::color::ColorGlyph::paint` into the colour-glyph canvas's bounded premultiplied layer buffers (`MAX_COLR_AXIS = 512`, `MAX_COLR_LAYERS = 8`, `MAX_COLR_CLIPS = 16`), where an `SVG ` glyph the subset reads draws too, and reads `BitmapStrikes` (`CBDT`, `sbix`) decoded through `yazi` with exact scanline byte caps (`decompress_zlib_exact`), and unpremultiplies output into `GlyphContent::Color`. A strike drawn smaller than its size averages every texel each pixel covers (an area filter), and one drawn larger interpolates the two texels around each pixel's centre on each axis, both in premultiplied space (`a_strike_drawn_smaller_averages_the_texels_each_pixel_covers`, `a_strike_drawn_larger_interpolates_between_its_texels`). `CPAL` index `0xFFFF` and an `SVG ` glyph's `currentColor` paint the key's foreground: `FontRegistry::color_glyph_foreground` sets it, to the text's colour made opaque, only on the key of a glyph whose `COLR` paint reads that index or whose `SVG ` glyph paints `currentColor`, either of which may be the form drawn at some size, since a renderer multiplies a colour glyph by its fill's alpha; a text shadow, which reads the image's alpha alone, keys none (`only_a_glyph_whose_colour_paint_reads_the_foreground_is_keyed_with_it`, `a_colour_animation_rasterizes_again_only_a_glyph_whose_paint_reads_the_foreground`).
- **§3. 3-channel `MSDF` fields share `GlyphKey` and the `Rgba8Unorm` page.** `GlyphKey::for_msdf` marks distance-field requests (`MAX_MSDF_AXIS = 512`, `MAX_MSDF_SEGMENTS = 4_096`), encoding Chlumsky edge-coloured pseudo-distances in `RGB` and Euclidean signed distance in `A` (`GlyphContent::Msdf`), sampled in `glyph_placed.wgsl` via `median(r, g, b)` and screen-space `fwidth`. Each channel has the sign of the side of its own edge, which is what keeps a corner sharp at any size; the edges that lie inside the shape its contours fill together are left out (`glyphs/msdf/union.rs`, `contours_that_cross_are_one_shape`); and a cell between texels where the channels would draw the wrong side of the outline takes the plain distance (`glyphs/msdf/cells.rs`). Half the glyphs of Roboto then stray under 0.06 of a texel from their outline, and none over 0.55 (`a_glyph_is_drawn_along_its_outline`); a letter whose strokes are too thin for that has a finer field ([ADR-0620](ADR-0620-a-letter-of-thin-strokes-has-a-distance-field-as-fine-as-its-outline-takes.md)).

### Consequences

- Good, because three duplicate crates (`swash`, `skrifa` 0.44, `read-fonts` 0.41) leave every target (`crates_linux` 273 to 270, `crates_wasm32` 173 to 170 in `perf/size.toml`).
- Good, because `COLRv1` gradients/composites and sharp-corner `MSDF` glyphs work without adding a third-party SVG or C rasterizer.
- Bad, because `flui-painting` owns the `COLR` `ColorPainter`, embedded PNG scanline unfiltering and `MSDF` contour-colouring code (`crates/flui-painting/src/glyphs/{colr,bitmap,msdf}.rs`) and must bound every untrusted table input itself.

### Confirmation

- `perf/size.toml` pins the lowered crate counts across Linux, Windows, macOS, Android and `wasm32`.
- `sharp_right_angle_corner_preserves_distinct_edge_channels_over_true_sdf` (`crates/flui-painting/src/glyphs/msdf.rs`) pins 3-channel corner preservation against Euclidean SDF rounding.
- `png_idat_zlib_bomb_aborts_at_scanline_byte_cap` (`crates/flui-painting/src/glyphs/bitmap.rs`) pins bounded embedded PNG decompression.
- `the_engine_does_not_shape` and `paragraph_readback` (`crates/flui-engine/src/tests/paragraph_readback.rs`) pin outline, synthesis and colour glyph readback through `GlyphAtlas<FontRasterizer>`.

## Pros and cons of the options

### 1. `FontRasterizer` over `skrifa` 0.49, `zeno` and `yazi`

- Good, because zero duplicate font-parser versions ship in any binary.
- Good, because `HintingInstance` reuse avoids per-glyph hinting VM setup.
- Bad, because `COLR`, PNG strike unfiltering and `MSDF` live in `flui-painting` (~1.7k lines across three modules).

### 2. Keep `swash` 0.2.10

- Good, because no new rasterizer code is maintained in `flui-painting`.
- Bad, because `swash` has had no release adopting `skrifa` 0.49, keeping duplicate font parsers in every binary and leaving `COLRv1` and `MSDF` unsupported.

### 3. Adopt `glifo` or `vello_cpu`

- Good, because `linebender` maintains it alongside Parley.
- Bad, because ADR-0092 measured `glifo` 1.26x to 1.44x slower on outlines and 3.7x slower on emoji, with vertical-only hinting and an overlapping atlas design.
