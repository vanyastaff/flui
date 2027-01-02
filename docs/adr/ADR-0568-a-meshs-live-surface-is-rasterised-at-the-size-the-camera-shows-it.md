# ADR-0568: A mesh's live surface is rasterised at the size the camera shows it

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-30, for a material that says what its texture shows past its sides (ADR-0609)
- **Supersedes:** [ADR-0438](ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md)
  §3 only in the size of a surface's offscreen, which was its bounds at the device scale
- **Related:** [ADR-0543](ADR-0543-a-3d-cards-picture-is-rasterised-for-the-part-the-camera-shows-at-the-density-it-shows-it.md)
  (the same for a card's picture, whose density and steps this takes),
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md) (the glyphs of a
  surface whose scale moves), [ADR-0473](ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md)
  (no state between frames)
- **Sources:** Apple, "Drawing sharp layer-based content in visionOS",
  <https://developer.apple.com/documentation/visionos/drawing-sharp-layer-based-content>

## Context and problem statement

A child of a `Scene3dView` is recorded into an offscreen of its laid out size at the device scale, and the
scene samples it on a mesh. A camera near the mesh shows that offscreen magnified: a card of 200 logical
pixels shown over 600 has a texel for three pixels, and its text is blurred. ADR-0543 ended this for the
pictures of `CardScene3d`. It left live surfaces out for two reasons. The walk records a surface before it
meets the scene that shows it, so no camera is known by then; and a mesh maps its texture coordinates
freely, so its density is a question for each triangle. How large is the offscreen of a live surface?

## Decision drivers

- **Sharp at the size it is shown.** Text on a surface has a texel for each pixel it covers.
- **Bounded cost.** The camera does not set how many texels a frame fills.
- **A moving camera does not make a texture a frame.** The texture pool lends by exact size.
- **No state between frames**, as ADR-0543 has none.
- **One rule for a density.** The peak of a projected length over a surface cut by the view has one
  implementation.
- **The authored form stays.** An application names the size a child is laid out at, and no density.

## Considered options

1. The view reads the density from the scene it paints and states it on the layer.
2. The engine looks ahead: it finds the scene that names a surface before it records the surface.
3. The offscreen of the part of the surface that is shown, as ADR-0543 has it for a card.
4. The application states a scale.
5. The engine keeps the density of the last frame.

## Decision

Chosen option: 1, because the view holds the scene and the size of its box when it paints the child, so
the camera is known there after all, and the engine needs no second walk.

### §1 The zoom of a surface

```rust
// flui-painting
impl Scene3d {
    /// How many times its size, on each axis, an offscreen of the surface has to be.
    pub fn surface_zoom(&self, instance: usize, size: Size, viewport: Size) -> [f64; 2];
}
// flui-layer
impl MeshSurfaceLayer { pub fn with_zoom(self, zoom: [f64; 2]) -> Self; pub fn zoom(&self) -> [f64; 2]; }
// flui-rendering
impl PaintContext<'_, A> {
    pub fn with_mesh_surface(&mut self, id: MeshSurfaceId, surface: Size, zoom: [f64; 2], f: impl FnOnce(&mut Self));
}
```

The density of an axis is the most logical pixels of the view that a unit along it covers, over the
triangles of the instance that are not culled. Each stands for the box around its texture coordinates on its
own plane, cut by the view volume before any divide. A face of a quad or of a cube holds the whole surface,
so its density is exact; a triangle of a curved mesh counts a little more of its plane than it covers.
Coordinates past the surface count too, since a material may repeat it there (ADR-0609). Of a mesh of more than 256
triangles so many are looked at, spread over it, since the neighbours of a dense mesh are shown alike.

The zoom is the density in the steps of ADR-0543 §2, a power of the fourth root of two, and one at least: a
surface shown small keeps its size, and its levels (ADR-0438 §3) answer for it.

### §2 The bound

The whole surface has at most four texels for each pixel of the view, the bound of ADR-0543 §3, or those of
its own size where they are more. Over the bound both axes go down alike, to the step that fits; one that
comes to its own size leaves the rest to the other. The engine holds a side to 4096 texels.

### §3 The engine

`begin_mesh_surface` multiplies the device scale of each axis by the zoom. A surface with a zoom is recorded
as under a moving transform (`TransformMotion::Moving`): its scale changes with the camera and no texel of it is a
pixel, so its glyphs are the distance fields ADR-0430 §1 gives a projection, one slot of the atlas at
every step. A surface inside a zoomed one does the same, because its scale changes with the one around it. Any
other surface of its own size records at rest.

### §4 One density

`flui_painting::scene3d::ShownPart` answers what a view shows of a flat surface and the density it shows
it at. `CardWindow` reads it for a card and `surface_zoom` for each triangle, and both take their step and
their bound from it.

### Consequences

- Good, because a button, a list or a paragraph on a mesh has a texel for each pixel however near the camera
  is, up to four times the view's texels.
- Bad, because text of a magnified surface is a distance field while the camera stands still too: small
  text a little magnified is softer than the hinted mask of flat text.
- Bad, because the bound of a surface inside another counts the pixels of the view in that one: nested scenes
  multiply it, up to 4096 texels a side.
- Bad, because the view looks at up to 256 triangles for each surface when it paints: about 0.1 ms for a sphere of
  8 000 triangles, and a microsecond for a quad, on one core of a cloud x86-64 machine.
- Good, because a scene that does not move paints no differently: the zoom is a part of the layer, and it
  changes where the scene does.
- Bad, because a magnified surface costs more texels, and a third more again for its levels, in each frame
  that draws the scene: a card that fills the view has about the view's own.
- Bad, because the whole surface is rasterised, also where the camera shows a corner of it. Past four times the
  view it is softer than the view, where a card's picture is not.
- Bad, because an application that calls `PaintContext::with_mesh_surface` itself states a zoom.
- Neutral, because a material's captured picture (`PbrMaterial::try_live_2d_surface`) keeps the texels
  its author names.

### Confirmation

- `flui-painting`: `scene3d::placement::tests::a_surface_is_as_large_as_it_is_shown` (§1 and §2: the steps, a
  turned face, a culled one, a cube, repeated coordinates, the bound and what one axis leaves the other),
  `a_dense_mesh_is_as_large_as_a_coarse_one` and
  `a_receding_surface_is_as_large_as_its_nearest_point`, which measures the density apart from the code.
- `flui-engine`: `painter::tests::glyph_route::text_of_a_magnified_surface_is_a_distance_field` (§3),
  `tests::mesh_surface_readback::a_magnified_surface_keeps_its_edges` (§1, a readback against
  the same surface at its own size), and the `record::card_window` tests of ADR-0543 over §4.
- `flui-objects`: the `harness_scene3d_view_enters_its_child_where_a_hit_lands_on_its_surface` row reads the zoom from
  the painted layer.

## Pros and cons of the options

### 1. The view states the density on the layer

- Good, because the frame has one walk, and the layer says all the engine needs to know of it.
- Good, because a test reads the number without a device.
- Bad, because the density is of logical pixels: a transform above the view that magnifies it is the
  device scale's to answer, and it does.

### 2. The engine looks ahead

- Good, because an application that builds layers by hand states nothing.
- Bad, because the scene is in a display list of a later chunk, at a transform the walk has not reached, so
  the engine would walk each subtree with a surface twice.

### 3. The part that is shown

- Good, because the cost follows the pixels of the view at any zoom.
- Bad, because a mesh samples by its texture coordinates, so the window would have to go into the material's
  uniforms, and a mesh whose coordinates repeat or run past the edge samples outside it. What a curved mesh
  shows is no box either.

### 4. The application states a scale

- Good, because it costs the framework nothing.
- Bad, because the scale depends on the camera, the size of the window and the mesh, which the application
  would have to follow. On visionOS the application only allows it (`wantsDynamicContentScaling`), and the
  system chooses a scale up to eight for what the viewer looks at.

### 5. The density of the last frame

- Good, because the engine has it.
- Bad, because a frame depends on the one before it: a first frame is blurred, and a jump of the camera shows
  one wrong frame.

## More information

Revisit §2 when a use shows a corner of a large surface: option 3 for a mesh whose coordinates stay within the
surface.
