# ADR-0555: A path filled by an image or a program is the tiles a solid one is

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-28
- **Revised:** 2026-12-30 (§1: a transform that leans the path's axes keeps its tiles, ADR-0512 §1),
  2026-12-28 (§1: a path without anti-aliasing is tiles too, ADR-0512 §2)
- **Supersedes:** [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)
  §4 only, and only for an image over a path among what it lists as drawn as before
- **Supersedes:** [ADR-0522](ADR-0522-a-path-in-a-gradient-is-an-instance-that-names-the-gradients-header.md)
  §3 only, and only its rule that an image and a program over a path are drawn as before
- **Related:** [ADR-0515](ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md)
  (the bound on a frame's tiles, which does not count these: §4),
  [ADR-0520](ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md) (the tiles of a stroke),
  [ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md)
  (the fill, its pass and its bind groups),
  [ADR-0467](ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md)
  §3 (the pipelines of a program),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) §3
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

`ShaderFillGeometry::Tiles` holds a `PlacedPath`: an entry of the path cache by its slot and generation, as
a batch of solid tiles names it, the size of a tile unit and where tile space lies in the bounds of the
fill. The entry is the one a colour or a gradient over the same path at the same scale uses: one cut serves
every paint.

Two boxes are kept apart. The box of the contour is the bounds of the fill, which a program's `uv` spans; a
stroke's is the box of its outline, its width included. The box the draw may ink is that one grown by the
most a pixel reaches past a contour, and the frame's order and damage read it.

`PathCache::tiles` decides what is drawn as tiles, as for a colour: a fill or a stroke that does not share
smooth edges, under any transform that leaves it an area. Without anti-aliasing its tiles have whole
pixels (ADR-0512 §2). The rest is the triangles, at one sample: they leave whole pixels, and no seam between
two fills that share an edge.

A stroke in tiles covers each pixel once, so it takes no depth step and stays in the pass its neighbours
share.

### §2 The shader

`include/path_coverage.wgsl` holds the sheet of a path's pieces (group 3) and the coverage of a pixel, for
the solid tiles, those in a gradient and these. An image shader and a program are each their colour beside a
piece that gives the shape: its vertex stage and `shapeCoverage`. A program has a module for each piece
(`ProgramModule`), so a program that fills no path compiles none of this. `FragmentProgram::try_new`
refuses a program that declares a name of any of them; the names of the tiles start with `path` or `PATH_`,
so a program with a constant named `TILE` stands.

The loop of the coverage is not uniform, so a program runs before it and its derivatives stay valid; the image
shader takes its derivatives before it and reads its image after, at levels it names.

A mode that must not fold its coverage draws colour and coverage apart as a box does
(`FillOutput::Isolated`), so a path takes every mode, `Src` and `Plus` too.

### §3 The pipelines

`ProgramDraws::mesh` and `ProgramDraws::stroked_mesh` ask for the pipeline of the tiles beside that of the
triangles, since which of the two draws a path is known only when it is recorded. An image shader has a
pipeline more for each output, built with those of its other geometries, after what a first frame is likely
to draw.

### §4 In a frame drawn from triangles

ADR-0515 draws the solid and gradient fills of a frame from triangles where their tiles would cost more than
the four-sample pass they save. A fill by an image or a program saves no such pass, and its triangles have no
smoothed edge to fall back on, so it is tiles in every frame: its pieces are not counted. A frame of triangles
uploads the tiles of these paths and of no other (`PathCache::prepare_tiles_at`).

### §5 What a kept recording holds

A recording that holds such a fill names the entry, so it is replayed while the entry is placed at the
generation it was recorded with, and recorded anew otherwise, as for solid tiles. A fill whose entry is
gone when the frame is drawn draws nothing.

### Consequences

- Good, because the coverage of an edge is computed by one function in a colour, a gradient, an image and a
  program.
- Good, because a path that moves, turns or is animated by a program costs the frame one draw.
- Good, because a stroke by an image or a program no longer opens a pass with a depth attachment.
- Bad, because a program drawn over boxes and paths compiles two modules.
- Bad, because the fragment stage of such a fill reads the pieces of its tile after the image or the
  program, as the solid tiles do, and no bound of the frame holds their sum: a path lists up to 262,144
  pieces, at 10 to 15 nanoseconds each on a UHD 770 (ADR-0515 §1).
- Neutral, because the triangles stay for a smooth path that shares its edges and for one that
  the tiles refuse.

### Confirmation

- `src/tests/shader_tiles_readback.rs`: `a_path_in_an_image_is_its_solid_self_in_the_image` compares a fill
  and a stroke, turned and unevenly scaled, with the same path in white, pixel by pixel, and finds no
  four-sample pass; `a_program_reads_the_box_of_the_contour_at_every_scale` holds §1's boxes for a fill and a
  stroke on both sides of an octave;
  `a_shaded_path_blends_under_every_mode_by_the_coverage_of_its_tiles` holds every mode to the mode's formula
  weighed by the coverage of the solid tiles, since a solid path is not tiles in all of them;
  `a_path_without_anti_aliasing_keeps_whole_pixels_in_a_shader` holds §1 for a paint without anti-aliasing.
- `a_shaded_or_a_blurred_path_has_its_tiles_in_a_frame_of_triangles` and
  `a_frame_of_triangles_uploads_the_tiles_of_its_shaded_paths_alone` hold §4,
  `the_ink_of_a_shaded_path_is_that_of_its_solid_self` the box of the ink, and
  `a_kept_recording_of_a_shaded_path_is_recorded_again_once_its_tiles_are_gone` §5.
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
