# ADR-0611: A mesh has two sets of texture coordinates in the bytes of one

- **Status:** Implemented (2026-12-30)
- **Revised:** 2026-12-30: §2 gives the maps at the second coordinates a way of their own to be read.
- **Date:** 2026-12-30
- **Related:** [ADR-0607](ADR-0607-the-colours-of-vertices-take-the-room-half-a-tangent-leaves.md)
  (the bytes of a vertex on the device),
  [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  (a ray and a shadow read the base colour),
  [ADR-0609](ADR-0609-a-texture-ends-as-its-material-says-and-an-interface-ends-at-its-sides.md)
  (what a map shows past its sides and from near)
- **Sources:** glTF, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `specification/2.0/Specification.adoc:1700`, `:2661`; WebGPU,
  `gpuweb/gpuweb@375fd01398683db48c8b2fadab482d0abce0a9d9` `spec/index.bs:10121`; Bevy,
  `bevyengine/bevy@dcba42879860faf8513a4b53c1cc2b8b04567c04` `crates/bevy_pbr/src/pbr_material.rs:40`, `:806`,
  `crates/bevy_gltf/src/loader/mod.rs:1092-1095`, `:1117`,
  `crates/bevy_gltf/src/loader/gltf_ext/material.rs:55-76`; three.js,
  `mrdoob/three.js@d87745a154ea3690be879fb728b812cabfcfd9cb` `src/textures/Texture.js:120`,
  `src/renderers/webgl/WebGLPrograms.js:285-316`, `:402-404`, `:460-469`,
  `src/renderers/shaders/ShaderChunk/uv_vertex.glsl.js`, `examples/jsm/loaders/GLTFLoader.js:2143-2157`; Filament,
  `google/filament@4ba9a34739acd325f3fad13cbd5fde3ca8b33eac` `docs_src/src_markdeep/Materials.md.html:1582`

## Context and problem statement

A tool that bakes shade gives a model two sets of texture coordinates: the bricks of a wall repeat along the first, and
the shade in its corners lies once over the second. glTF asks a reader for both ("client implementations **SHOULD**
support at least ... `TEXCOORD_0`, `TEXCOORD_1`") and lets each map name its set, and move it by
`KHR_texture_transform`. A `Mesh3d` had one set, so the `.glb` reader left out every map that did not share the
coordinates of the first: the shade was lost, or the glow. Where does a second set go, which map reads it, and what
does a mesh without one pay?

## Decision drivers

- A file is shown as it says, for the two sets glTF asks for.
- A mesh with one set costs no more than before: the bytes of a vertex on the device, the bytes a bent mesh writes in
  each frame, the attributes, the pipelines, the draws.
- WebGL2 and WebGPU guarantee 16 vertex attributes, of which 15 are taken (ADR-0607).
- One statement of what is transparent, read alike by the light, the shadow and a ray (ADR-0583).
- The defects others live with: a program for each choice of sets (three.js, `WebGLPrograms.js:460`), one transform
  for all the maps, with a warning where the file has more (Bevy, `loader/mod.rs:1117`).

## Considered options

1. A second pair in every vertex, in the room a normal laid on an octahedron leaves.
2. Eight more bytes in every vertex.
3. A buffer of its own for the second set, and a twin of each pipeline that reads it.
4. A transform and a set for each map, in the material.

## Decision

Chosen: option 1.

### §1 A mesh has a second set for each vertex, or none

```rust
impl Mesh3d {
    pub fn with_second_uvs(self, uvs: Vec<[f32; 2]>) -> Result<Self, MeshError>;
    pub fn second_uvs(&self) -> Option<&[[f32; 2]]>;
}
```

They stand beside the vertices, as the colours, joints and targets do, and stay with them where those move a vertex.

### §2 A material names the maps it reads there

```rust
#[non_exhaustive]
pub enum MaterialMap { MetallicRoughness, Normal, Emissive, Occlusion }
#[non_exhaustive]
pub struct SecondMaps { pub maps: MaterialMaps, pub wrap: [TextureWrap; 2], pub pixelated: bool }
impl SecondMaps { pub fn new(maps: impl IntoIterator<Item = MaterialMap>) -> Self; /* `wrap`, `pixelated` */ }
impl<const N: usize> From<[MaterialMap; N]> for SecondMaps;  // and from `MaterialMaps`
pub struct PbrMaterial { /* … */ pub second_maps: SecondMaps }
impl PbrMaterial { pub fn at_second_uvs(self, maps: impl Into<SecondMaps>) -> Self; }
```

The base colour is no `MaterialMap`: it is read at the first set, always. So what is transparent, where an interface
lies on a surface and where a ray meets it depend on one set, and no code that asks for them changes. A map named on a
mesh without a second set is read at the first, as the others there are.

What the maps show past their sides and from near goes with the coordinates (ADR-0609): `wrap` and `pixelated` of the
material are for the first, those of `SecondMaps` for the second. Bricks that repeat lie under shade that ends, and an
interface that ends at its sides has bumps that repeat. A set repeats unless told otherwise, since no interface lies
there. The engine binds a sampler for each map, seven in the shader of a surface where WebGPU and WebGL2 guarantee
sixteen, so the choice adds no pipeline and no read of a texture.

### §3 A vertex on the device stays at 48 bytes

A normal takes 4 bytes in place of 12: its place on an octahedron laid flat, as `snorm16x2`. The 8 it leaves hold the
second pair, equal to the first where the mesh has none. Both pairs are one attribute of four floats, so no attribute is
added, and the shadow of a cut-out goes on reading the first two. A normal keeps its direction to 0.005 degrees.

The choice of a map is a bit beside where the finish of a surface is found, in a part of the instance that was there. The
shader picks the coordinates by `select`, which is no branch, so the steps a texture is read at stay in uniform control
flow. Instances whose maps lie at different sets draw in one batch where they share the maps and how those are read.

### §4 A `.glb` brings two pairs, whatever makes them

What a map is read at is its set and its transform together. The first map of a material, in the order base colour,
metallic-roughness, normal, emissive, occlusion, gives the first pair, and the first that differs gives the second; the
reader applies the transforms, so a file that moves two maps of one set apart is shown right too. A map at a third pair
is left out, and the glow it would have placed with it. Each pair has the sampler of its first map. Tangents the file
does not state go along the pair the normal map is read at. A primitive without the set a map names reads the corner
of its picture there, at either pair.

### Consequences

- Good, because a mesh with a second set and one without draw with one pipeline and take the same bytes.
- Good, because a file with two transforms is right without a transform in the material.
- Neutral, because `encode_single_mesh_glb` writes the first set alone, and every map at it.
- Bad, because a normal is no longer exact to the bit of the file, and the vertex shader unfolds it.
- Bad, because a material read from a file fits the meshes of that file: put on another mesh, its transforms are gone.
  That was so with one pair.

### Confirmation

- `scene3d_second_uvs` of `flui-painting`, `the_maps_of_a_file_lie_at_two_pairs_of_coordinates`,
  `a_map_without_coordinates_shows_its_corner`, `a_target_goes_along_the_map_of_the_normals`,
  `a_file_states_how_its_maps_are_read`, the row
  "second coordinates" of `seam_records`.
- `flui-engine`: `a_map_is_read_at_the_coordinates_its_material_names`, on Vulkan and GL, for a mesh at rest and one that
  bends; `a_normal_keeps_its_direction`; the assertion that a vertex has 48 bytes.

## Pros and cons of the options

### Option 1: in the room of the normal

- Good, because every mesh goes one way through the device.
- Bad, because a mesh with one set holds it twice, in bits of a normal nobody saw.

### Option 2: a wider vertex

- Good, because a normal keeps its floats.
- Bad, because each mesh pays 17 percent more memory and fetch, and a bent one writes as much more in each frame, for
  coordinates most do not have.

### Option 3: a buffer and a twin

- Good, because a mesh with one set holds nothing. Filament compiles a material for the attributes it requires, and
  three.js a program for the sets its maps name.
- Bad, because each pipeline that shades a surface has a twin to compile and to keep, and it needs the last of the 16
  attributes.

### Option 4: a transform and a set for each map

- Good, because any number of transforms fits a material, and a program may move one. three.js has a set and a matrix
  on each texture.
- Bad, because it does not answer where the second set is, which this record has to. It can be added over it: four
  matrices of six numbers in each material, and as many coordinates to pass between the two shaders.
