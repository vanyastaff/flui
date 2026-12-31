# ADR-0621: Lines made ahead lie on the GPU as points, and their width is a number of the draw

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0466](ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)
  (the pages, the identity and the life of geometry that stays on the GPU),
  [ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md)
  (the pass, the clip and the blend modes of the draw),
  [ADR-0571](ADR-0571-a-mesh-gradient-is-its-points-on-the-gpu-and-the-vertex-stage-places-its-patches.md)
  (a draw whose vertex stage places what the CPU names),
  [ADR-0613](ADR-0613-a-map-is-drawn-by-flui-over-the-gestures-of-the-viewer-and-its-tiles-are-painted-near-the-camera.md)
  (the map the first user of this draws)

## Context and problem statement

A map drawn from shapes and a chart of a hundred thousand points have the same load: polylines that
hold still while the frame changes their width, their colour and the transform over them. Twelve tiles
of the OpenStreetMap Shortbread set over three capitals at zoom 14 hold 88 000 segments of streets in
five widths, each drawn twice, as a casing and as a street. The CPU time of `flui-engine` alone for
them at 1920 by 1080 (a device that does nothing, one core at 2.1 GHz, `opt-level=3`):

| | list | first frame | a pan | a zoom | another width |
|---|---|---|---|---|---|
| a stroked `Path` for each class and tile | 5.5 ms | 2 000 ms | 0.05 ms | 2.2 ms | 2 000 ms |
| `draw_line` for each segment | 34 ms | 72 ms | 5.2 ms, 15 MB uploaded | 30 ms | 32 ms |
| `draw_line_mesh` for each class and tile | 0.03 ms | 9 ms | 0.09 ms, 31 KB uploaded | 0.10 ms | 0.09 ms |

With the GPU, 110 000 made-up segments at the same size take 0.5 ms a frame as meshes on an RTX 3070 Ti and
8 to 9 ms on an Intel UHD 770, whatever changes between the frames. As stroked paths the UHD takes 107 ms for
a pan, and another width takes about a second on both.

A path is a shape: its width is part of what is cut, and it is cut on the thread of the frame. What do
lines look like when neither of those holds?

## Decision drivers

- A frame that changes a width, a colour or a transform sends none of the points again.
- The mesh is made on any thread, and making it costs what copying its points costs.
- A line looks the same however finely it is cut: a tile of a map has segments shorter than a point.
- A colour that is not opaque is blended once at a join.
- WebGL2 is a target: no storage buffer in a vertex stage, no compute stage.

## Considered options

1. The points alone lie on the GPU; a segment is an instance that reads four of them, and the fragment
   stage measures distances.
2. Two triangles baked for each segment, with normals in the vertices that a width scales, as MapLibre
   has them.
3. Paths cut on worker threads.
4. Distance fields of the lines in textures.

## Decision

Chosen option: 1, because it is the smallest thing that can lie on the GPU, and the only one in which a
join has one owner.

**§1 The mesh.** `LineMesh` is an `Arc` of points in `f32`, 8 bytes each, that `LineMesh::builder()`
collects by `line` and `ring`. It is equal to itself and to its clones alone, so a frame compares and
finds it by address. Between two lines stands `LineMesh::BREAK`, and around a ring, whose last point
stands before its first and whose first two stand after its last, a `LineMesh::RING_BREAK`. So every four
entries in a row are the point before a segment, its two ends and the point after it, or name a break.
A point that is not finite or stands past 10^9, and more than 2^20 of them, are refused by `finish`
with a `LineMeshError`, so no frame meets a point it cannot take.

**§2 The width** is a number of the draw, `LineWidth`: of the canvas (`Local`), of the screen
(`Physical`), or of the screen by the scale (`PhysicalByScale`), whose `WidthStops` are read when the
engine records. A transform that changes its scale is recorded anew each frame anyway (ADR-0425), so
the painter does not run for a zoom. The scale is the lesser one of a transform with two: the box of the
points, grown by half a `Local` width and mapped, then holds the lines whatever the transform is. A width of the
screen is in no box of the canvas: `DisplayList::physical_reach` says how many pixels are to be added
once the box is mapped, `Scope` carries it as it carries a filter's kernel, and
`DisplayList::extent_at_any_scale` is, for a reader that maps nothing, all that the clips around the lines leave
open, or the bound of the drawing they are in. The box of a flat line is a thousandth thick, since the
reach the scene keeps of a chunk and the engine's fills take a box without an area for nothing drawn. A
transform that leaves the plane no area draws no line in any width.

A line narrower than a pixel is drawn a pixel wide and as much fainter.

**§3 The draw** is a shader fill (ADR-0524) of a geometry and a paint of its own, so the pass it shares,
its clip, its scissor, the recordings kept of it and their splice are those of every shader fill. One
buffer of points is bound in four slots, each a point after the one before, all stepping by instance;
WebGPU refuses one slot whose attributes reach past the stride. The vertex stage maps the points, so a
segment has the right direction and length under any affine transform, and builds a box around the
segment in device pixels.

**§4 A join has one owner.** Joins and ends are round, and there is no other kind: a map covers the ends
of a tile's lines with the next tile's, and a miter grows without bound in short segments. The fragment
stage measures its pixel from its own segment and from the two beside it, and writes nothing where one
of those is nearer. The distances are compared in steps of 1/1024 of a pixel, in which two instances
agree whatever a compiler makes of the last bit, and a tie goes to the segment whose first point stands
earlier in an order of all points. An order along the line would not do: around a ring narrower than its
line all segments are as far from the middle, and each would leave it to the one before. A segment
knows the two beside it and no farther: two lines that cross, and one that comes back within its own width
over more than one joint, as in a bend tighter than the line is wide, are blended twice where they do. It
shows where the colour is not opaque, and a `save_layer` makes it one. The same holds for some pixels of a
curve whose segments are under a tenth of a pixel long: their distances fall into one step. No pixel is left
to nobody, since the nearest of all is nearer than those beside it.

**§5 The life of the points.** `LineCache` holds a `WeakLineMesh`, the generation and the span of a page
(`gpu_pages`, ADR-0466) for each mesh drawn. The first draw stages the points; a mesh nothing holds is
let go at the next frame that is drawn, one not drawn for 120 frames is evicted, and the memory ledger evicts the oldest
under its budget (`MemoryHolderKind::LineMeshes`). A mesh drawn after that is placed again out of its own points; a
kept recording names a place and its generation, and is recorded again where the cache holds another. A
page past the hard limit refuses the frame with `PreparedResourceLimit`, as any resource does.

### Consequences

- Good, because a frame that changes the widths, the colours and the transform of 88 000 segments sends
  the 256 bytes of each of its 120 draws and takes a tenth of a millisecond.
- Good, because a mesh is made by copying points: no tessellation on any thread.
- Bad, because each pixel of a line is measured three times. A line covers few pixels, and the segments
  that overlap at a join overlap in any design with round joins.
- Bad, because a segment draws its whole box at each end, and a line of segments much shorter than its
  width is drawn over itself many times.
- Bad, because the ends of a segment are placed in `f32`: one a million pixels off the screen shows a line a
  few hundredths of a pixel from its place, one ten million off half a pixel. A map counts its points from a
  tile; a chart zoomed that far is cut to what it shows by who draws it.
- Neutral, because `Path` keeps miters, square ends, shaders and blend modes: a line mesh is a
  colour, whole or by a pattern ([ADR-0630](ADR-0630-a-dash-and-an-arrow-are-a-pattern-that-the-gpu-lays-along-a-line-by-its-length.md)).

### Confirmation

- `crates/flui-engine/src/tests/line_mesh_readback.rs` holds the alpha of every pixel of straight,
  bent, folded and curved lines, cut into few and into hundreds of segments, at three widths, at rest and
  turned, to the distance worked out in `f64`; rings, one narrower than its line among them; the three ways
  to say a width; the clip; the bytes a frame uploads; the eviction under a kept recording; and the refusal by the
  hard limit.
- `crates/flui-engine/src/painter/tests/held_draws.rs` and `layer_share.rs` draw line meshes among the
  kinds of their random pages, and `beneath.rs` there draws them near panes of glass.
- `crates/flui-painting/tests/line_mesh.rs` holds the order of the points, the refusals, the widths by
  the scale and the extents.
- `crates/flui-layer/tests/scene_damage.rs` and `crates/flui-layer/src/damage/tests.rs` hold the damage of a width of the
  screen under an uneven scale.
- The shader is translated for GLES 3.0 by the test that does so for every shader of the engine.

## Pros and cons of the options

### 1. The points alone lie on the GPU

- Good, because a segment takes 8 bytes, and nothing of a width is in it.
- Good, because a line cut into a thousand segments is the line in one.
- Bad, because the fragment stage does what a triangle's edges do for nothing elsewhere.

### 2. Two triangles baked for each segment

- Good, because the fragment stage is short.
- Bad, because the inner side of a bend folds where a segment is shorter than the width: 3 077 of the
  8 852 street segments of one tile are shorter than a point.
- Bad, because a segment takes some 72 bytes, and under a transform that is not even its normals are wrong.

### 3. Paths cut on worker threads

- Good, because every path of an application gains.
- Bad, because a width is still a part of the shape, so a zoom cuts all of them again, and what a frame
  shows depends on when a worker is done.

### 4. Distance fields of the lines in textures

- Good, because the width is free and a pixel is read once.
- Bad, because a texture holds one distance: lines of two colours or widths need a texture each, and a
  corner is lost between texels.

## More information

- The tiles: `https://vector.openstreetmap.org/shortbread_v1/{z}/{x}/{y}.mvt`, 2026-12-30.
- WebGPU, "validating GPUVertexBufferLayout": an attribute's offset and size stay within the stride,
  <https://www.w3.org/TR/webgpu/#dictdef-gpuvertexbufferlayout>.
- Revisit §4 where a caller needs a miter or a butt end: a mark beside a point can say it.
