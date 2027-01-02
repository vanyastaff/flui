# ADR-0436: A tilted card is its live subtree under a perspective transform, and a scene view picks its meshes by raycast

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Revised:** 2026-12-10: the GPU engine draws a transform layer with a perspective row (ADR-0437), so the Consequences no longer limit the card to the headless and test hosts; §3 is built, its seam decided by [ADR-0438](ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md), so §2's render object takes a surface child for each of several instances (2026-12-29)
- **Revised:** 2026-12-30: a hit past a side of a surface lands on what the material shows there (ADR-0609).
- **Related:** [ADR-0432](ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md)
  (how a frame records its `Scene3d`), [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  and [ADR-0435](ADR-0435-a-scene3d-shades-eight-punctual-lights-in-one-forward-loop-and-its-environment-as-sh9-radiance-through-a-precomputed-dfg-table.md)
  (the scene a `Scene3dView` paints), [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (the frame graph a scene's live surfaces are to lower onto), [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (a transform states its motion), [ADR-0409](ADR-0409-every-catalog-widget-has-a-gallery-page-held-by-the-gallerys-own-test.md)
  (every catalog widget has a gallery page), [ADR-0088](ADR-0088-official-packages-sdk-and-facade.md) §4
  (the SDK holds the facade's paths), [ADR-0325](ADR-0325-a-context-is-bound-as-ctx-and-a-description-builder-has-no-with.md)
  (bare builder names)
- **Sources:** CSS Transforms Module Level 2, `perspective()`, `transform-style: preserve-3d` and
  `backface-visibility`, <https://www.w3.org/TR/css-transforms-2/>; Flutter 3.50.1 `Transform`
  with a `Matrix4` whose entry (3, 2) carries the perspective, `RenderTransform.hitTestChildren`
  through `BoxHitTestResult.addWithPaintTransform` and `PointerEvent.removePerspectiveTransform`,
  <https://api.flutter.dev/flutter/widgets/Transform-class.html>; Jetpack Compose
  `Modifier.graphicsLayer { rotationX; rotationY; cameraDistance }`,
  <https://developer.android.com/reference/kotlin/androidx/compose/ui/graphics/GraphicsLayerScope>;
  SwiftUI `rotation3DEffect(_:axis:anchor:anchorZ:perspective:)`,
  <https://developer.apple.com/documentation/swiftui/view/rotation3deffect(_:axis:anchor:anchorz:perspective:)>;
  RealityKit attachments on visionOS (`RealityView` with `ViewAttachmentComponent`, a SwiftUI view
  rendered onto an entity and hit through it),
  <https://developer.apple.com/documentation/realitykit/viewattachmentcomponent>; Godot 4
  `SubViewport` used as a mesh texture with input forwarded by UV (the "GUI in 3D" demo),
  <https://docs.godotengine.org/en/stable/classes/class_subviewport.html>; three.js GPU picking
  (an ID render target read back), <https://threejs.org/manual/#en/picking>

## Context and problem statement

`flui_painting::scene3d` holds the 3D values (`Scene3d`, `CardScene3d`, `Card3d`, `SurfaceContent`)
and `Canvas::draw_scene3d` records them, but no render object paints a scene and no widget builds
one. Perspective hit testing already works for any `RenderTransform` subtree: the hit walk inverts
`hit_test_transform` and intersects the pointer's ray with the child's `z = 0` plane
(`Matrix4::unproject_to_plane`), and `PipelineOwner::global_to_local` does the same. The targets
are two widgets: a card of live 2D content tilted in 3D (a button and a text field that
still work), and a view that draws a lit 3D scene and reports which mesh a tap lands on; and for
the scene types at the SDK's paths. How is a tilted card drawn and hit, how does a scene view
answer a pointer, and what form will live 2D content on a mesh take?

Targets, each held by a test named under Confirmation:

| Target | Bar |
|--------|-----|
| A pointer on a tilted card lands where the child is drawn | inverse mapping error under 0.5 logical px: a tap 0.4 px inside a projected edge hits, 0.6 px outside misses |
| A tilted card stays live | its button presses once per tap at its projected centre; its field takes focus from a tap where it is drawn and receives committed text |
| A scene view's background is transparent to pointers | a tap on the empty corner reaches a detector behind the view; a tap on a mesh reports that mesh's instance |
| Painting a scene view | one `DrawOp::Spatial` over the view's box per frame, no repaint for an equal scene |

## Decision drivers

- A tilted card is the same widget tree flat and turned: its text, caret, input method, semantics
  and composited layers must not change kind when it turns.
- One owner per matrix: what paints a subtree is what maps a pointer into it, so the two cannot
  drift.
- The frame path is synchronous: a pick answers in the hit walk of the event that asked, not a
  frame later.
- A background a scene leaves empty belongs to what is behind it, as the space beside any shape
  does.
- No new render object where an existing one already holds the behaviour; a new public name has a
  production caller.

## Considered options

For §1, the tilted card:

1. **The live subtree under a perspective `RenderTransform`** (CSS `perspective() rotateY()`,
   Compose `graphicsLayer`, SwiftUI `rotation3DEffect`, Flutter's `Transform` with entry (3, 2)).
   - Good, because the subtree stays live: layers, caret, input method and semantics are those of
     the flat tree, and hit testing already inverts the painted matrix.
   - Good, because it adds no render object, and a turn without a camera draws with no offscreen.
   - Bad, because the GPU engine draws 2D content under a perspective row through an offscreen of
     the subtree composited by a projective resample (ADR-0437): the picture is resampled, not
     rasterized in perspective (Consequences).
2. **The subtree painted into a `SurfacePicture` on a `Card3d`** of a `CardScene3d`.
   - Good, because the engine already draws projected cards with depth testing and WBOIT.
   - Bad, because the picture is a capture: composited layers, a platform view, the caret and the
     input method's candidate window do not survive it, semantics stop at the card, it costs an
     offscreen per frame, and text blurs once the card is magnified past the capture's resolution
     (the ADR-0430 card entry in `docs/gaps.md`).
3. **The subtree rendered to a texture each frame and mapped on a quad, input forwarded by UV**
   (Godot's `SubViewport`, RealityKit attachments).
   - Good, because the quad can stand among meshes and intersect them in depth.
   - Bad, because it pays the texture every frame and resamples the text, for a card that a
     single transform already places; it is the right shape for a mesh's surface, which is §3.

For §2, how a scene view answers a pointer:

1. **Hit only where `Scene3d::raycast` meets a mesh; pick on tap-up through `GestureDetector`.**
   - Good, because the background passes pointers through and a pick is exact, synchronous and
     testable headless.
   - Bad, because the widget needs the viewport size in the tap callback (`LayoutBuilder`).
2. **Hit the whole box and report `None` for a background tap** (Flutter's `CustomPaint` with a
   painter hits its box).
   - Good, because it needs no raycast in the hit walk.
   - Bad, because a view over other content swallows every tap on its empty background.
3. **Projected 2D outlines of each mesh as hit regions.**
   - Bad, because an outline is an approximation of a concave mesh, rebuilt whenever the camera or
     an instance moves, and it cannot name the triangle or the UV.
4. **GPU picking: an ID target read back** (three.js picking).
   - Good, because it costs nothing per mesh on the CPU.
   - Bad, because the answer arrives a frame or more after the event, needs a device, and does not
     run headless; the BVH raycast already answers in microseconds for the scenes a view holds.

For §3, live 2D content on a mesh: a `SurfaceContent::Picture` an application captures by hand
(the only form before this decision), or a child layer subtree the engine renders into the material's
offscreen before the scene samples it, chosen for live content (ADR-0438 weighs the seam's
options).

## Decision

### 1. `Transform3d` turns a live subtree under a perspective `RenderTransform`

Chosen option 1. `flui_widgets::Transform3d` builds one matrix and hands it to the existing
`RenderTransform`, pivoting about an alignment (the centre by default):

```rust
Transform3d::new()
    .rotation_x(radians)
    .rotation_y(radians)
    .rotation_z(radians)
    .perspective(distance_in_logical_px)
    .alignment(Alignment::CENTER)
    .motion(TransformMotion::AtRest)
    .child(card)
```

`Transform3d::matrix` is `perspective(d) · Rx · Ry · Rz`, in `Matrix4`'s column-major storage where
`A * B` applies `B` first: a point turns about Z, then Y, then X, then the camera divides it by
`w = 1 - z / d`, the camera being the identity with `-1 / d` at column 2, row 3 (`m[11]`). This is
CSS's and Compose's camera-distance form, not `Matrix4::perspective_rh`'s clip-space projection:
the result stays in the card's logical pixels. Screen `y` points down and `z` toward the viewer,
so a positive `rotation_y` turns the right edge away and a positive `rotation_x` turns the bottom
edge toward the viewer, as CSS `rotateY` and `rotateX` do. A distance that is not finite and
positive sets no camera. `RenderTransform` conjugates the matrix by the pivot, carries it as a
`TransformLayer` and inverts it for hit testing, so the painted matrix and the hit matrix are one
value. A `Transform3d` driven by an animation states `TransformMotion::Moving` through `motion`, as
`Transform` does (ADR-0425 §2).

**Back faces are visible.** A card turned past 90 degrees still paints and hit-tests, mirrored, as
Flutter's `Transform` and CSS's default `backface-visibility: visible` do. A point of the child at
or behind the camera is hit by no pointer (`unproject_to_plane` refuses `w <= 0`); the engine clips
it at the camera plane once it draws a projective transform (`docs/gaps.md`).

### 2. `Scene3dView` paints a `Scene3d` and picks its meshes by raycast

Chosen option 1. `flui_objects::RenderScene3dView` takes the largest size its
constraints allow (the smallest on an unbounded axis, as `RenderTexture`), paints
`canvas.draw_scene3d(box, scene)`, repaints only for an unequal scene (`Scene3d: PartialEq`), and
is hit at a position only when a ray through it (`Scene3d::raycast`) meets a mesh. Its children
are §3's surfaces.
`flui_widgets::Scene3dView` builds it:

```rust
Scene3dView::new(scene).on_pick(|ctx, hit: SceneHit| { /* hit.instance_index, hit.uv, … */ })
```

With `on_pick` set it wraps the view in a `GestureDetector` whose `on_tap_up` raycasts at the
lift's local position in the viewport that `RenderScene3dView::size_for` gives the constraints a
`LayoutBuilder` reads, the function the view sizes itself by, and calls `on_pick` when the ray
meets a mesh. The view is not `PartialEq` (it holds a callback), so it rebuilds with its parent.
A scene's meshes are not assistive-technology nodes: an application that makes them pickable
describes the view with a `Semantics` of its own.

### 3. Live 2D content on a mesh is a child subtree recorded before the scene

A mesh material's surface is a child subtree of the scene view, which the engine records into an
offscreen of its own before the scene's pass samples it, in the live-surface order of ADR-0432;
like a captured picture's, that offscreen is a pool texture until a scene's surfaces lower onto
the frame graph (the ADR-0429 entry in `docs/gaps.md`). Hit testing continues from a `SceneHit`
on that mesh: its `uv` times the surface's logical size, and past a side what the material shows there (ADR-0609), is
the child's local position, and the walk enters the child there, so the
child's own widgets take the pointer. It replaces `SurfaceContent::Picture` captured by hand for
live widgets; a picture stays for static content. ADR-0438 decides the seam (a
`MeshSurfaceLayer` recorded under a minted `MeshSurfaceId`, a `SurfaceContent::Layer` that names
it, `Scene3dView::surface`) and what it does not carry yet.

### 4. The SDK and the facade publish the scene types

`flui_painting::scene3d` is re-exported whole at `flui::painting::scene3d` and
`flui_sdk::painting::scene3d`, the same module at both paths (ADR-0088 §4). Its types are FLUI's
own and name no upstream type (ADR-0089 §2). `Transform3d` and `Scene3dView` are in the
`flui::widgets` catalog, each with a gallery page (ADR-0409).

### Consequences

- Good, because a tilted card is the flat card: a text field on it edits and a button presses,
  with no capture: hit testing and input read the live tree.
- Good, because a scene view composes with what lies behind it: an empty background hits nothing.
- Bad, because under a camera the GPU engine draws the card's subtree into an offscreen each frame
  and composites it through a per-fragment projective resample (ADR-0437), so text on a card
  magnified past twice its size softens; a turn about X or Y without a camera flattens onto the
  plane and draws through the 2D pipelines. `docs/gaps.md` ("Nested 3D
  transforms flatten") states what is left.
- Bad, because `Scene3dView` clones its scene into the tap callback on each layout; a `Scene3d`
  shares its meshes, so the copy is the instance list.
- Neutral, because `CardScene3d` stays a canvas value with no widget: live content tilts through
  `Transform3d`, and a card scene of pictures is drawn by a `CustomPaint`.

### Confirmation

- `flui-widgets`: `transform_3d::a_turned_card_is_hit_where_its_live_children_are_drawn` (a card
  turned 55 degrees under a camera 800 px away: the layer carries the perspective row, the far
  edge is drawn shorter, a tap at the button's projected centre presses it once, a tap 0.4 px
  inside each projected vertical edge presses it and 0.6 px and 1 px outside do not, the field
  takes focus from a tap where it is drawn and receives committed text; the points are projected
  through the pipeline's `RenderGeometry::to_window`) and
  `transform_3d::a_card_turned_past_a_quarter_turn_is_hit_on_its_mirrored_back` (§1's back-face
  rule).
- `flui-widgets`: `scene3d_view::a_tap_on_a_mesh_picks_it_and_a_tap_beside_it_reaches_behind`
  (the cube's instance is picked, and the empty corner reaches a `GestureDetector` behind the view
  in a `Stack`).
- `flui-objects`: `harness_scene3d_view_paints_its_scene_and_is_hit_only_on_a_mesh` (size, one
  `DrawOp::Spatial` over the box, hit over the cube and not the corner, repaint only for an unequal
  scene) and the view's row of `tests/harness/configuration.rs`.
- `flui-sdk`: `tests/surface.rs` names `flui_sdk::painting::scene3d` and holds it the same module
  as `flui::painting::scene3d`.
- `flui-gallery`: `every_catalog_export_is_shown_or_classified` and
  `every_page_opens_at_its_route_and_settles` over the `transform-3d` and `scene3d-view` pages.
- §3: the tests [ADR-0438](ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md)
  names under Confirmation, among them
  `scene3d_view::a_tap_on_a_button_drawn_on_a_mesh_reaches_the_button`.
