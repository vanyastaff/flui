# ADR-0573: Every light of a 3D scene that casts a shadow draws it into its tiles of one depth atlas

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-29: §3 names the cut-outs beside the batches (ADR-0583 §3).
- **Supersedes:**
  [ADR-0435](ADR-0435-a-scene3d-shades-eight-punctual-lights-in-one-forward-loop-and-its-environment-as-sh9-radiance-through-a-precomputed-dfg-table.md)
  §2 only (the clause that point and spot lights cast no shadow);
  [ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md)
  §2 only (the clause that one shadow map of one size serves all scenes)
- **Related:**
  [ADR-0432](ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md)
  (scenes that share a target run one after another),
  [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (the batches a shadow draws and the region its matrices lie in),
  [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  (the shadow of a cut-out),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger that counts and evicts an atlas),
  [ADR-0473](ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md)
  (a still scene draws no shadow again)
- **Sources:** Bevy 0.18.0, `crates/bevy_pbr/src/render/light.rs` lines 772 to 821 (a cube array for
  point lights, one cube on WebGL2) and `shadows.wgsl` lines 19 to 60 (the lift by a texel's size at
  the light's distance); Godot 4.6, `doc/classes/ProjectSettings.xml` lines 3128 to 3147 (an atlas of
  4096, 2048 on mobile, in quadrants divided by settings); three.js r185,
  `src/renderers/webgl/WebGLShadowMap.js` (a cube of its own for each point light, a pass for each
  face); Filament 1.68.0, `ShadowMapManager.cpp` lines 207 to 215 (six independent maps for a point
  light) and 463 to 478 (the maps of one layer in one pass)

## Context and problem statement

One directional light of a `Scene3d` casts a shadow: the first that asks for one. A lamp on a table
lights the wall behind a vase as if the vase were not there, and a second sun does the same without
a word to the author. How do up to four directional and eight point and spot lights cast shadows, on
every backend FLUI draws with, WebGL2 included, at a cost a user interface can pay?

## Decision drivers

- A light the scene shades with casts a shadow where it asks for one: no second, lower limit drops it.
- One bind group layout and one pipeline, whatever the lights (ADR-0434, ADR-0456): a light that
  begins to cast builds nothing on a frame.
- Few passes. Each one is a load and a store of its target on a tile-based GPU.
- The memory of a scene with one casting light stays 4 MB, and the most a scene can ask for is
  bounded and in the ledger.
- WebGL2 has no cube arrays, and 16 texture units for a fragment shader.

## Considered options

1. One 2D depth atlas, a tile for each view of each light, all drawn in one pass.
2. A 2D array for flat lights and a cube array for point lights (Bevy).
3. A map for each light, a cube for each point light (three.js).
4. A 2D array, a layer for each view.
5. Shadows by tracing rays through the meshes' hierarchies in the fragment shader.

## Decision

Chosen option: 1, because it draws every light in one pass through one binding, on WebGL2 as on Metal.
Option 4 keeps every light there too, in up to 52 passes.

### §1 A light asks for its shadow

```rust
pub struct PointLight3d { /* … */ pub casts_shadows: bool } // false by default
pub struct SpotLight3d { /* … */ pub casts_shadows: bool }  // false by default
impl PointLight3d { pub const fn shadows(self, casts_shadows: bool) -> Self }
impl SpotLight3d { pub const fn shadows(self, casts_shadows: bool) -> Self }
```

Every light the shader reads that asks for a shadow casts one: four directional and eight point and
spot lights.

### §2 The atlas holds every light, exactly

A directional light and a spot light draw into one tile, a point light into six, one for each face
of the cube around it. A cell is a square of the atlas; a flat light's tile is two cells a side and a
cube's face is one. The most lights a scene shades with take `4·4 + 8·6 = 64` cells, which is the
largest atlas, so none is refused:

| Cells asked for | Atlas | Cell | Memory |
|---|---|---|---|
| up to 4 (one flat light) | 1024 × 1024 | 512 | 4 MB |
| up to 8 (one point light) | 2048 × 1024 | 512 | 8 MB |
| up to 16 | 2048 × 2048 | 512 | 16 MB |
| up to 64 | 2048 × 2048 | 256 | 16 MB |

The cells are taken along a Morton curve, the flat lights' first, so every tile is a square and no
search for room is made: `ShadowPlan::plan` (`replay/scene3d/shadows.rs`) is one walk over the
lights. A spot light wider than 60° from its axis is drawn as a point light, because one flat tile
spreads its texels thin at the rim of such a cone.

### §3 One pass draws the views, and a view leaves out what it cannot see

The matrices of the views follow the scene's uniforms in its region, 256 bytes apart. The shadow pass
clears the atlas once, then for each view sets its viewport and the offset of its matrix and draws the
batches ADR-0434 made, then the cut-outs, which read their alpha (ADR-0583 §3). A mesh whose instances
all lie on the far side of one plane of a view is not drawn in it, so a point light above a table draws
the table into one face and not into six.

A double-sided mesh casts from both faces and any other from the faces turned to the light, so a lamp
inside its own bulb is not dark.

A light at a point casts from a ten-thousandth of its reach to the farthest corner of what the scene
draws, and no farther than its range; and from two millionths of the way to that corner where the range
is short, since the `f32` positions of a triangle that wide tell no less apart.

### §4 The shader reads the view a surface falls in

A flat light projects the surface by its matrix. A point light takes the axis its offset is longest
along, which names the face, and divides the other two by it: no matrix and no cube texture. The tile
of a light at a point is drawn two texels wider on each side than the light needs, and the four taps
of the filter are clamped to it, so no light reads another's depths.

A texel of a light at a point covers more of the world the farther it is, so the surface is lifted
off itself along its normal by the width of a texel at that distance, up to three where the light
grazes it, before it is compared. A directional light keeps its constant bias.

### Consequences

- Good, because a scene's shadows are one pass, one texture and one bind group for one light and for
  twelve, on every backend.
- Good, because the shadow of a light is found by arithmetic, so the tiles are tested without a GPU.
- Bad, because a point light's face has 512 texels, and 256 in a scene with many casting lights: its
  shadow is coarser than a directional light's. Percentage-closer filtering softens it by a texel;
  a shadow that softens with distance is not drawn.
- Bad, because the cells halve past sixteen: a sun beside three casting lamps has a tile of 512 texels in
  place of 1024.
- Bad, because a light at a point does not cast what stands nearer to it than a ten-thousandth of the
  way to the farthest corner of the scene: 7 cm in one with a ground a kilometre wide. A finite `range`
  brings it nearer. Depths reversed from far to near would lift the limit, but not on WebGL2, whose
  clip space takes the precision away again.
- Bad, because a view tests a mesh's instances together: a thousand cubes around a lamp are drawn
  into all six faces.
- Bad, because a scene whose lights move between two sizes keeps two atlases until one is 60 draws
  old.
- Neutral, because the scene's uniforms grow from 960 to 2048 bytes, of the 16 KiB WebGL2 grants.

### Confirmation

- `tests::scene3d_shadows_readback::a_shadow_falls_where_the_rays_past_the_blocker_end` (each kind
  of light against the geometry), `a_ball_does_not_darken_the_side_a_lamp_lights`,
  `a_point_light_casts_through_every_face_and_across_their_edges`,
  `the_last_of_twelve_casting_lights_casts_its_shadow`,
  `a_blocker_near_a_lamp_casts_over_a_wide_ground`, `a_double_sided_mesh_casts_from_behind` and
  `the_scenes_of_one_frame_each_read_their_own_shadows`.
- `the_tiles_of_every_mix_of_lights_lie_apart_in_the_atlas`,
  `a_view_leaves_out_what_stands_outside_it` and `a_tile_goes_two_texels_past_the_edge_of_its_light` in
  `replay/scene3d/shadows.rs`.
- `scene3d_instancing::a_lamp_draws_its_shadows_in_one_pass_and_a_mesh_in_the_faces_that_see_it`.

## Pros and cons of the options

### 1. One atlas

- Good, because one 2D depth texture is what every backend has.
- Good, because a tile is a viewport: a light more or less changes no pipeline and no pass.
- Bad, because the filter has to be kept inside its tile by hand.

### 2. Two arrays

- Good, because the hardware filters across the edges of a cube.
- Bad, because WebGL2 has no cube arrays, so there Bevy draws the shadow of one point light and
  leaves the others without.
- Bad, because every view is a layer, and a layer is a pass: 52 of them at the most.

### 3. A map for each light

- Bad, because twelve lights are twelve bindings of the sixteen a fragment shader has on WebGL2,
  beside those of the material, and as many groups to make when a light is added.
- Bad, because a point light is six passes.

### 4. A layer for each view

- Good, because no filter reads past a layer.
- Bad, because every layer is a pass and all have the size of the largest.

Four views of a tetrahedron in place of the six of a cube (a variant of options 1 and 4) save two
views, but each is wider than a right angle and not square, so its tile wastes texels and the face of a
surface is found by four dot products in place of its longest axis.

### 5. Rays

- Good, because the shadow has no texels.
- Bad, because the hierarchies would have to be on the GPU, in storage buffers WebGL2 lacks, and a
  fragment would walk one for each instance.

## More information

Revisit the size of a face when a scene shows a point light's shadow larger than its texels: a light
could then take the cells its place on the screen earns, as Godot's quadrants do by hand.
