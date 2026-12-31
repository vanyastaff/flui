# ADR-0438: A mesh's live surface is a layer subtree recorded under its id, and a hit enters it at the raycast's UV

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Superseded-by:** [ADR-0568](ADR-0568-a-meshs-live-surface-is-rasterised-at-the-size-the-camera-shows-it.md)
  for §3 only, in the size of a surface's offscreen
- **Revised:** 2026-12-29: §3, a surface has levels, and a material is read anisotropically; §4, a view has
  a child for each of several instances, and a child stands where its mesh shows it.
- **Revised:** 2026-12-30: a hit past a side of a surface lands on what the material shows there (ADR-0609).
- **Related:** [ADR-0436](ADR-0436-a-tilted-card-is-its-live-subtree-under-a-perspective-transform-and-a-scene-view-picks-meshes-by-raycast.md)
  §3 (the decision this builds: a mesh's surface is a child subtree of the scene view),
  [ADR-0432](ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md)
  (a scene's live surfaces are written before its recording samples them),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (the frame graph), [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the retained scene a layer belongs to), [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  (the other subtree the engine records apart from the frame), [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md)
  (an identity is minted), [ADR-0325](ADR-0325-a-context-is-bound-as-ctx-and-a-description-builder-has-no-with.md)
  (bare builder names)
- **Sources:** Godot 4 `SubViewport` as a mesh texture with input forwarded by UV (the "GUI in 3D"
  demo, `Area3D` ray to UV to `push_input`),
  <https://docs.godotengine.org/en/stable/classes/class_subviewport.html>; RealityKit
  `ViewAttachmentComponent` (a SwiftUI view rendered onto an entity and hit through it),
  <https://developer.apple.com/documentation/realitykit/viewattachmentcomponent>; three.js GPU picking,
  <https://threejs.org/manual/#en/picking>

## Context and problem statement

ADR-0436 §3 decided that a mesh material's live surface is a child subtree of the scene view,
rendered into the material's offscreen before the scene samples it, and that a hit on the mesh
enters the child at the hit's `uv` times the surface's logical size. It left the seam open. The
retained scene (ADR-0304) holds a frame's paint as layers and chunks; the engine draws a `Scene3d`
from a `DrawOp::Spatial` inside a chunk and rasterises each `SurfaceContent::Picture` of its
materials into a pooled texture before the scene's pass (ADR-0432). Which value carries the child
from `flui-rendering`'s paint to the scene's material in `flui-engine`, how does the material name
it, how does damage reach the scene when only the child repaints, and how does the hit walk enter
the child?

Targets, each held by a test named under Confirmation:

| Target | Bar |
|--------|-----|
| A tap on a button drawn on a cube's face reaches the button | the button fires once and the scene's `on_pick` does not; a tap elsewhere on the cube picks it and leaves the button alone; a tap on the background reaches neither |
| A hit enters the child where the mesh shows it | the child's local position is within 1e-6 logical px of `uv * size` from `Scene3d::raycast` |
| The child is laid out and painted as a real child | its size is the binding's size; its paint is under one `MeshSurface` layer and no draw of the window |
| The surface shows on the mesh and follows the child | a pixel of each half of a two-colour child shows its colour on the face; a repaint of one half updates that pixel in a partial frame |
| Damage of a repaint inside the surface | exactly the scene view's box, and nothing more than 1 px outside it |
| Frame path cost | a frame that records the surface again compiles no pipeline |

## Decision drivers

- **The child stays live.** Its composited layers, its repaint boundaries, its retained chunks and
  its gestures are those of any other subtree; a capture loses them (ADR-0436 option 2).
- **One owner per mapping.** The raycast that picks a mesh is the one that maps a pointer into its
  surface, and the scene the view paints is the scene it raycasts.
- **Damage follows what is shown.** A repaint under the surface changes pixels anywhere the mesh
  shows them, which is anywhere in the view's box, and nowhere else.
- **The frame path is synchronous** and compiles no pipeline (ADR-0456); a pick answers in the hit
  walk of the event that asked.
- **No order of events loses work.** A surface left open by a panic, a surface no scene takes and
  a scene whose surface was not recorded each end in a defined state.

## Considered options

1. **A layer whose subtree the engine records apart under a minted id** (`MeshSurfaceLayer`), and
   a material that names that id (`SurfaceContent::Layer`): the layer route.
2. **Flatten the child into a `DisplayList` at paint** and hand it to the material as a
   `SurfaceContent::Picture`, as an application captures one by hand today.
3. **A render target per surface held across frames by a platform texture registry**, written by a
   second presentation of the child (Godot's `SubViewport`).
4. **GPU picking** for the hit: render instance ids and UVs to a target and read it back.

### Option 1, the layer route

- Good, because the child's subtree is an ordinary retained subtree: its boundaries keep their
  chunks, a repaint inside it is a scene patch, and the engine walks it with the walk it already
  has, diverted into an isolated recording.
- Good, because damage is decided in one place: the layer's reach and damage are its viewport, the
  view's box, which is exactly where the mesh can show the change.
- Bad, because the surface must be recorded before the scene that samples it in the same walk:
  the paint order inside the view is fixed (child, then scene), and a scene that names an id no
  walk recorded draws its base colour alone.

### Option 2, flatten to a picture

- Good, because the engine already draws `SurfaceContent::Picture`.
- Bad, because flattening loses what option 1 keeps: a composited layer under the child (a
  backdrop filter, a nested scene, a perspective card) has no display-list form, a repaint
  boundary inside the child repaints the whole capture, and the capture is rebuilt each frame the
  child changes, in the paint pass, on the UI thread.

### Option 3, a persistent render target per surface

- Good, because a surface that does not change is not rasterised again.
- Bad, because it is a second presentation with its own frame cadence, owner and damage beside
  the window's one frame transaction
  ([ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md)); and the texture outlives the
  frame that made it, so a resize, a lost device and a dropped view each need a release path.

### Option 4, GPU picking

- Bad, because the answer arrives a frame or more after the event and needs a device, as ADR-0436
  option 4 found; the CPU raycast already yields the UV.

## Decision

Chosen option 1 for drawing, with the CPU raycast for the hit.

### 1. The seam: a minted id, a layer and a material binding

```rust
// flui-painting
pub struct MeshSurfaceId(NonZeroU64);            // minted from an AtomicIdMint (ADR-0313)
#[non_exhaustive]
pub struct LayerSurface { pub id: MeshSurfaceId, pub size: Size }
pub enum SurfaceContent { Picture { .. }, Image(..), Layer(LayerSurface) }
impl Scene3d {
    pub fn with_layer_surface(self, instance: usize, surface: LayerSurface) -> Self;
}

// flui-layer
pub struct MeshSurfaceLayer { /* id, bounds, viewport, and the zoom of ADR-0568 */ }
pub enum Layer { /* … */ MeshSurface(MeshSurfaceLayer) }

// flui-rendering
impl PaintContext<'_, A> {
    pub fn with_mesh_surface(&mut self, id: MeshSurfaceId, surface: Size<f64>, zoom: [f64; 2], f: impl FnOnce(&mut Self));
}
```

`bounds` is the surface's rect in the layer's space (its logical size at the node's origin), and
`viewport` the painting node's box: where the mesh can show the surface. `LayerSurface` carries no
background: the offscreen starts transparent and the child paints its own.

### 2. Paint, reach and damage

`with_mesh_surface` records a `FragmentScope::MeshSurface` that the paint composer writes as a
`MeshSurfaceLayer` effect around what `f` paints. Its reach is pinned (`ScopeReach::Pinned`), and
the scene geometry links it as a clip to the viewport and an extent of the viewport, so a change
anywhere under it damages exactly the viewport, whatever the child's own bounds. An annotation
lookup does not descend into it (`Layer::clip_admits`), the testing `DrawList` places nothing under
it, and the backdrop audit stops at it: what is under the layer is not drawn in the window.

### 3. The engine records the subtree apart and the scene takes it by id

Entering a `MeshSurface` layer, the record walk opens an isolated recording sized to the bounds
at the device scale of the current transform times the layer's zoom
([ADR-0568](ADR-0568-a-meshs-live-surface-is-rasterised-at-the-size-the-camera-shows-it.md)), rounded and capped at 4096 texels a side, under a
base transform that maps the bounds onto it (`painter/mesh_surface.rs`). The chunk recording cache
is bypassed inside it, so no chunk recorded for the window is replayed into the surface or the
reverse. Leaving the layer closes the recording and keeps it, keyed by id, for the frame. A
`DrawOp::Spatial` whose scene binds `SurfaceContent::Layer(surface)` takes the recording of that
id into its live surfaces, once per id. Before the scene's pass, replay rasterises each of them that an
instance shows the camera, as it does a picture surface (ADR-0432), into a pool texture as a picture's
offscreen is until a scene's surfaces lower onto the frame graph (the ADR-0429 entry in
`docs/gaps.md`). A refused surface (no
texel, a non-finite transform, more than eight surfaces nested) skips its subtree, and a scene
that names an id no walk recorded binds the material's fallback texture. A guard in `record_scene` ends every surface still open when the walk
leaves, a panic included, and drops recordings no scene took; the same call runs when a walk
starts.

A material's surface has a mip chain, down to a thirty-second of its sides at most, made in the frame
that draws it (`surface_levels`, `crates/flui-engine/src/replay/scene3d/pbr.rs`): a face far from the
camera shows the mean of the texels a pixel covers. The sampler of a
material's textures reads up to eight points along the way a face recedes (`MATERIAL_ANISOTROPY`), so a
turned face keeps the detail it does not shorten. Two adapters may place those points apart, which
[ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
§5 rules out for an image drawn in 2D: there one map holds for the whole draw and the host names the
points, where a face under a perspective camera has another at each pixel.

### 4. `RenderScene3dView` holds the children and the hit enters the nearest

`RenderScene3dView` takes any number of children and a `SurfaceBinding { instance, size }` for each,
by index. It mints a `MeshSurfaceId` for each binding and keeps the scene it shows, its scene with
`with_layer_surface(instance, LayerSurface::new(id, size))` for each binding that has a child, so the
scene it paints and the scene it raycasts are one value. Layout lays each child out tight at its
`size`. Paint is `ctx.with_mesh_surface(id, size, zoom, paint_child)` for each and then
`draw_scene3d(box, shown)`. A hit walks the meshes the ray meets (`Scene3d::raycast_all`), nearest first; on a bound instance it enters that
instance's child under `Scene3d::surface_transform_at` of the hit, a projective
entry whose inverse maps the pointer to `PbrMaterial::surface_point`, `uv * size` on a mesh that shows the surface
once (ADR-0609), in the child, and then reports the view hit, so a
gesture recognizer in the child competes in the arena with the view's own `on_pick` and wins as the
deeper detector. The widget's pick raycasts the scene with the same bindings, so a `SceneHit` that
`on_pick` reports on a bound instance carries its `surface_2d_point` in the child's logical pixels.

The walk goes on to the next mesh where the child is not hit, as a `Stack` goes on to the child below, and
stops at a mesh without a child. The surface of a child that paints nothing at a point is transparent there
and the engine draws no fragment of it, so the button seen through a card is the one that takes the tap.
`on_pick` reports the nearest mesh, whatever its child paints.

The scene places a surface, so every host reads one rule. `Scene3d::surface_transform` is the map from the
surface to the view: exact for a mesh whose positions follow its texture coordinates in a plane, and the
box around any other, which is the whole view where the mesh or a corner of the surface is behind the
camera. The view's `apply_paint_transform` composes it, and semantics, `to_window` and the
caret rectangle follow, cut to the view's box. `Scene3d::surface_transform_at` is the map of the plane of the
triangle a hit is in, which the hit's entry takes. A pointer that leaves the face for a point that plane
does not reach is not moved on the child, and its release there cancels the contact
([ADR-0162](ADR-0162-checked-pointer-plane-coordinates.md)). `Scene3d::may_show` answers whether an instance
may cover a pixel of the view: a child it denies has no node for assistive technology and no surface in the
engine. A child behind another mesh keeps its node, as one under another child of a `Stack` does. The
keyboard still reaches a child without a node: Tab goes through the widgets that are mounted, as it does to
one scrolled out of a view, and an application that hides a face takes its focus away with `ExcludeFocus`.

The children share the scene's depth buffer, so the faces of a cube and cards that cross each other cover
each other at each pixel where their surfaces are opaque. Live widgets that only turn and pass each other
are the planes of a `Space3d`, which keeps them widgets on planes and orders them whole
([ADR-0591](ADR-0591-planes-that-share-a-space-are-children-of-one-box-which-orders-them-by-depth.md));
CSS's `transform-style: preserve-3d`, which sorts and splits planes, lies between the two. A pixel that a child covers in part, a soft corner or a translucent ground, takes the order of its
mesh as a whole, not of its own depth (Consequences).

A binding whose size is not finite or has no area is left out of the scene shown, since the engine draws
no scene that names such a surface: its instance keeps its own texture and the other children show.

A child without a key is keyed by its instance, so that a rebuild that leaves out another surface keeps
its state; one with a key of its own keeps its state as it moves to another instance. Of two bindings
that name one instance the later is shown; in the widget a second child for an instance replaces the first.

```rust
Scene3dView::new(scene)
    .surface(0, Size::new(200.0, 200.0), front)
    .surface(1, Size::new(200.0, 200.0), side)
    .on_pick(|ctx, hit| { /* a hit no child took */ })
```

### Consequences

- Good, because a button, a scroll view or a nested `Transform3d` on a mesh is the same widget it
  is flat: its retained chunks, layers and recognizers are unchanged.
- Good, because a repaint inside the surface is a partial frame bounded by the view's box.
- Good, because a drag over a flat face follows the pointer on the child: the hit's entry holds the map of
  the plane it is in. Bad, because a pointer move is not raycast again, so a drag over a curved mesh goes on
  in the plane of the triangle it pressed.
- Good, because the child's paint transform, `RenderGeometry::to_window`, its semantics bounds and an input
  method's caret rectangle are where the mesh shows it. Bad, because no matrix states that for a curved mesh
  or one of several faces: there the child takes the box around the mesh, and what is in it stands at the
  same share of that box.
- Good, because several children stand in one 3D space, seen and hit by the depth the scene draws by.
- Bad, because every child is recorded in each frame that draws the scene, one on a face that is culled
  included. A surface that no instance shows the camera, each turned away or beside the view
  (`Scene3d::may_show`), is not rasterised.
- Bad, because a pixel a child covers in part writes the depth of its mesh, so it shows what is behind only
  where that is opaque and its mesh, taken as a whole, is farther
  ([ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md) §1):
  where two meshes cross or a small one stands over the far part of a large one, and before a translucent
  mesh, the soft pixels may show the background. A translucent material (`AlphaMode::Blend`) writes
  no depth, and mixes by weight.
- Bad, because its levels cost a pass each in every frame that shows a surface, five for one
  of 32 texels a side or more.
- Neutral, because a `Card3d` whose content is `SurfaceContent::Layer` draws nothing: a card scene
  has no view to hold the child, and live content on a card is `Transform3d` (ADR-0436 §1).
- `docs/gaps.md` ("ADR-0438, what a mesh surface does not carry yet") lists what is left.

### Confirmation

- `flui-widgets`: `scene3d_view::a_tap_on_a_button_drawn_on_a_mesh_reaches_the_button` (a 200 x 200
  child on a turned cube: a tap where the scene's own raycast shows the button's centre fires it
  once, the button's tap-down sees the pointer at that surface point less the button's offset, and
  the pick does not fire; a tap at the child's (150, 150) picks, reports that surface point and
  leaves the button; a tap on the corner reaches neither). It fails with the child's hit entry
  removed.
- `flui-objects`: `harness_scene3d_view_enters_its_child_where_a_hit_lands_on_its_surface` (the
  child's size is the binding's, one `MeshSurface` layer and no `DrawOp::Rect` in the window, the
  child's hit transform localizes the pointer within 1e-4 of `uv * size`, the corner hits nothing).
- Several surfaces: `flui-objects`' `harness_scene3d_view_enters_the_child_of_the_nearest_mesh`, `flui-widgets`'
  `scene3d_view::a_tap_enters_the_nearer_of_two_crossed_cards_and_each_keeps_its_state`, and `flui-engine`'s
  `two_surfaces_of_a_scene_cross_by_depth` (a readback of two quads that cross, each seen where it is the
  nearer). An empty part of a child and a size of no area are cases of the harness row, and
  `a_child_with_a_key_takes_its_state_to_another_card` moves a child.
- Where a child stands: `flui-painting`'s `scene3d::placement` tests hold the maps to the raycast at each point
  over a mesh, `flui-widgets`' `scene3d_view::a_button_on_a_turned_card_is_found_where_it_is_drawn` taps a
  button at the middle of its bounds and finds none on a card turned away, and
  `a_drag_over_a_turned_face_follows_the_pointer_on_the_child` ends a drag where the mesh shows it.
- `flui-layer`: `a_repaint_inside_a_mesh_surface_damages_its_viewport` (a child whose bounds pass
  the viewport damages the whole viewport and nothing more than 1 px outside it); it fails with the
  geometry's mesh-surface links removed.
- `flui-engine`: `a_mesh_shows_its_layer_surface_and_follows_a_repaint_of_the_child` (GPU readback:
  each half of a red and green child shows on an orthographic quad, and a repaint of the left half
  to blue is a retained partial frame that updates it, compiles no pipeline and leaves a sentinel
  outside the view); it fails when the scene does not take the recorded surface.
- `flui-engine`: `a_live_surface_shown_small_is_the_mean_of_its_texels` (a detail of one texel at a fifth
  of its size) and `a_turned_face_keeps_the_detail_it_does_not_shorten` (`src/tests/surface_levels_readback.rs`).
- `flui-engine`: `scene3d_instancing::a_face_turned_away_from_the_camera_draws_no_surface` counts the passes of a cube's
  faces.
- `flui-gallery`: the `scene3d-view` page's "A counter drawn on the cube's faces" story, under
  `every_page_opens_at_its_route_and_settles`.
