# ADR-0592: A mesh that bends at its joints is bent once, before the passes that draw it

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-30: the front of a mirrored mesh is its outside; a ray finds a bent mesh by its tree; a
  vertex follows up to sixteen joints (§1, §4), where it followed four.
- **Related:** [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (batches of instances and the frame buffer),
  [ADR-0438](ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md)
  (a surface on a mesh, entered by the ray's UV),
  [ADR-0573](ADR-0573-every-light-of-a-3d-scene-that-casts-a-shadow-draws-it-into-its-tiles-of-one-depth-atlas.md)
  (as many as 52 views of the shadows),
  [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  (a cut-out drawn twice at one depth),
  [ADR-0588](ADR-0588-a-model-keeps-its-nodes-and-an-animation-answers-a-scene-for-each-moment.md)
  (a model and its moments)
- **Sources:** glTF 2.0, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `specification/2.0/Specification.adoc:2017-2092`, `:2243-2280`; flutter_scene,
  `bdero/flutter_scene@2dc99664966035be003851e1b507f30b19907be9` `packages/flutter_scene/CHANGELOG.md`;
  three.js, `mrdoob/three.js@32775c9d16b08dcf2ddd52b867bd20caa800dbc2` `src/objects/Skeleton.js`,
  `src/objects/SkinnedMesh.js`; Bevy, `bevyengine/bevy@34173c2be03db30f328db9d6e9099c37568cf964`
  `crates/bevy_pbr/src/render/skin.rs`; Filament,
  `google/filament@4ba9a34739acd325f3fad13cbd5fde3ca8b33eac`
  `libs/filabridge/include/private/filament/EngineEnums.h`

## Context and problem statement

A character in a `.glb` is one mesh whose vertices follow the nodes of a skeleton, each some of them
by a share. A `MeshInstance3d` had one transform for all of its vertices, so such a model moved as a
statue. A scene draws a mesh several times in a frame: into the depth atlas from up to 52 views, in the
colour pass at one or four samples, a cut-out twice, a translucent one into its own targets. Where does a
vertex get its bent place, so that every one of these passes and every ray agrees on it?

## Decision drivers

- One answer for all: a pass that bends otherwise than another tears a shadow from its caster and a
  cut-out from its depth. The hit test and the surfaces of ADR-0438 are answers too.
- Every target: WebGL2 has no storage buffer and no compute, and Vulkan on phones is where others found
  joint textures stale or slow (flutter_scene `CHANGELOG.md:190`, `:365`).
- Start-up: the pipelines of a scene are built before its first frame, so a variant for joints doubles them
  for every application that shows a cube.
- The number of joints of a file is the file's, not a constant of the engine.
- The defects others record: weights that do not sum to one stretch a mesh to the origin (`:483`), a small
  skeleton in a texture too narrow for it (`:628`), clones that all take the last pose (`:772`), a mesh culled
  by the box it had at rest (`:347`).

## Considered options

1. The mesh is bent once in a frame into vertices of its own, by the CPU, and every pass draws those.
2. The vertex shader bends, from the matrices of the joints in a uniform buffer or a texture.
3. A compute pass bends into a vertex buffer.
4. The UI thread bends, and the scene holds a new mesh.

## Decision

Chosen: option 1.

### §1 A mesh has joints, an instance a pose

`Mesh3d::with_joints(MeshJoints)` states the joints of each vertex and their weights. A list may name any number of
them, and a mesh keeps the sixteen of each vertex with the greatest shares (`MAX_VERTEX_JOINTS`), taken to a sum of
one. What bends a vertex is a loop on the CPU, so no shader or vertex format sets that limit: it bounds what a
frame, a ray and the tree of a mesh pay for a small file that names thousands for each. `MeshJoints` is one list
for the mesh with the end of each vertex in it, collected from an iterator of `(joint, weight)` for each vertex;
`VertexJoints`, four of them as glTF has a row, is one such.

`MeshInstance3d::posed(SkinPose3d)` states where the joints are: for each, the map from the
mesh as it was made. The transform of the instance comes after it. A mesh without a pose is drawn as it was
made, and so is a vertex whose joint the pose does not state: there is no pose that fits no mesh.

A pose is a value, shared by its clones and compared by its numbers. It is in the content hash of the scene,
so an image of a scene is kept while its poses stay.

### §2 `flui-painting` bends, whoever asks

`MeshInstance3d::bent_vertices` answers the vertices where they are shown. The engine writes them into a
vertex buffer, and a surface on the mesh is placed by it.
`MeshInstance3d::bounds` is the box around the reach of each joint in the pose, which holds the mesh, since a
vertex stands between the places its joints take it to. It bounds the shadows, orders the instances, and is
the box a child on a curved mesh stands in. A pose whose box is past an `f32` makes a scene that is not
drawn, as a transform past one does.

A ray goes down the tree of the mesh as it was made. The vertices under a node stand in the box around the
places its joints take the box of the node to, after the reach of the targets shown is added to it, so a ray
makes that box for the nodes it comes to and bends the corners of the triangles in the leaves it reaches, by
the arithmetic of `bent_vertices`. Nothing is made for a pose. The joints that each node follows are looked
up once for a mesh, by its first ray.

A normal goes by the cofactors of the blended map, so it stays square to a surface that a joint stretches.

The front of a triangle is the side its corners go around counterclockwise in the mesh, and it stays the
outside where the mesh is mirrored, as glTF has it for a node of a negative determinant
(`Specification.adoc:2201-2207`). `MeshInstance3d::is_mirrored` says so of an instance, by the sign of its
transform and by that of most joints the mesh follows; glTF takes the sign of the joints' common ancestor
(`:2250-2253`), which is the same where the joints below it mirror nothing.

### §3 The engine draws a bent mesh as a mesh

`BentVertices` bends the instances of a scene before its passes are prepared, into a buffer the scenes of a
frame share and later frames use again. An instance so drawn is a batch of its own with the triangles of
its mesh; those of a mirrored instance have their corners the other way around, in an index buffer of their
own, so no pipeline has a twin for them. No shader, pipeline, bind group or pass knows of joints. What does not fit a buffer of the device is
not drawn, and the image of such a scene is not kept. The room goes after eight draws that bend nothing.

The seam is the buffer: whatever fills it, by a compute pass where a device has one or with the offsets of
morph targets added before the joints, the passes stay as they are.

### §4 A skin of a file

`Scene3d::from_glb_bytes` and `Model3d::from_glb_bytes` read `skins` and every pair of `JOINTS_n` and `WEIGHTS_n`.
A mesh of a node with a skin follows the joints and not the node, as glTF says. The instances of one skin share a
pose. glTF asks a reader for the first pair alone (`Specification.adoc:1700`), and Bevy
(`bevyengine/bevy@0438cc105c4d53f3f640a20e9604df241fd52028` `crates/bevy_gltf/src/vertex_attributes.rs:379-384`)
and three.js (`mrdoob/three.js@33f7dedd58bd75e16e468e7c84cd7fa6a70ee888`
`examples/jsm/loaders/GLTFLoader.js:2393-2394`) take no other: a face or a shoulder that eight joints pull at is
then torn towards some of them. The rows are at most eight joints for each vertex a file may have, together, since a
small file may name one accessor many times.

The strongest four of eight, which a converter that knows only four keeps, was weighed: it holds the vertex at 24
bytes and moves it off the place its author saw. A joint outside the scene, a vertex that names a joint the skin
does not have and fewer matrices than joints refuse the file. So do more than 65 536 joints, 1 048 576 bent
vertices or 3 145 728 bent indices in all, what the largest mesh has, since a small file may place one mesh many
times.

### Consequences

- Good, because the passes cannot disagree, and a mesh that casts from many lights is bent once.
- Good, because a frame without a pose costs what it did, and the engine has no new pipeline.
- Good, because a skeleton has any number of joints up to 65 536.
- Bad, because the raster thread pays for each vertex: 10 000 of them with four joints each take
  0.24 ms on one core of a virtual machine, optimized as a release is, and with one joint each about as long.
- Bad, because a scene is bent and uploaded, 48 bytes a vertex, in each frame that draws it anew: one whose
  camera or light alone moves too, and once for each size it is shown at.
- Good, because a ray costs what it comes near: 12 µs for a mesh of 13 000 vertices on a spine of 41 joints
  and 15 µs for one of 52 000, where a mesh that nothing bends takes 1 µs. The first ray of a mesh takes 1.8
  and 5.9 ms.
- Bad, because the place of a child on the mesh bends the mesh again on the UI thread.
- Bad, because instances of one mesh in one pose are bent each on its own.

### Confirmation

- `scene3d_skins`: `a_vertex_stands_between_the_places_its_joints_take_it_to`,
  `a_normal_stays_square_to_what_a_joint_stretches`, `the_box_of_a_posed_mesh_holds_all_of_it`,
  `a_ray_meets_a_mesh_where_it_is_bent`, `a_surface_on_a_mesh_goes_with_its_pose`,
  `a_pose_is_a_part_of_what_a_scene_shows`, `joints_that_do_not_fit_a_mesh_are_refused`,
  `a_mesh_with_a_skin_follows_its_joints`, `a_joint_past_the_numbers_of_a_shader_draws_nothing`,
  `a_pose_past_the_numbers_of_a_shader_is_not_finite`, `a_child_is_hidden_and_sharp_by_the_pose`,
  `a_file_bends_no_more_than_the_largest_mesh_has`, `joints_of_either_width_are_read`,
  `a_vertex_follows_every_joint_its_file_states`, `a_vertex_keeps_the_joints_with_the_greatest_shares`,
  `a_file_names_no_more_joints_than_eight_for_each_vertex_it_may_have`,
  `a_skin_gltf_does_not_allow_refuses_the_file`, `the_front_of_a_mirrored_mesh_is_its_outside`,
  `the_matrices_past_the_joints_of_a_skin_are_not_looked_at`.
- `scene3d_bent_rays`: `a_ray_meets_a_bent_mesh_where_it_is_shown`, to the bit against a mesh made in the shape; and
  `a_ray_asks_a_bent_mesh_for_the_vertices_near_it`, which counts them, and
  `the_box_of_a_node_holds_its_rounded_vertices`, both in `bent_rays.rs`.
- `flui-engine`'s `a_bent_mesh_is_drawn_as_one_made_so`: to the bit, against meshes made of the bent
  vertices, for what is opaque, blended and cut out, with its shadow;
  `the_scenes_of_one_frame_each_draw_their_own_bent_meshes`, `what_a_buffer_does_not_hold_is_left_out` and
  `the_room_for_bent_vertices_goes_when_nothing_bends`.

## Pros and cons of the options

### Option 1: bent once, by the CPU

- Good, because it is one loop over floats that a test reads back without a device, on every target.
- Good, because the hit test needs the same vertices on the CPU whatever the device does, as three.js bends
  each triangle a ray may meet (`SkinnedMesh.js:178-235`).
- Bad, because a crowd costs the CPU what a device would do in parallel.

### Option 2: in the vertex shader

- Good, because a pose is 48 bytes a joint to upload, and the device bends in parallel. Bevy, Filament and
  three.js do so.
- Bad, because each of the passes bends again, up to 52 times for the shadows alone.
- Bad, because a uniform buffer holds 256 joints at the size every device has (Bevy `skin.rs:28`, Filament
  `EngineEnums.h:182`), so a larger skeleton is split into draws (flutter_scene `CHANGELOG.md:190`), and a
  texture of joints (`Skeleton.js:276-286`) is fetched four times for each joint a vertex follows.
- Bad, because every mesh pipeline gets a twin, and the shaders a second input that must stay in step.

### Option 3: a compute pass

- Good, because it bends once and in parallel; flutter_scene does so while its rays are traced
  (`CHANGELOG.md:179`).
- Bad, because WebGL2 has no compute, so option 1 or 2 is needed beside it. It fits behind §3 where a
  measurement asks for it.

### Option 4: on the UI thread

- Good, because the engine does not change at all.
- Bad, because a new `Mesh3d` in each frame hashes its vertices, builds a tree for rays and is a new entry of the
  mesh cache, in each frame, where option 1 costs that thread what each ray comes near.
