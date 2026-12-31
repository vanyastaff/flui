# ADR-0607: The colours of vertices take the room half a tangent leaves

- **Status:** Implemented (2026-12-30)
- **Revised:** 2026-12-30: §2 states the vertex as [ADR-0611](ADR-0611-a-mesh-has-two-sets-of-texture-coordinates-in-the-bytes-of-one.md)
  has it, whose normal leaves room for a second set of texture coordinates.
- **Date:** 2026-12-30
- **Related:** [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (the vertex attributes of a mesh and its instances),
  [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  (what an alpha means),
  [ADR-0592](ADR-0592-a-mesh-that-bends-at-its-joints-is-bent-once-before-the-passes-that-draw-it.md)
  (the vertices of a bent mesh are written in each frame)
- **Sources:** glTF 2.0, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `specification/2.0/Specification.adoc:1700-1708`, `:1835`, `:1952`, `:2701-2706`; Bevy,
  `bevyengine/bevy@0438cc105c4d53f3f640a20e9604df241fd52028` `crates/bevy_mesh/src/mesh.rs:299-312`, `:409`,
  `crates/bevy_pbr/src/render/mesh.rs:3472-3474`; three.js,
  `mrdoob/three.js@33f7dedd58bd75e16e468e7c84cd7fa6a70ee888` `src/renderers/webgl/WebGLPrograms.js:322-323`,
  `examples/jsm/loaders/GLTFLoader.js:3689-3693`; WebGPU, "Vertex formats" (`snorm16x4`, `unorm16x4`),
  <https://www.w3.org/TR/webgpu/#vertex-formats>

## Context and problem statement

A low-poly model often has no texture at all: its colours are in its vertices. glTF multiplies them into the base
colour (`COLOR_0`), and asks every reader to do so. FLUI passed them over, so such a model was drawn white. Most
meshes have no such colours. Where do they go, and what does a mesh without them pay?

## Decision drivers

- A mesh without colours costs no more than before: the bytes of a vertex on the device, the bytes a bent mesh
  writes in each frame, the pipelines, the draws.
- WebGL2 and WebGPU guarantee 16 vertex attributes, of which 14 were taken.
- One statement of what is transparent, read alike by the light, the shadow and a ray (ADR-0583).
- A colour in linear light has 8 bits too few in the dark: the steps show.
- The defects others live with: a material is copied for the meshes with colours (three.js,
  `GLTFLoader.js:3689`), and a program or pipeline has a twin for them (three.js, Bevy).

## Considered options

1. The colour in the vertex on the device, in the room a tangent of shorts leaves.
2. Four more bytes or eight in every vertex.
3. A buffer of its own for the colours, and a twin of each pipeline that reads it.
4. A texture an application or the reader makes of the colours.

## Decision

Chosen: option 1.

### §1 A mesh has one colour for each vertex, or none

```rust
pub struct VertexColor3d([u16; 4]);         // linear shares and alpha
impl VertexColor3d { pub const WHITE; pub fn linear([f32; 4]) -> Self; }
impl From<Color> for VertexColor3d;         // out of sRGB
impl Mesh3d {
    pub fn with_colors(self, colors: Vec<VertexColor3d>) -> Result<Self, MeshError>;
    pub fn colors(&self) -> Option<&[VertexColor3d]>;
}
```

They stand beside the vertices, as joints and targets do, and stay with them where those move a vertex. The type
keeps an `sRGB` colour, which an application writes, apart from the linear shares a file states. Sixteen bits hold
each `sRGB` level of 8 bits apart.

### §2 A vertex on the device stays at 48 bytes

A tangent takes 8 bytes as `snorm16x4` in place of 16, and the colour the other 8 as `unorm16x4`, white where the
mesh has none. A tangent is stored with its largest part at one, since only its direction and its side are read;
a short holds it within 1/32767 of that part. The normal takes 4 bytes, and the other 8 of its floats hold the second set
of texture coordinates (ADR-0611). The colour is attribute 14, the fifteenth of the 16.

### §3 The colour is a factor of the base colour, its alpha too

The shader multiplies it in, in linear light, after the triangle has mixed it. The alpha is one factor of that
`AlphaMode` speaks of. A cut-out ends where the product meets its cutoff, with an edge as smooth as that of a
texture, and its shadow and a ray end there too. The levels of a texture after the first hold how much of it is
there at the cutoff of the material (ADR-0585), so there the vertices leave out what they take below the cutoff,
and do not thin out the rest. A surface of `AlphaMode::Painted` with a vertex that is not opaque is drawn as one with a
texture is: after the solid ones, from the farthest. Whether one of `Painted` or `Blend` is translucent as a whole stays
with its material.

### §4 A `.glb` brings them

`COLOR_0` is read of three or four parts, in floats or in integers without a sign, the filter `COLOR` of
`KHR_meshopt_compression` with it, and `encode_single_mesh_glb` writes it. Colours in a morph target, which glTF
lets a reader leave, are not read.

### Consequences

- Good, because a mesh with colours and one without draw with one pipeline, and in one batch where they are one
  mesh.
- Good, because no mesh takes more memory or a wider fetch than before.
- Neutral, because one attribute is left of the 16. What an instance gains next goes into a part of its vectors
  that is free, or to option 3 of ADR-0434.
- Bad, because a tangent is no longer exact to the bit of the file. The normal map it turns has 8 bits.

### Confirmation

- `scene3d_vertex_colors`: `a_colour_holds_shares_of_linear_light`, `colours_are_a_part_of_a_mesh`,
  `a_file_states_the_colours_of_its_vertices`, `colours_are_written_as_they_are`,
  `a_ray_goes_through_what_the_vertices_leave_out`; `scene3d_glb_packed`: `a_filter_is_turned_back`.
- `flui-engine`'s `scene3d_vertex_colors_readback`: `a_colour_of_vertices_is_that_of_their_surface`,
  `a_bent_mesh_keeps_its_colours`, `a_cut_out_ends_where_its_vertices_say`, `the_edge_vertices_make_is_smooth`,
  `the_vertices_of_a_far_cut_out_count`, `a_cutoff_of_nothing_leaves_nothing_out`,
  `what_is_behind_translucent_vertices_shows`, `a_colour_ends_at_its_vertices`; `a_tangent_keeps_its_direction`,
  and the assertion that a vertex has 48
  bytes.

## Pros and cons of the options

### Option 1: in the room of the tangent

- Good, because every mesh goes one way through the device.
- Bad, because a mesh without colours holds eight bytes of white in each vertex, which were bits of a tangent
  nobody saw.

### Option 2: a wider vertex

- Good, because a tangent keeps its floats.
- Bad, because each mesh pays 8 or 17 percent more memory and fetch, and a bent one writes as much more in each
  frame, for colours most do not have.

### Option 3: a buffer and a twin

- Good, because a mesh without colours holds nothing. Bevy and three.js do so.
- Bad, because each of the fourteen pipelines of a scene that read a vertex's surface has a twin to compile and to
  keep, and meshes of both kinds take turns at the pipeline.

### Option 4: a texture

- Good, because the engine does not change.
- Bad, because a triangle needs texels of its own, a mesh with colours and a texture needs a second set of
  coordinates, and it costs more memory than the colours.
