# ADR-0476: An SVG glyph is read by a bounded subset interpreter into the colour-glyph canvas, and draws its outline where it uses more

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:** [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) (§2: the colour-glyph
  order and the canvas's bounds),
  [ADR-0471](ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  (a colour glyph's key carries its run's foreground)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| `FontRasterizer` draws a colour glyph from COLR, then from a bitmap strike, then as an outline | `crates/flui-painting/src/glyphs/rasterizer.rs:387-410`; ADR-0413 §2 |
| `ColrCanvas` draws COLR with transforms, clips by a glyph outline or a box, solid and gradient fills and composited layers, bounded by `MAX_COLR_AXIS` 512, 8 layers and 16 clips; past the last two it drops the push silently | `crates/flui-painting/src/glyphs/colr.rs:29-32,489-682` |
| A face records `has_colr` and `has_bitmaps` at registration, and runs and keys read them | `crates/flui-painting/src/glyphs/registry.rs:21-22,84-103`; `display_list/paragraph.rs` |
| A colour glyph's key carries the run's foreground | `glyphs/key.rs:222`; ADR-0471 §2 |
| The `SVG ` table is not read | `rasterizer.rs` |
| `roxmltree` 0.21 (with `ParsingOptions::nodes_limit`) is already in `Cargo.lock`, and the crate inflates zlib through `yazi` into a bounded writer (`decompress_zlib_exact`) | `Cargo.lock`; `crates/flui-painting/src/paint/ktx2.rs:840-860` |
| `usvg` resolves `currentColor` while parsing, has no form for CPAL's `var(--colorN, fallback)`, inflates SVGZ up to 1 GiB, and its default resolvers read files an `<image>` names | `usvg` `parser/style.rs` (`convert_paint`), `parser/mod.rs`, `parser/image.rs` on `linebender/resvg` `main`; linebender/resvg#1215 |

The OpenType SVG table holds the following:
- documents, each covering a range of glyph ids and possibly shared by several records, which may
  be gzip-compressed;
- each glyph is the element `id="glyphN"`, in font units with the y axis down and the origin at
  the glyph origin;
- `currentColor` is the text's colour, and `var(--colorN, fallback)` names an entry of the font's
  CPAL palette.

The question: what reads an SVG glyph, how is it bounded, and how does its colour follow its run?

## Decision drivers

- **One colour-glyph rasteriser:** SVG and COLR draw through one canvas.
- **Colour follows the run:** `currentColor` and CPAL variables resolve at raster time, from the
  key.
- **Every bound before the work it bounds:** bytes before and while inflating, nodes while
  parsing, operations and nesting while converting. No read outside the font.
- **One glyph's failure is its own:** a glyph that uses an unsupported feature falls back, and its
  neighbours in the same document draw.
- **A refusal is remembered,** and a panic is contained.

## Considered options

1. Draw the outline always, counting SVG glyphs.
2. `usvg` into the canvas.
3. A subset interpreter: `roxmltree` with a node limit, `svgtypes` for paint, transforms and path
   data, gzip inflated by `yazi` into the bounded writer the crate has, converting one glyph's
   subtree into canvas
   operations whose paint stays symbolic until the raster.
4. `resvg` with `tiny-skia`.

## Decision

Chosen option: 3.
- **Option 2:** `usvg` fixes paint at parse time, cannot read CPAL variables, and its inflate and
  file resolution happen before any refusal of ours.
- **Option 4:** it brings the same parser behind a second rasteriser.
- **Option 1:** it leaves SVG-only colour fonts monochrome.

Skia reads OpenType SVG through its own SVG module, not a general SVG library
(`SkSVGOpenTypeSVGDecoder`, `modules/svg/src/SkSVGOpenTypeSVGDecoder.cpp` on `main`).

```rust
// crates/flui-painting/src/glyphs/svg.rs
pub(crate) const MAX_SVG_DOCUMENT_BYTES: usize = 1 << 20; // as stored, compressed or not
pub(crate) const MAX_SVG_INFLATED_BYTES: usize = 4 << 20; // checked while inflating
pub(crate) const MAX_SVG_NODES: u32 = 20_000;              // roxmltree's nodes_limit
pub(crate) const MAX_SVG_GLYPH_OPS: usize = 2_048;         // canvas operations per glyph
pub(crate) const MAX_SVG_USE_DEPTH: usize = 8;

pub(crate) enum SvgPaint { Rgba([u8; 4]), CurrentColor, Palette { index: u16, fallback: [u8; 4] },
                           Linear(SvgGradient), Radial(SvgGradient) }

#[non_exhaustive]
pub(crate) enum SvgGlyphRefusal { TooLarge, Malformed, TooComplex, Unsupported(SvgFeature) }
```

### §1. Order and faces

- **Order.** The rasteriser tries COLR, then SVG, then a bitmap strike, then the outline.
- **Registration.** A face records `has_svg` beside `has_colr` and `has_bitmaps`, and every rule
  that reads those for "is a colour face" reads all three: the run's key with its foreground, and
  the fallback-face lookup.

### §2. Reading a glyph

- **The document.** It is found through the document record covering the glyph. A document over
  `MAX_SVG_DOCUMENT_BYTES` is refused. A gzip document has its RFC 1952 header read and its
  deflate stream inflated by `yazi` into the bounded writer of `decompress_zlib_exact`,
  stopping at `MAX_SVG_INFLATED_BYTES`. It is parsed with `nodes_limit = MAX_SVG_NODES` and no
  DTD.
- **The glyph's subtree.** Only the element `id="glyphN"` and the `defs` it reaches are walked.
  `<use>` resolves inside the document only, at most `MAX_SVG_USE_DEPTH` deep, and a cycle
  refuses the glyph.
- **The supported subset.**
  - Elements: `g`, `path`, `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `use`,
    `defs`, `linearGradient`, `radialGradient` and `clipPath`.
  - Attributes, as presentation attributes or in a `style` attribute: `fill`, `stroke`,
    `stroke-width`, `stroke-linejoin`, `stroke-linecap`, `opacity`, `fill-opacity`,
    `stroke-opacity`, `fill-rule`, `transform`, `gradientTransform`, `gradientUnits`,
    `spreadMethod` and `clip-path`.
  - Units: the root `viewBox` maps to font units where present.
- **What is refused.** Anything else, a filter, mask, pattern, image, text or style sheet among
  them, is `Unsupported` for that glyph alone. No external reference is followed.
- **The operations.** The subtree converts into at most `MAX_SVG_GLYPH_OPS` canvas operations,
  with group and clip nesting within the canvas's 8 layers and 16 clips. More is `TooComplex`,
  never the canvas's silent drop.

### §3. The canvas and colour

- **New operations.** `ColrCanvas` gains a clip by a path and a group with opacity.
- **Paint.** `SvgPaint` stays symbolic in the cached operations and resolves at raster time:
  `CurrentColor` takes the key's foreground, and `Palette` takes the face's CPAL entry, else its
  fallback.
- **Gradients.** SVG gradients interpolate their stops unpremultiplied, as SVG specifies. The
  canvas takes that mode for SVG brushes and keeps premultiplied interpolation for COLR.

### §4. Caches, refusals and counts

- **Converted glyphs.** They are cached per face and glyph id, 512 entries, least recently used
  first out. An entry holds the operations or the refusal, so a refused glyph is not read again
  while its entry lives.
- **Documents.** Inflated documents are cached per face and document offset, within 8 MiB, so
  records that share a document share it.
- **Panics.** Parsing and conversion run under `flui_foundation::panic::catch`; a panic refuses
  the glyph `Malformed`, and its entry is remembered.
- **The fallback.** A refused glyph draws its outline, which an SVG-only face may leave empty.
  `svg_glyphs_drawn_as_fallback` counts each refusal once per cache entry, in the rasteriser's
  counters that the glyph atlas reads into the frame report beside its own.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A glyph from a test font whose `SVG ` table holds paths, gradients, a clip and opacity, against a reference image | within 2/255 per channel | `an_svg_glyph_matches_its_reference` |
| One glyph drawn red, then blue, with `currentColor` | each in its run's colour | `current_color_follows_the_run` |
| `var(--color1, #0f0)` with a palette and without one | the palette entry, else green | `a_palette_variable_takes_its_entry_or_fallback` |
| A gzip bomb, a document of 2 MiB, one of 30 000 nodes, a glyph of 3 000 operations | refused before the bound, outline drawn | `svg_bounds_refuse_before_their_work` |
| A document with one supported and one filtered glyph | the first in colour, the second its outline | `one_glyphs_refusal_leaves_its_neighbours` |
| Reads of a refused glyph over 100 draws | 1 | `a_refused_svg_glyph_is_read_once` |
| Conversion of a 1 000-path glyph on the Linux CI host | under 2 ms | `an_svg_glyph_converts_within_its_budget` |

### Consequences

- Good, because SVG colour fonts draw in colour, following the text's colour and palette.
- Good, because every input bound is checked before its work, and nothing outside the font is
  read.
- Bad, because FLUI maintains an SVG subset interpreter, and adds `svgtypes`.
- Bad, because glyphs using filters, masks, patterns, images or text draw their outline.

### Confirmation

The targets' tests, a fixture font of the repository with the reference images beside it, and
`cargo deny` admitting `svgtypes`.

## Pros and cons of the options

### 1. Outline always

- Good, because nothing is added.
- Bad, because SVG-only colour fonts are monochrome.

### 2. `usvg`

- Good, because it is a maintained, full parser.
- Bad, because paint is fixed at parse time, there are no CPAL variables, and its inflate and file
  reads come before our bounds.

### 3. A subset interpreter

- Good, because colour follows the run, every bound comes first, and one rasteriser.
- Bad, because the subset is ours to maintain.

### 4. `resvg`

- Good, because it is full SVG.
- Bad, because it is a second rasteriser with `usvg`'s parse-time limits.
