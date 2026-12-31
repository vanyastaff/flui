# ADR-0623: An area is cut into triangles where it is made, and its outline smooths its edge

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0621](ADR-0621-lines-made-ahead-lie-on-the-gpu-as-points-and-their-width-is-a-number-of-the-draw.md)
  (the points on the GPU, their life and the draw of the outline),
  [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)
  (a filled path as tiles),
  [ADR-0613](ADR-0613-a-map-is-drawn-by-flui-over-the-gestures-of-the-viewer-and-its-tiles-are-painted-near-the-camera.md)
  (the map the first user of this draws)

## Context and problem statement

The other half of a map drawn from shapes is its areas: water, land and buildings. A tile of Paris at zoom 14 has
3 970 buildings of 55 000 points, one around Lisbon at zoom 10 has 7 700 pieces of land of 126 000 points.
As filled paths the buildings of twelve tiles take 300 ms on the thread of the frame the first time they are
shown and 2 ms at each step of a zoom. How does an area get to the screen without being cut on that thread?

## Decision drivers

- Nothing is cut or sent for a frame that moves, turns, zooms or recolours what is there.
- The edges are smooth, without a pass of four samples.
- Tiles come from a server: no ring may hold a thread for long, or end it.
- Areas are drawn by the thousand, so they share draws.

## Considered options

1. Triangles cut by the thread that makes the mesh, over the points of the outline, which is drawn after them as
   lines (ADR-0621) and smooths the edge.
2. The same triangles in a pass of four samples.
3. A stencil: the fan of each ring turns a bit over, and a second draw colours where it is set. Nothing is cut.
4. The tiles of paths (ADR-0512), cut on a worker thread.

## Decision

Chosen option: 1, because it adds one buffer of indices to what lines have already.

**§1 The mesh.** `AreaMesh` is the `LineMesh` of its rings with a list of triangles beside the points, each three
places among them. One address, one entry of `LineCache`: the points are bound once as vertices,
for the triangles, and once as instances, for the outline. An area of `n` points takes 8 bytes a point and 12 a
triangle, some 20 `n` in all.

**§2 The cut** is by ears, as [`mapbox/earcut`](https://github.com/mapbox/earcut) has it: holes are joined to the
outer ring by bridges, and corners whose triangle holds no other are taken off one after another, found along a curve
that fills the plane. It is what maps are cut by elsewhere, so what it makes of rings that touch or cross
themselves is what their data is checked against. It takes 9 ms for the buildings of Paris and 21 ms for
the land around Lisbon at one core of 2.1 GHz.

**§3 The time is bounded.** The way takes a time that grows with the square of the points for a comb of long teeth.
So each look at a corner is a step, also at one that is passed as no ear: an area may take 2^21 of them and a mesh
2^23, some 100 ms. Corners along a straight side go first. The most tangled area of nine tiles takes some 200 000, and
a sea with 500 rocks in it 1.8 million. One that takes more is refused with
`AreaMeshError::TooTangled`; what was added before it stays, and there is time for others after it.

**§4 The edge.** The triangles colour the pixels whose centre they hold, whole. The outline is drawn after them
with no width of its own, so it colours the half pixel past the edge by its distance and nothing beyond. A pixel
inside whose square the edge cuts is full where it would be more than half covered: an area looks up to half
a pixel larger than it is, an eighth on average, and two areas that share an edge have no gap between them. A line a pixel wide,
which other maps draw there, makes it half a pixel at every place.

**§5 A part of a picture.** The tiles of a map share areas: a wood goes on in the next tile, and servers send it a
little past the edge of each. `AreaMeshBuilder::within` cuts the areas to a box, and leaves the sides that lie along
the box out of the outline. Drawn, they would be a line across the wood, and across the open sea between two
bays, since a ring that is cut in two is joined along the box. Meshes side by side meet at whole pixels then. The
box of one reaches a little over the next, as the pictures of tiles do (ADR-0613 §4).

**§6 One colour, once.** The outline of one area may lie over the next, so an alpha would show there. `draw_area_mesh`
records a colour that is not opaque as a layer around the opaque draw. A caller with many meshes of one such colour
opens the layer around all of them.

### Consequences

- Good, because the buildings of Paris are 1.2 MB, cut on a worker, and costs a frame two draws.
- Good, because areas and lines share the pass, the clip and the kept recordings of every shader fill.
- Bad, because an area narrower than a pixel is as dark as its two edges make it, not as its width does.
- Bad, because a translucent mesh takes a layer.
- Bad, because where a smoothed clip cuts an edge, the outline colours pixels the triangles coloured in part: one
  that the clip covers by half may be a tenth darker.
- Neutral, because a filled `Path` keeps curves, fill rules, shaders and blend modes.

### Confirmation

- `crates/flui-painting/tests/area_mesh.rs` holds that each place of an area with holes is in one triangle and no
  place outside in any, for short and for long rings; that four parts of it hold what it does and draw no line where
  they meet; that rings which cross themselves end; the steps; and
  the refusals.
- `crates/flui-engine/src/tests/area_mesh_readback.rs` holds each pixel to where its centre lies, turned, mirrored and
  stretched, the bytes a frame uploads, and that nothing stays on the GPU of a mesh that went.
- `crates/flui-engine/src/painter/tests/held_draws.rs` draws area meshes among the kinds of its random pages.

## Pros and cons of the options

### 1. Triangles over the points of the outline

- Good, because the cut is on whatever thread the caller likes.
- Bad, because the way it cuts needs a bound.

### 2. Four samples

- Good, because the edge is the shape's own to both sides.
- Bad, because the frame opens a pass of four samples for the whole of a map, which costs an integrated GPU the most.

### 3. A stencil

- Good, because nothing is cut and nothing can take long.
- Bad, because the triangles of a fan reach from one point across the whole ring: a coast is drawn over a tile
  hundreds of times.
- Bad, because the pass takes an attachment no other draw of it has.

### 4. Tiles of paths on a worker

- Good, because the edge is exact.
- Bad, because the pieces are cut for a scale: a zoom past a factor of two cuts them again.
