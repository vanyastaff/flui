# ADR-0476: An SVG glyph is parsed by usvg into the colour-glyph canvas that draws COLR, and draws its fallback where it uses more

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:** [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) (the rasteriser),
  [ADR-0471](ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  (a resting colour glyph draws at its device size)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A COLR glyph is rasterised on the CPU by `ColrCanvas`, skrifa's `ColorPainter` over zeno masks: transforms, clips by a glyph outline or a box, fills with solid or gradient brushes, and composited layers | `crates/flui-painting/src/glyphs/colr.rs:237,489-640` |
| A font's `SVG ` table is not read; a glyph that has only an SVG document draws its outline, and one with COLR draws COLR | `crates/flui-painting/src/glyphs/rasterizer.rs` (no `SVG ` lookup) |
| No SVG parser or renderer is a dependency of the workspace | `Cargo.toml`, `Cargo.lock` |
| `usvg` parses SVG into a tree of groups (opacity, clip paths, masks, filters, blend modes), paths with fills and strokes, gradients, patterns, images and text, and its `text` feature, on by default, adds shaping | `usvg`'s `Cargo.toml` on `linebender/resvg` `main` |

OpenType SVG (`SVG ` table) is how some colour fonts ship their glyphs; most also carry COLR or
an outline. A document may be gzip-compressed, may be large, and may name features a glyph
seldom uses (filters, embedded images, text).

The question: how does an SVG glyph draw, with which dependency, and what bounds a document?

## Decision drivers

- **One colour-glyph rasteriser,** so COLR and SVG glyphs share clips, gradients and the
  coverage rules of ADR-0471.
- **The smallest dependency that parses SVG correctly.**
- **A document is untrusted input:** bounded before it is decompressed, parsed or drawn.
- **A glyph never draws as nothing:** an unsupported document draws the glyph's outline.

## Considered options

1. Draw the outline always, counting SVG glyphs.
2. Parse with `usvg` (text off), convert its tree into the operations `ColrCanvas` draws, extended
   with clipping by a path and group opacity; draw the fallback for any feature the canvas lacks.
3. Render with `resvg` and `tiny-skia` into the colour atlas.
4. Convert the `usvg` tree into a FLUI display list and draw it with the engine.

## Decision

Chosen option: 2. It keeps one rasteriser for colour glyphs and adds a parser only.
- **Option 3:** it adds a second rasteriser whose antialiasing and gradients differ from COLR's.
- **Option 4:** a glyph would be drawn on the GPU outside the atlas, per instance.
- **Option 1:** SVG-only colour fonts would draw monochrome outlines.

```rust
// crates/flui-painting/src/glyphs/svg.rs
pub(crate) const MAX_SVG_DOCUMENT_BYTES: usize = 1 << 20;    // compressed or not
pub(crate) const MAX_SVG_EXPANDED_BYTES: usize = 4 << 20;    // after gzip
pub(crate) const MAX_SVG_NODES: usize = 10_000;              // in the usvg tree

#[non_exhaustive]
pub(crate) enum SvgGlyphRefusal {
    TooLarge,
    Malformed,
    Unsupported(SvgFeature), // filter, mask, pattern, image, text, blend mode
}
```

- **Lookup.** The rasteriser reads the `SVG ` table only for a glyph that has no COLR record, since
  COLR draws through the same canvas without a parse. A document is
  parsed once per face and glyph range and kept in a cache of 64 parsed documents per rasteriser,
  least recently used first out; its tree is converted for
  each glyph id it holds (`id="glyphN"`).
- **Bounds.** The size is checked before gzip, the expanded size while inflating, and the node
  count after parsing; any excess refuses `TooLarge`.
- **Conversion.** Paths (fill and stroke, the stroke expanded by zeno), linear and radial
  gradients, group opacity, clip paths and transforms convert into `ColrCanvas` operations.
  `ColrCanvas` gains a clip by a path, beside its clip by a glyph outline.
- **Fallback.** A refused document, or one using a feature in `SvgGlyphRefusal::Unsupported`,
  draws the glyph's outline, and counts `svg_glyphs_drawn_as_fallback` with the
  reason. The count is the rasteriser's, once per face and glyph, held in a set bounded like the
  document cache and cleared with it.
- **Dependency.** `usvg` with `default-features = false` and `svgz`, so no text shaping, no system
  fonts and no writer.
- **Sizes.** An SVG glyph is a colour glyph for ADR-0471 §2: drawn at its device size at rest,
  from the field route's image in motion.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A glyph from an SVG font with paths and gradients against its COLR twin | within 2/255 per channel | `an_svg_glyph_draws_like_its_colr_twin` |
| A 2 MiB document, a gzip bomb, a 20 000-node document | refused before the bound is passed, fallback drawn | `an_oversized_svg_document_draws_its_fallback` |
| Parses of one document over every glyph it holds | 1 | `an_svg_document_is_parsed_once_per_face` |

### Consequences

- Good, because SVG colour fonts draw in colour through the same rasteriser as COLR.
- Bad, because `usvg` and its parser dependencies (`svgtypes`, `simplecss`, and a `roxmltree` and
  gzip decoder and `kurbo` the workspace already locks) join `flui-painting`.
- Bad, because glyphs using filters, masks, patterns or images draw their fallback.

### Confirmation

- `an_svg_glyph_draws_like_its_colr_twin`: a test font with one glyph in both tables.
- `an_oversized_svg_document_draws_its_fallback`, one case per bound.
- `an_unsupported_svg_feature_draws_the_fallback_and_counts_it`.
- `an_svg_document_is_parsed_once_per_face`.
- `cargo deny` admits the new dependencies (`deny.toml`).

## Pros and cons of the options

### 1. Fallback always

- Good, because nothing is added.
- Bad, because SVG-only colour fonts are monochrome.

### 2. `usvg` into the COLR canvas

- Good, because one rasteriser and a parser only.
- Bad, because features beyond the canvas fall back.

### 3. `resvg` and `tiny-skia`

- Good, because full SVG.
- Bad, because a second rasteriser and more code.

### 4. A display list on the GPU

- Good, because the engine draws it.
- Bad, because glyphs leave the atlas.
