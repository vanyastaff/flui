# ADR-0476: An SVG glyph is read by a bounded subset interpreter into the colour-glyph canvas, and draws its outline where it uses more

- **Status:** Implemented (2026-12-18)
- **Date:** 2026-12-17
- **Related:** [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) (§2: the colour-glyph
  order and the canvas's bounds),
  [ADR-0471](ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  (a colour glyph's key carries its run's foreground)

## Context and problem statement

Before this record:

| Fact | Evidence |
|---|---|
| `FontRasterizer` drew a colour glyph from COLR, then from a bitmap strike, then as an outline | `crates/flui-painting/src/glyphs/rasterizer.rs`; ADR-0413 §2 |
| `ColrCanvas` draws COLR with transforms, clips by a glyph outline or a box, solid and gradient fills and composited layers, bounded by `MAX_COLR_AXIS` 512, 8 layers and 16 clips; past the last two it drops the push silently | `crates/flui-painting/src/glyphs/colr.rs` |
| A face recorded `has_colr` and `has_bitmaps` at registration, and runs and keys read them | `crates/flui-painting/src/glyphs/registry.rs`; `display_list/paragraph.rs` |
| A colour glyph's key carries the run's foreground | `glyphs/key.rs`; ADR-0471 §2 |
| The `SVG ` table was not read | `rasterizer.rs` |
| `roxmltree` 0.21 (with `ParsingOptions::nodes_limit`) is in `Cargo.lock`, and the crate inflates zlib through `yazi` into a bounded writer | `Cargo.lock`; `crates/flui-painting/src/paint/ktx2.rs` |
| `usvg` resolves `currentColor` while parsing, has no form for CPAL's `var(--colorN, fallback)`, inflates SVGZ up to 1 GiB, and its default resolvers read files an `<image>` names | `usvg` `parser/style.rs` (`convert_paint`), `parser/mod.rs`, `parser/image.rs` on `linebender/resvg` `main`; linebender/resvg#1215 |

The OpenType SVG table holds the following:
- documents, each covering a range of glyph ids and possibly shared by several records, which may
  be gzip-compressed;
- each glyph is the element `id="glyphN"`, in font units with the y axis down and the origin at
  the glyph origin, rendered as a `<use>` of it would be: its ancestors lend it nothing but the
  root's `viewBox`;
- `currentColor` is the text's colour, and `var(--colorN, fallback)` names an entry of the font's
  CPAL palette;
- the elements `text`, `font`, `foreignObject`, `switch`, `script`, `a` and `view` are not
  rendered, and `desc`, `title` and `metadata` are ignored.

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
3. A subset interpreter: `roxmltree` with a node limit, `svgtypes` for paint, colours,
   transforms, lengths and path data, gzip inflated by `yazi` into the bounded writer the crate
   has, converting one glyph's subtree into canvas operations whose paint stays symbolic until
   the raster.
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
pub(crate) const MAX_SVG_GLYPH_SEGMENTS: usize = 1 << 18;  // path segments per glyph
pub(crate) const MAX_SVG_USE_DEPTH: usize = 8;             // references followed at once
pub(crate) const MAX_SVG_COORD: f32 = 32_768.0;            // |coordinate| in glyph space

pub(crate) enum SvgColor { Rgba([u8; 4]), CurrentColor, Palette { index: u16, fallback: [u8; 4] } }
pub(crate) enum SvgPaint { Color(SvgColor), Gradient(Arc<SvgGradient>) } // stops hold SvgColor

pub(crate) enum SvgGlyphRefusal { TooLarge, Malformed, TooComplex, Unsupported(SvgFeature) }
```

### §1. Order and faces

- **Order.** The rasteriser tries COLR, then SVG, then a bitmap strike, then the outline, in
  `FontRasterizer::rasterize` and in `FontRasterizer::color_image`, which finds the same box
  without drawing.
- **Registration.** A face records `has_svg` beside `has_colr` and `has_bitmaps`, and every rule
  that reads those for "is a colour face" reads all three: `FontRegistry::is_color_glyph` (an SVG
  glyph is a colour glyph when it converts), `FontRegistry::colr_foreground` (the key carries the
  foreground for an SVG glyph that paints `currentColor`, the glyph's COLR paint asked first),
  and the fallback-face lookup's colour tables (`COLR`, `SVG `, `CBDT`, `sbix`). A run of a face
  with `SVG ` keeps its glyphs' subpixel bins as a COLR face does; only a face whose colour comes
  from strikes alone bins them at zero.

### §2. Reading a glyph

- **The document.** It is found through the document record covering the glyph. A document whose
  record is over `MAX_SVG_DOCUMENT_BYTES` is refused `TooLarge` before any byte of it is copied.
  A gzip document has its RFC 1952 header read (its optional fields skipped, reserved flags
  refused) and its deflate stream inflated by `yazi` into the bounded writer the crate shares with
  its `KTX2` reader (`paint::ktx2::inflate_within`), which stops at `MAX_SVG_INFLATED_BYTES`; the
  trailer's length must match. It is parsed with `nodes_limit = MAX_SVG_NODES` and no DTD.
- **The glyph's subtree.** Only the element `id="glyphN"` and the elements it references are
  walked; the glyph may be the root `svg`. `<use>` resolves inside the document only, and a chain
  of references (`use`, a gradient's `href`) is followed at most `MAX_SVG_USE_DEPTH` deep; a
  cycle refuses the glyph `Malformed`. A `clipPath` holds shapes, or `<use>` of a shape, only.
- **The supported subset.**
  - Elements: `g`, `path`, `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `use`,
    `defs`, `linearGradient`, `radialGradient`, `stop` and `clipPath`. The elements the format
    restricts are not rendered, and `desc`, `title` and `metadata` are ignored.
  - Properties, as attributes or in a `style` attribute: `fill`, `fill-opacity`, `fill-rule`,
    `stroke`, `stroke-width`, `stroke-opacity`, `stroke-linejoin`, `stroke-linecap`,
    `stroke-miterlimit`, `stroke-dasharray` (`none` only), `opacity`, `clip-path`, `clip-rule`,
    `display`; and `transform`, `gradientTransform`, `gradientUnits`, `spreadMethod`,
    `clipPathUnits`, a gradient's `href` chain, and the geometry of each element. `id`, `class`,
    `version`, `data-*` and attributes of other namespaces change nothing.
  - Units: user units and `px`, and `%` in a shape's geometry, of the em; the root's `viewBox`
    maps onto its `width` and `height` (the em by default), centred and scaled uniformly, and
    another `preserveAspectRatio` is refused.
- **What is refused.** Anything else is `Unsupported` for that glyph alone: an element (a filter,
  mask, pattern, image, nested `svg`), an attribute or style property, a value (`em`, `ex`,
  physical units, `context-fill`), and a reference outside the document, which is never followed.
  A `<style>` element anywhere in the document refuses its glyphs, since a style sheet may style
  any of them. A number that does not fit a finite `f32`, a coordinate past `MAX_SVG_COORD` in
  glyph space or a transform that is not finite is `Malformed`.
- **The operations.** The subtree converts into at most `MAX_SVG_GLYPH_OPS` canvas operations
  and `MAX_SVG_GLYPH_SEGMENTS` path segments, with groups nested at most 7 deep (the canvas's 8
  layers less its root) and clips at most 16 deep. More is `TooComplex`, never the canvas's
  silent drop.

### §3. The canvas and colour

- **New operations.** `ColrCanvas` gains a clip by the union of paths
  (`ColrCanvas::push_clip_paths`), a group composited at an opacity (`push_group`, `pop_group`)
  and a path covered by a brush (`draw_path`), each path rasterized only over the canvas's pixels.
  A refusal of a push the conversion bounded draws the glyph's outline.
- **Opacity.** A shape painted by its fill or its stroke alone takes its opacity into the paint; a
  shape with both, and a group with an opacity under 1, is composited as a group.
- **Paint.** `SvgColor` stays symbolic in the cached operations and resolves at raster time:
  `CurrentColor` takes the key's foreground, and `Palette` takes the entry of the face's first
  CPAL palette, its alpha included, else its fallback.
- **Gradients.** SVG gradients interpolate their stops unpremultiplied, as SVG specifies, then
  premultiply; a radial gradient runs from its focal circle to its outer circle, through the
  canvas's two-circle solver. COLR keeps its own interpolation.
- **Size.** An SVG glyph's image lies in the pixel box of its ink. Its side is bounded by the
  canvas's 512 and by the canvas's pixels shared among the glyph's root and group layers; past
  either the rasteriser draws the outline and `FontRasterizer::color_image` answers `Oversized`
  with that bound.

### §4. Caches, refusals and counts

- **Converted glyphs.** They are cached in the `FontRegistry`, per face and glyph id, 512
  entries, least recently used first out. An entry holds the operations or the refusal, so a
  refused glyph is not read again while its entry lives.
- **Documents.** Inflated documents are cached per face and document offset, within 8 MiB, so
  records that share a document share it.
- **Panics.** Conversion runs under `flui_foundation::panic::catch`; a panic refuses the glyph
  `Malformed`, and its entry is remembered.
- **The fallback.** A refused glyph draws its outline, which an SVG-only face may leave empty.
  `RasterCounters::svg_glyphs_drawn_as_fallback` counts each refusal once per cache entry: the
  registry counts it, `FontRasterizer::take_svg_glyphs_drawn_as_fallback` reads it, and the
  painter adds it to the frame report as context-wide work, carrying the count of an atlas a font
  source replaces. Each refusal is logged at `debug` with its reason.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A gradient-filled glyph against the COLR rendering of the same paint, and a clipped group with opacity against its exact colours | within 2/255 per channel | `an_svg_glyph_matches_its_reference` |
| One glyph drawn red, then blue, with `currentColor` | each in its run's colour | `current_color_follows_the_run` |
| `var(--color1, #0f0)` with a palette, with a palette lacking entry 1, and without one | the palette entry, else green | `a_palette_variable_takes_its_entry_or_fallback` |
| A gzip bomb of 16 MiB, a document of 2 MiB, one of 30 000 nodes, a glyph of 3 000 operations, 8 nested groups, 17 nested clips, references 9 deep, a cycle, a coordinate past `f32`, a filter, an image, a style sheet, an external reference | refused before the bound, outline drawn, one count, under 12 MiB held at once | `svg_bounds_refuse_before_their_work` |
| 7 nested groups, 16 nested clips, references 8 deep | drawn in colour | `a_glyph_at_its_bounds_draws_in_colour` |
| A document with one supported and one filtered glyph | the first in colour, the second its outline | `one_glyphs_refusal_leaves_its_neighbours` |
| Reads of a refused glyph over 100 draws | 1 | `a_refused_svg_glyph_is_read_once` |
| A refused glyph in a frame, and the frame after | counted 1, then 0 | `a_refused_svg_glyph_draws_its_outline_and_is_reported_once` |
| A face with an SVG glyph and a strike | SVG drawn, subpixel bin kept | `a_vector_colour_glyph_keeps_its_subpixel_offset` |
| Conversion of a 1 000-path glyph, in the test profile on a loaded CI runner | within one 60 Hz frame (16 ms), best of 7 | `an_svg_glyph_converts_within_its_budget` |

### Consequences

- Good, because SVG colour fonts draw in colour, following the text's colour and palette.
- Good, because every input bound is checked before its work, and nothing outside the font is
  read.
- Bad, because FLUI maintains an SVG subset interpreter, and the facade's default graph gains
  `svgtypes` (Apache-2.0 OR MIT), `roxmltree` and, on targets where `phf` does not bring it
  already, `siphasher` (`perf/size.toml`).
- Bad, because glyphs using filters, masks, patterns, images, style sheets or text draw their
  outline.
- Bad, because each glyph of a shared document parses the document again on its first read;
  the document cache spares only the inflate.

### Confirmation

The targets' tests in `crates/flui-painting/tests/svg_glyph.rs` over the generated fonts of
`flui_painting::testing::svg_glyph_font` and `svg_glyph_font_over_strike`, the SVG rows of
`the_face_names_its_color_glyphs`,
`only_a_glyph_whose_colour_paint_reads_the_foreground_is_keyed_with_it` and
`a_color_image_lies_where_its_raster_lies`, the fallback-face lookup's
`a_colour_face_in_a_text_list_moves_to_the_emoji_generic`, the engine's
`a_refused_svg_glyph_draws_its_outline_and_is_reported_once`, and `cargo deny` admitting
`svgtypes`.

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
