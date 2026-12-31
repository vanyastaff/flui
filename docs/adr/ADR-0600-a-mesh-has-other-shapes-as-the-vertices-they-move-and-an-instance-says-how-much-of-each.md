# ADR-0600: A mesh has other shapes as the vertices they move, and an instance says how much of each

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Revised:** 2026-12-30: a ray asks for the vertices it comes near.
- **Related:** [ADR-0588](ADR-0588-a-model-keeps-its-nodes-and-an-animation-answers-a-scene-for-each-moment.md)
  (a model and its moments),
  [ADR-0592](ADR-0592-a-mesh-that-bends-at-its-joints-is-bent-once-before-the-passes-that-draw-it.md)
  (a mesh bent once, by the CPU, before its passes)
- **Sources:** glTF 2.0, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `specification/2.0/Specification.adoc:1419-1470`, `:1838-2016`, `:2214-2224`, `:3289-3327`; three.js,
  `mrdoob/three.js@33f7dedd58bd75e16e468e7c84cd7fa6a70ee888` `src/core/BufferGeometry.js:674-700`,
  `src/renderers/webgl/WebGLMorphtargets.js:28-60`; Bevy,
  `bevyengine/bevy@0438cc105c4d53f3f640a20e9604df241fd52028` `crates/bevy_mesh/src/morph.rs:12-22`,
  `:136-150`; Filament, `google/filament@4ba9a34739acd325f3fad13cbd5fde3ca8b33eac`
  `libs/filabridge/include/private/filament/EngineEnums.h:184-187`; flutter_scene,
  `bdero/flutter_scene@2dc99664966035be003851e1b507f30b19907be9` `packages/flutter_scene/CHANGELOG.md`

## Context and problem statement

A face smiles, blinks and speaks by morph targets: other places for some of its vertices, each mixed in by a
weight. A `.glb` states them for a mesh and animates their weights, and FLUI read neither, so a head with a
skeleton turned with a still face. ADR-0592 left the place for them: the vertices of an instance are written
once in a frame, whoever says where they are. How does a mesh hold its targets, and who says how much of each
is shown?

## Decision drivers

- A face has some fifty targets, a frame shows a few of them, and most move a few of its vertices. A frame
  costs what is shown, and the memory what is moved.
- One answer for every pass, the hit test, the box and a surface on the mesh (ADR-0592).
- An application drives a face by what it hears or by a slider, not by an animation of the file alone.
- The number of targets of a file is the file's: Bevy and Filament stop at 256.
- The defects others record: a mesh culled by a box that holds its targets at a weight of one and no further
  (flutter_scene `CHANGELOG.md:423`; three.js grows its box so), weights that animate while an unskinned mesh
  stands still (`:422`), a mesh drawn as made until its texture of offsets is there (`:191`).

## Considered options

1. A target holds the offsets of the vertices it moves, ascending by vertex. A frame adds those of the shown
   targets to the vertices, one target after another.
2. A texture of the offsets of every vertex in every target, read by the vertex shader.
3. The offsets of all targets gathered by vertex.
4. The application mixes, and makes a new mesh.

## Decision

Chosen: option 1.

### §1 A mesh has targets, an instance weights

`Mesh3d::with_morph_targets(Vec<MorphTarget3d>)` states the other shapes of a mesh. A `MorphTarget3d` is a list
of `VertexOffset3d`, a vertex and what is added to its position, normal and tangent, and may have a name, by
which an application finds it. `MeshInstance3d::morphed(MorphWeights3d)` states how much of each is shown, by
their order in the mesh. A weight is any finite number, below zero and past one included. One that is not
finite, and a target past the last weight, show nothing: there are no weights that fit no mesh.
`Scene3d::with_morph_weights` sets those of one instance of a scene, such as one a model answered.

The targets come first and the joints after them, as glTF has it. A normal and a tangent are taken back to a
length of one, and a vertex no shown target moves is that of the mesh to the bit.

### §2 The targets come before the joints of ADR-0592

`MeshInstance3d::bent_vertices` answers the vertices with their targets mixed in and their joints followed,
and `is_bent` whether either moves them. The targets shown are added one after another to a copy of the
vertices, so a frame costs the vertices and the offsets shown, however many targets share them. An instance
whose weights are all zero is not bent, and is drawn with the buffers of its mesh.

`MeshInstance3d::bounds` adds to the box of the mesh, or of each joint, the least and the greatest offset of
each target times its weight. The box holds the mesh at every weight; it is wider than it where targets move
different vertices.

The sums are kept in `f64`, which no sum of an `f32` times an `f32` is past, so targets that take a vertex far
apart leave it where they say. The box adds the same numbers in the same order and holds what is rounded of
them. A scene is drawn only where an `f32` holds the vertices, before their joints too.

A recorded scene is another where its weights are: the comparison of display lists reads every field of an
instance by its name, its pose and its weights with them, and names a mesh by its id, which tells its joints
and targets apart as well.

### §3 The targets of a file

A primitive's `targets` are read with their `POSITION`, `NORMAL` and `TANGENT`, their names from
`extras.targetNames`, and the weights at rest from the node or, where it states none, from the mesh. Offsets
of texture coordinates and colours, which glTF lets a reader leave, are not read. Where the file leaves the
normals or the tangents of the mesh to be computed, those of a target are computed from the vertices where it
takes them, less those of the mesh.

An animation of `weights` moves all those of a node, by the interpolation it states, and its channel is one of
a model beside those of its nodes.

`sparse` accessors, which glTF has for targets above all, are read for every use, and so is an accessor with
no view, whose elements are zeros. Indices without a view stay refused.

Targets of unlike number in the primitives of one mesh that have any, weights that are not one for each target
and values
that are not a row for each key refuse the file.

A small file may name one accessor in many targets and one mesh in many nodes, so three sums are bounded, and
a file past one is refused: 4 194 304 offsets that move a vertex in all its targets, as many in all the
instances that have weights, one more counted for each target there, and 67 108 864 vertices looked at in all
its targets, with the indices where normals
or tangents are computed. Before this record targets were passed over, so a file past those was shown without
them.

### Consequences

- Good, because a frame costs what it shows: 10 000 vertices with five of 52 dense targets shown take
  0.39 ms on one core of a virtual machine, optimized as a release is, and with all 52 shown 2.5 ms.
- Good, because an instance takes one buffer of its vertices in a frame, whatever the number of its targets.
- Good, because the hit test, a child on the mesh and the shadow go with the shape without a line of their own.
- Bad, because an offset takes 40 bytes, a target that moves positions alone too: the targets of a file may
  hold 168 MB.
- Bad, because the raster thread pays for it in each frame that draws the scene anew, as for joints.
- Bad, because a ray looks into each part of the mesh that the targets shown could take a vertex near to,
  by how far they take any vertex at most: 5 µs where a vertex goes a small part of the size of the mesh, and
  1.3 ms for 13 000 vertices where eight targets take each of them past it. It mixes a vertex anew for each
  triangle it looks at, so where many more such targets are shown it costs more than to mix the mesh once.
- Bad, because a shadow is fitted to a box wider than the mesh where many targets are shown.

### Confirmation

- `scene3d_morph_targets`: `a_vertex_goes_as_far_as_the_weights_of_its_targets_say`,
  `a_normal_turns_with_its_target`, `joints_bend_what_the_targets_made`,
  `the_box_of_a_changed_mesh_holds_all_of_it`, `weights_are_a_part_of_what_a_scene_shows`,
  `meshes_with_other_targets_are_other_meshes`, `a_list_reads_apart_by_the_shape_of_what_it_shows`,
  `weights_past_the_numbers_of_a_shader_are_not_finite`, `a_target_keeps_the_vertices_it_moves`,
  `targets_that_cancel_leave_a_mesh_in_its_box`,
  `a_target_that_does_not_fit_a_mesh_is_refused`, `a_node_says_how_much_of_each_target_is_shown`,
  `an_animation_changes_the_shape_of_a_node`, `offsets_stated_for_a_few_vertices_are_read`,
  `normals_a_file_leaves_out_go_with_its_targets`, `a_target_gltf_does_not_allow_refuses_the_file`,
  `a_file_has_no_more_offsets_than_a_detailed_face`.
- `flui-engine`'s `a_bent_mesh_is_drawn_as_one_made_so`: to the bit, against a mesh made in the shape, for what
  is opaque, blended and cut out, with its shadow.

## Pros and cons of the options

### Option 1: the vertices each target moves

- Good, because a target nobody shows is not read, and one that lifts a brow is as long as the brow.
- Good, because each target is one run in the order of the vertices, read once from its start.
- Bad, because a vertex that several shown targets move is written once for each.

### Option 2: a texture read by the vertex shader

- Good, because the device mixes in parallel. three.js, Bevy and Filament do so.
- Bad, because it holds every vertex of every target, moved or not (three.js `WebGLMorphtargets.js:50`): 52
  targets of 10 000 vertices with normals are 16 MB.
- Bad, because each pass mixes again, a pipeline gets a twin, and the CPU mixes besides for a ray, as
  ADR-0592 found for joints.

### Option 3: the offsets of all targets by vertex

- Good, because a vertex finds all its offsets in one place.
- Bad, because a frame reads past those of the targets it does not show, which are most of them.

### Option 4: a new mesh

- Bad, because it hashes, builds a tree for rays and fills a buffer of its own in each frame.
