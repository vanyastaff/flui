# ADR-0571: A mesh gradient is its points on the GPU, and the vertex stage places its patches

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0525](ADR-0525-a-gradients-colours-are-even-points-a-pixel-mixes-two-of.md)
  (the table of stops the points stand in, and the dither),
  [ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md)
  (the pass, clip and blend modes of a shader fill),
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (the range an extended colour keeps),
  [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  (what may move its points without a frame of the tree)

## Context and problem statement

A linear, radial or sweep gradient changes along one number. A mesh gradient changes in two
directions at once: colours stand at the points of a grid, the points may be moved, and the colours
flow between them along curves. SwiftUI has had `MeshGradient` since iOS 18 and Jetpack Compose has
`MeshGradientPainter`; their use is the slow moving background, so the points change on every
frame, over the whole window. SwiftUI documents patches bounded by Bézier curves and does not say how
they are drawn; Compose evaluates its patches on the CPU into vertex and index buffers. FLUI could
draw one only as a `VertexMesh` that the application cut itself, with colours mixed in sRGB between
the vertices and stepped edges.

Where is the surface cut into triangles, how are the colours mixed, and what makes its edge smooth?

## Decision drivers

- A frame that moves the points costs the CPU no more than the points.
- Colours mix in Oklab, as those of every other gradient, and do not overshoot the points they lie
  between.
- Neighbouring patches meet without a gap or a pixel drawn twice, also where the gradient is
  translucent.
- One sample a pixel: the pass its neighbours share has no four-sample target (ADR-0524).
- WebGL2 is a target: no compute stage, no storage buffer.

## Considered options

1. The points go to the GPU, and the vertex stage evaluates the patches.
2. The CPU evaluates the patches into a vertex buffer.
3. A rectangle whose fragment stage finds the place of the patch under the pixel.
4. The patches of option 1 with the colour evaluated by the fragment stage from the points.

## Decision

Chosen option: 1, because it is the only one whose cost on the CPU does not grow with the size of the
window, and it needs no buffer of its own.

**§1 The surface.** `MeshGradient` holds 2 to 64 columns and rows of `MeshPoint`s in units of the box
it fills. Four neighbours bound a bicubic patch whose sides are cubic Bézier curves and whose corners
have no twist (a Ferguson patch): a point carries four handles and no more. A point without
`MeshHandles` gets those of a smooth curve, along the line between its neighbours and a third of the
way to each. Patches are drawn by rows, the later one on top where the mesh folds.

**§2 The colours.** They are encoded in the gradient's `GradientColorSpace` (Oklab by default) and
multiplied by their alpha. Between points a colour goes by a cubic whose slope at a point is the
harmonic mean of the changes on both sides over the lengths of the ways (Fritsch and Butland, 1984),
and none where the values turn. Along a line of points a weighted channel stays between the two it lies
between. Alpha goes by a curve of its own, and two slopes add up inside a patch, so the fragment stage
keeps the colour in the range of all the points and `0.0..=1.0`: it is never brighter than its alpha
allows. A Catmull-Rom spline, which Compose uses, overshoots into colours nobody chose.

The vertex stage turns the colour into linear light, still multiplied by its alpha, and the fragment stage
encodes it: an Intel UHD 770 spent 0.9 of the 2.6 ms of a 1920 by 1080 page on the way from Oklab at each
pixel. The light is smooth whatever the space. An encoded colour is not to be mixed between vertices: on a
straight way from one saturated colour to another a channel leaves sRGB and comes back, the encoding bends
without bound there, and at 24 steps it is off by up to 16 steps of eight bits, the light by one.

**§3 The points on the GPU.** Six texels a point stand among the gradient stops of the segment
(ADR-0525): place, four handles, two lengths, colour and two slopes. A draw is an instance a patch
of one triangle strip with no vertex buffer; `gradient_patches.wgsl` reads the four corners and
evaluates the patch at the place the vertex number names. The weights are exactly zero and one at the
ends, so two patches place the vertices of the side they share bit for bit alike.

**§4 The steps.** The engine counts the steps a patch side takes from the second derivatives of its
patch across, down and along the diagonal the cells are cut by: a colour, once its light is encoded,
within half a step of eight bits, an outer side of the grid that bends within an eighth of a device pixel,
and a place inside, which only the colour shows, within half a pixel. The light is read at five places
along each side of a patch, so the count is an estimate: where a channel passes zero between two saturated
colours it is off by two or three steps of eight bits. No cell is under two pixels, and a side takes at
most 64. One count serves the draw, so patches agree along the side they share; a draw takes 2^20 vertices
at most, so a mesh of thousands of patches takes fewer steps along each.

**§5 The edge.** The vertices of the grid's outer sides are moved a pixel out along the normal. At a
point of the grid the two patches beside it see different normals, so the engine works out one way, half
way between the two sides that meet there, and sends it in place of the handle the point has no use for;
no vertex moves further than the pixel its ink is given. Each vertex carries its distance to each outer
side of its patch, and a side that is one point counts as none. The
fragment stage turns the four distances into the share of the pixel, as for a rounded box. There is no
option to leave the edge hard.

**§6 The widget.** `MeshGradientBox` fills its box, fitted to the pixels as any box is
([ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md) §4), behind its
child and cuts the gradient there.
`Lerp` for `MeshGradient` moves point by point, so `AnimatedLerp` animates it. Its points and colours
follow motion tracks without a frame of the tree through a `MeshMotionLayer` (ADR-0439 §2).

### Consequences

- Good, because a mesh of 3 by 3 costs the CPU nine points of 96 bytes a frame, whatever the window.
- Good, because clip, opacity, every blend mode and retained chunks come from the shader fill it is.
- Good, because everything a draw holds is worked out from the points and the transform: a motion track
  over the points repeats that for each sample and needs no other geometry.
- Bad, because a vertex is evaluated twice, once for the strip above it and once for the one below: a
  patch has at most 64 by 64 cells, and an index buffer would be one more thing to hold.
- Bad, because a mesh whose outer side folds back over itself within a pixel gets a share by the
  nearest curve and not by area.
- Bad, because one direction round serves the whole outline: where it crosses itself, the smaller part is
  drawn a pixel too small.
- Neutral, because SwiftUI's switch to plain linear colours (`smoothsColors`) has no counterpart: two
  rows and two columns are linear already.

### Confirmation

- `crates/flui-engine/src/tests/mesh_gradient_readback.rs` reads the pixels of an even and a bent mesh
  against a model of the patches in `f64` that inverts them by Newton's method, a translucent mesh
  for seams, its outer sides, turns and corners against the same outline drawn as a path, and clip, opacity and six blend
  modes against a box in the same colour.
- `crates/flui-engine/src/painter/tests/mesh_gradient.rs` holds the bound of the vertices and a draw that
  goes on in the next segment; `tests/version_readback/recordings.rs` replays one from a kept chunk
  behind other gradients.
- `crates/flui-painting/tests/mesh_gradient.rs` holds the handles, the bounds, the refusals and the
  way from one mesh to another.
- The shader is translated for GLES 3.0 by the test that does so for every shader of the engine.

## Pros and cons of the options

### 1. The points go to the GPU, and the vertex stage evaluates the patches

- Good, because a moved point changes a few texels.
- Good, because the GPU's own rasteriser finds the pixels and keeps the seams closed.
- Bad, because the shader holds the arithmetic of a patch, which a test has to model again.

### 2. The CPU evaluates the patches into a vertex buffer

- Good, because the shader is one of a coloured triangle.
- Bad, because a window-sized mesh of 3 by 3 takes some thousands of vertices on each frame that moves
  it, evaluated and uploaded; this is what Compose does.

### 3. A rectangle whose fragment stage finds the place of the patch under the pixel

- Good, because the edge and the colour are exact.
- Bad, because the inverse of a bicubic patch is an iteration at each pixel of the window, and where
  the mesh folds it has more than one answer.

### 4. Option 1 with the colour evaluated by the fragment stage

- Good, because the colour is exact between the vertices.
- Bad, because it reads sixteen texels at each pixel to correct under one step of eight bits (§4).

## More information

- Apple, [MeshGradient](https://developer.apple.com/documentation/swiftui/meshgradient).
- J. Ferguson, "Multivariable Curve Interpolation", Journal of the ACM 11 (1964): the patch with no
  twist.
- F. N. Fritsch, J. Butland, "A Method for Constructing Local Monotone Piecewise Cubic
  Interpolants", SIAM Journal on Scientific and Statistical Computing 5 (1984).
