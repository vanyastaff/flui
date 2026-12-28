# ADR-0555: A path filled by an image or a program is the tiles a solid one is

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-28
- **Supersedes:** [ADR-0522](ADR-0522-a-path-in-a-gradient-is-an-instance-that-names-the-gradients-header.md)
  §3 only, and only its rule that an image and a program over a path are drawn as before
- **Related:** [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)
  (the tiles), [ADR-0520](ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md) (those of a stroke),
  [ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md)
  (the fill, its pass and its bind groups),
  [ADR-0467](ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md)
  §3 (the pipelines of a program),
  [ADR-0461](ADR-0461-one-memory-ledger-bounds-what-the-engine-keeps-and-its-budget-is-a-policy.md) §3
  (the entry a kept recording names)
- **Sources:** `google/skia` branch `chrome/m153`, `flutter/flutter@493b58a7` (3.50.3), read on 2026-12-28

## Context and problem statement

`Shader::Image` and `Shader::Fragment` fill a box with an analytic edge. Over a path, an oval, a stroke
or a sector they fill the triangles `lyon` cuts, and a fill is drawn at one sample (ADR-0524 §2), so a
pixel is in or out: a photograph in the shape of a leaf and a ring animated by a program have a stepped
edge beside a smooth one in a colour or a gradient. The triangles are copied into the frame for each
draw, and a stroke of them opens a pass with a depth attachment so that where it overlaps itself is
drawn once.

What gives a pixel of such a fill its coverage?

## Decision drivers

- A shape has one edge, whatever fills it.
- A fill costs a frame its pixels: no pass, no mask, no triangles copied, and no work of the CPU for a
  shape that was drawn before, moved, turned or animated.
- Every blend mode a box takes, a path takes.
- What an application waits for grows by no pipeline it does not draw with.
- What a program sees does not change: its `uv` spans the box of the contour, held at 0 and 1 past it.

## What others do

Skia's Graphite writes the shape once and the paint once: a `RenderStep` gives a pixel its coverage and its
local coordinates, a paint gives it a colour, and a pipeline is made of the two that meet
(`src/gpu/graphite/Renderer.h:116-216`). Impeller draws an image or a runtime effect over any geometry by
the function it draws a colour with, with a stencil and a cover for a path
(`engine/src/flutter/impeller/entity/contents/color_source_contents.h:105-180`), and leaves the edge to four samples.
In both the edge does not depend on the paint.

## Considered options

1. The tiles of the path, whose shader gives the coverage, under the shader that gives the colour.
2. The path as a clip of a box fill: a slot or a mask.
3. The triangles in a four-sample pass, with a twin of each pipeline.
4. The fill drawn into a layer and masked by the path in a colour.

## Decision

Chosen option: 1.

### §1 The geometry

`ShaderFillGeometry::Tiles` names an entry of the path cache by its slot and generation, as a batch of
solid tiles does, and holds where tile space lies in the bounds of the fill. The entry is the one a
colour or a gradient over the same path at the same scale uses: one cut serves every paint. The bounds of
the fill are the box of the contour, which is what a program's `uv` spans.

`PathCache::tiles` decides what is drawn as tiles, as for a colour: a fill or a stroke that is
anti-aliased and does not share its edges, under a transform whose axes are near a right angle. The rest
is the triangles, which leave whole pixels: that is what a paint without anti-aliasing asks for, and it
leaves no seam between two fills that share an edge.

A stroke in tiles covers each pixel once, so it takes no depth step and stays in the pass its neighbours
share.

### §2 The shader

`include/path_coverage.wgsl` holds the sheet of a path's pieces (group 3) and the coverage of a pixel, for
the solid tiles, those in a gradient and these. An image shader and a program are each their colour beside a
piece that gives the shape: its vertex stage and `shapeCoverage`. A program has a module for each piece
(`ProgramModule`), so a program that fills no path compiles none of this, and `FragmentProgram::try_new`
refuses a program that declares a name of any of them.

The colour is evaluated before the coverage, whose loop is not uniform, so derivatives in a program stay
valid.

A mode that must not fold its coverage draws colour and coverage apart as a box does
(`FillOutput::Isolated`), so a path takes every mode, `Src` and `Plus` too.

### §3 The pipelines

`ProgramDraws::path` asks for the pipelines of a path ahead of the frames. `mesh` and `stroked_mesh` ask for
those of a path without anti-aliasing. An image shader has a pipeline more for each output, built with
those of its other geometries, after what a first frame is likely to draw.

### §4 What a kept recording holds

A recording that holds such a fill names the entry, so it is replayed while the entry is placed at the
generation it was recorded with, and recorded anew otherwise, as for solid tiles. A fill whose entry is
gone when the frame is drawn draws nothing.

### Consequences

- Good, because an edge is the same in a colour, a gradient, an image and a program.
- Good, because a path that moves, turns or is animated by a program costs the frame one draw.
- Good, because a stroke by an image or a program no longer opens a pass with a depth attachment.
- Bad, because a program drawn over boxes and paths compiles two modules.
- Bad, because the fragment stage of such a fill reads the pieces of its tile after the image or the
  program, as the solid tiles do.
- Neutral, because the triangles stay for a path that is not anti-aliased, that shares its edges, or that
  the tiles refuse.

### Confirmation

- `src/tests/shader_path_readback.rs`: `a_path_has_one_edge_whatever_fills_it` compares fills and strokes of
  turned, unevenly scaled and curved paths in an image and in a program with the same in a colour, pixel by
  pixel, in a mode of each coverage class; `a_programs_uv_spans_the_box_of_the_contour`;
  `a_path_without_anti_aliasing_keeps_whole_pixels`; `a_path_by_a_program_is_a_draw_of_the_pass_of_its_neighbours`
  counts passes, masks and what a warm frame creates.
- `a_program_declaring_any_host_name_is_refused_at_construction` reads the names of every module.
- The warm-up tests draw each kind of fill and build no pipeline in a warmed frame.

## Pros and cons of the options

### 1. The tiles

- Good, by every driver above; the coverage is the area of the pixel the path covers.
- Good, because both halves exist: the entry, its pages and its sheet, and the fill with its groups.
- Bad, because a program's modules grow from two to three.

### 2. A clip of a box

- Good, because it needs no shader: one circle or rounded box is a slot, the rest is a mask (ADR-0499).
- Bad, because a path is then a mask of its own: a texture, a pass, and its contours laid out by the CPU
  for each draw of each frame, against an allowance the frame is refused past.
- Bad, because a recording that opens a clip is not kept, so a still picture of such paths is recorded
  every frame.

### 3. Four samples

- Good, because the triangles stay as they are.
- Bad, because every program's pipelines double, the pass is parted at each such fill, and four samples give
  an edge five shades where the tiles beside it give the area.

### 4. A layer and a mask

- Good, because any paint takes any shape.
- Bad, because each fill is two passes and a texture of its size.
