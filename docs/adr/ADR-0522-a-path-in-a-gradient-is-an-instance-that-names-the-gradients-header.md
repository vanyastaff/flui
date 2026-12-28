# ADR-0522: A path in a gradient is an instance that names the gradient's header

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)
  §4 only, and only its rule that a gradient over a path is drawn as before
- **Superseded-by:** [ADR-0555](ADR-0555-a-path-filled-by-an-image-or-a-program-is-the-tiles-a-solid-one-is.md)
  for §3 only, and only for its rule that an image and a program over a path are drawn as before
- **Related:** [ADR-0509](ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md)
  §5 (the header, which a glyph in a gradient names the same way),
  [ADR-0515](ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md)
  (the route of a frame), [ADR-0520](ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md)
  (strokes), [ADR-0513](ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md)
  (the pipelines a warm-up builds)

## Context and problem statement

A solid fill or stroke of a path is tiles at one sample, its instance 40 bytes that hold a transform
and a colour. A path in a gradient is `lyon`'s triangles, copied into the frame's gradient mesh for each
draw and smoothed by a four-sample pass, with a depth attachment for a stroke that overlaps itself. So
one progress ring or one chart area in a gradient costs a window the pass that its hundred solid icons
do not open: 1.0 to 1.35 ms at 1920 by 1080 on a UHD 770 (ADR-0515).

The tiles give a pixel its coverage. Where does the colour of a gradient come from, and what does a draw
carry for it?

## Decision drivers

- The gradient of a path is the one a rectangle shows at the same place, in every kind, tile mode,
  colour space and transform.
- Copies of one shape in different gradients are one draw.
- A shape's tiles serve every paint: one cut, whatever fills it.
- WebGL2 has four bind groups, and a window's first frames wait for no new pipeline.

## Considered options

1. The instance holds the place of the path in the gradient's box and the index of a header that
   stands among the frame's gradient stops.
2. A larger instance that holds the gradient's geometry itself.
3. A uniform for each gradient, bound for its draw.
4. The gradient painted into an atlas, which the tiles sample.

## Decision

Chosen option: 1.

### §1 The instance

A draw is the `ResidentMeshDraw` of a solid one. Its four colour lanes hold the place of the origin of
the mesh's space in the gradient's box, the index of the header and a mark below zero
(`ResidentMeshDraw::in_gradient`). The batch says which of the two its instances are
(`ResidentMeshBatch::fill`), and a draw covers batches of one fill only.

The header is the one of ADR-0509 §5 (`GradientHeader`, `record/effects/gradient_header.rs`), written by
the function a text writes it with (`place_header`): the box, the kind, the tile mode, the number of
stops and how far before it they start, and the kind's geometry. A paint's alpha is in its stops. The box
is the rect around the tiles, which holds every pixel they colour, so no edge of the box cuts into the
gradient. A draw whose stops do not fit in the segment seals it first.

### §2 The colour

The vertex stage reads the header once a corner, and the fragment stage gives the pixel the colour of
`gradientColorAt` (`shaders/gradients/header.wgsl`) under the coverage of the tiles. A shader that draws a
path is its coverage beside one of two pieces that give the colour (`path_fill_color.wgsl`,
`path_fill_gradient.wgsl`). The stops are bound at group 2, where the isolation pipelines have the
backdrop, and the sheet of the tiles stays at group 3.

### §3 Which gradients

Linear, radial and sweep gradients under `SrcOver`, over every fill and stroke that would be tiles in a
colour. In another blend mode a gradient over a path is drawn as before: each mode would add six
pipelines to every warm-up for a draw next to none make. An image and a fragment program over a path are
ADR-0555.
`Shader::Solid` is its colour.

### §4 In a frame drawn from triangles

The pieces of such a path count as those of a solid one (ADR-0515 §1), and past the bound it is drawn
from the triangles its entry holds, by the same instance. They are drawn from the GPU whatever their
size, since a vertex placed on the CPU has no lane for the header.

### Consequences

- Good, because a frame of icons, charts and progress rings in gradients opens no four-sample pass, and
  its edges have 256 levels.
- Good, because a path in a gradient that moves, turns or changes its colours uploads 40 bytes and its
  stops, where it uploaded its triangles.
- Good, because copies of a shape are one draw, each in a gradient of its own.
- Bad, because a warm-up builds six pipelines more a format.
- Bad, because a shape drawn in a colour and in a gradient in turn is a draw for each: the two have
  pipelines of their own, so that a solid tile reads no stops.

### Confirmation

- `src/tests/gradient_tiles_readback.rs`:
  `a_path_in_a_gradient_is_its_solid_self_in_the_colours_of_the_rectangle` compares every kind, filled
  and stroked, turned under an uneven scale and on both routes, with a rectangle in the gradient under the
  coverage of the path in white; `copies_in_different_gradients_are_one_draw` holds §1's draws,
  `a_gradient_finds_its_stops_after_those_drawn_before` the header in a later segment and in a kept
  recording, `a_solid_shader_is_drawn_as_its_colour` and `a_gradient_in_another_mode_keeps_its_colours` §3.
- The warm-up tests (`src/gpu_context/warm_up_tests.rs`) draw a path in a gradient and build no
  pipeline in a warmed frame.

## Pros and cons of the options

### 1. An instance that names a header

- Good, because a solid draw keeps its 40 bytes, and one vertex layout serves both.
- Bad, because the vertex stage reads four texels a corner, and an index is exact in `f32` up to 2^24:
  a frame's table holds fewer stops than that.

### 2. A larger instance

- Good, because no stage reads a header.
- Bad, because every solid icon would carry 48 bytes it does not use, or the segment a second arena and
  the splice, capture and order of the runs a second kind.

### 3. A uniform for each gradient

- Good, because it is the plainest.
- Bad, because each path is a bind and a draw of its own: a list of a hundred icons in gradients is a
  hundred draws.

### 4. An atlas of gradients

- Good, because the fragment stage samples once whatever the kind.
- Bad, because the atlas has a resolution: a gradient over a wide path bands or takes a large texture,
  and an animated one is painted anew each frame in a pass of its own.
