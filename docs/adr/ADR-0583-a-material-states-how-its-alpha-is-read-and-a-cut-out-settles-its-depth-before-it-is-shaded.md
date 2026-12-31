# ADR-0583: A material states how its alpha is read, and a cut-out settles its depth before it is shaded

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-29: a cut-out keeps its area as it goes away, by ADR-0585; a ray goes through its holes.
  2026-12-30: the alpha of a surface has a part of its vertices (ADR-0607); the shader names the samples of a cut-out (ADR-0619).
- **Superseded-by:** [ADR-0585](ADR-0585-the-levels-of-a-cut-outs-texture-hold-how-much-of-it-is-there.md) §2 only for what is
  covered where a texture is read past its first level;
  [ADR-0619](ADR-0619-a-cut-out-names-the-samples-it-covers-each-by-where-it-lies.md) §1 and §2 only for how the depth of a cut-out becomes samples
- **Supersedes:** [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  §1 only for what sets batches apart and in which order the opaque pass draws them, and §4 only for
  which materials are translucent
- **Related:** [ADR-0435](ADR-0435-a-scene3d-shades-eight-punctual-lights-in-one-forward-loop-and-its-environment-as-sh9-radiance-through-a-precomputed-dfg-table.md)
  (materials and the glTF loader),
  [ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
  (an image is premultiplied as it is uploaded, but where its reader ignores alpha),
  [ADR-0573](ADR-0573-every-light-of-a-3d-scene-that-casts-a-shadow-draws-it-into-its-tiles-of-one-depth-atlas.md)
  (the shadow atlas)
- **Sources:** Khronos glTF 2.0, "Alpha Coverage" (`alphaMode`, `alphaCutoff`),
  `KhronosGroup/glTF@748284ce specification/2.0/Specification.adoc` lines 2916 to 2936; Filament,
  `google/filament@e617d5e7 shaders/src/surface_depth_main.fs` lines 33 to 35 (a masked material discards
  below its threshold in the depth pass)

## Context and problem statement

`PbrMaterial` said with `alpha_blend: bool` whether it is translucent. Every other material was drawn as
a painted surface: its texture's alpha blends over what is behind, and its depth is written wherever
that alpha is not zero. That suits a live 2D surface with soft edges, and is wrong for two of the three
modes a glTF file states. `OPAQUE` says the alpha is ignored, and FLUI let it cut holes. `MASK` says a
point is there or not by a cutoff, and FLUI blended the edge of a leaf over whatever was drawn before
it, so within one mesh a far leaf behind a near one's edge was missing. A shadow was cast by the whole
quad in every mode. How does a material say what its alpha means, and how is a cut-out drawn so that
its edge is smooth, its order does not matter and its shadow has its shape, on every backend, WebGL2
included?

## Decision drivers

- One statement of what alpha means: no pair of fields that can disagree.
- The picture of cut-outs does not depend on the order of instances or of triangles in a mesh.
- An edge at four samples is as smooth as that of geometry; at one sample it is where the cutoff puts it.
- A path for every backend: ESSL 3.00 has neither `gl_SampleMask` nor shading at each sample.
- A scene without a cut-out pays nothing: no draw, no pipeline, no byte of an instance.

## Considered options

1. Discard below the cutoff in the lit draw.
2. Alpha to coverage in the lit draw, the alpha sharpened to one pixel by its screen derivative.
3. The lit draw writes `sample_mask` from the sharpened alpha.
4. The depth of the cut-outs first, by alpha to coverage, then their light where the depth is equal.
5. A second colour target whose alpha is the coverage, beside the lit one with an alpha of one.
6. Alpha compared with a hashed threshold in every pixel.

## Decision

Chosen: option 4 at four samples, option 1 at one, and an enum in place of the flag.

### §1 `AlphaMode`

```rust
#[non_exhaustive]
pub enum AlphaMode {
    #[default]
    Painted,                 // blends over what is behind; a base alpha below one makes it translucent
    Opaque,                  // alpha is ignored
    Cutout { cutoff: f32 },  // there where alpha >= cutoff
    Blend,                   // the whole is translucent
}
impl PbrMaterial { pub const fn alpha_mode(self, mode: AlphaMode) -> Self; }
```

The alpha is that of the base colour, its texture's and the one the colours of the mesh have there (ADR-0607),
multiplied.

It replaces `PbrMaterial::alpha_blend`, field and method. A translucent instance is one of `Blend`, or of
`Painted` with a base alpha below one. The loader reads `OPAQUE`, a file's default, as `Opaque`, `MASK`
as `Cutout` with `alphaCutoff` or 0.5, and `BLEND` as `Blend`; the writer states the mode, `BLEND` for
what is translucent. A cutoff that is not finite makes the material not finite.

An image under `Opaque`, or under a cutoff of zero, is loaded with its texels as the file gives them and
not premultiplied, so a texel of alpha zero shows the colour it stores. A live surface, which is
premultiplied as it is drawn, shows its colours over black.

### §2 A cut-out is drawn twice at four samples

A batch has a `SurfaceKind`: `Solid`, `Painted`, `Translucent` or `Cutout`. The opaque pass draws the
solid ones, the cut-outs, then the painted ones from the farthest. A textured `Opaque` material is solid
and needs no order.

At four samples the cut-outs are drawn twice in that pass:

1. Their depth, with no colour written, at the samples the shader names (ADR-0619). It takes them from
   `(alpha - cutoff) / ramp + 0.5`, where `ramp` is how much the alpha changes in a pixel, at most twice
   the way from the cutoff to zero or to the alpha of a full texel, and what the vertices change in the pixel beside. So an empty
   texel covers nothing and a full one covers all; where the alpha does not change it is compared with
   the cutoff.
2. Their light, with an alpha of one, where the depth is equal. A pixel whose coverage is zero is
   discarded, for another surface may lie at that very depth behind a hole.

`vs_main` marks its position `@invariant`, so both draws have one depth. A sample shows the nearest leaf
that covers it, and no order shows.

At one sample a pixel is covered or not, and one draw compares the alpha and discards.

Past the first level of the texture the alpha is the share that is there, and is read so (ADR-0585).

How alpha is read and the cutoff take the two free components of an instance's normal matrix: it stays
160 bytes, and cut-outs of different cutoffs share a batch where they have one texture or none.

### §3 A cut-out casts its shape

Cut-outs are drawn into the shadow atlas by a pipeline whose fragment stage reads the base colour's alpha
and discards below the cutoff, with the group of their material bound beside the view's. It reads the
first level of the texture: the others hold how much is there, and a plant of a few texels in the atlas
would be compared as a whole. The batches of a mesh that are not cut-outs are drawn as one run without a
fragment stage. They come before the cut-outs in the order of batches, so a cut-out does not split the run.

### §4 The pipelines of cut-outs are built apart

`Scene3dPipelines::cutouts` is empty until a scene has a cut-out, and an entry of its own of the set
built ahead of the frames (`DeferredPipeline::Scene3dCutouts`).

### Consequences

- Good, because leaves of one mesh hide each other right at every sample, whatever their order.
- Good, because an `Opaque` file draws no holes, and its textured instances need no order.
- Bad, because at four samples the vertices of a cut-out are transformed twice, and its base colour is
  sampled three times.
- Bad, because an image is premultiplied in its eight bits: under a cutoff of a few hundredths the
  colours of the faintest texels that are there come out coarse.
- Bad, because a ray goes through the holes of an image of decoded pixels alone: it meets the whole mesh of
  a cut-out whose texture is `KTX2` blocks or a live surface, whose alpha the processor does not have.
- Neutral, because where another surface
  lies at the very depth of a cut-out, the pixels its edge crosses may show either.

### Confirmation

- `scene3d_cutout_readback`: `a_cut_out_ends_where_its_alpha_meets_the_cutoff`, `a_texel_is_there_or_not`,
  `the_ramp_of_an_edge_ends_at_an_empty_texel_and_a_full_one`,
  `a_cutoff_of_nothing_shows_what_a_transparent_texel_stores`,
  `the_leaves_of_a_mesh_hide_each_other_in_any_order`, `a_hole_shows_a_surface_at_the_same_depth`,
  `a_cut_out_casts_its_shape`, `an_opaque_material_ignores_its_alpha`.
- `scene3d_glb_maps`: `a_material_takes_the_meaning_of_its_alpha`,
  `a_written_material_keeps_the_meaning_of_its_alpha`.
- `scene3d_cutout_rays`: a ray through a hole, and the edge it finds.
- `scene3d_contract::a_cutoff_is_part_of_what_a_material_is`: both the cutoff and the mode are part of
  what a frame is compared by.
- `building_every_deferred_pipeline_leaves_none_to_build`.

## Pros and cons of the options

### 1. Discard in the lit draw

- Good, because it is one draw, and at one sample nothing is better.
- Bad, because at four every edge has steps of a whole pixel beside smooth geometry.

### 2. Alpha to coverage in the lit draw

- Good, because it is one draw with smooth edges on every backend.
- Bad, because the coverage is taken from the alpha the colour target also stores: a sample the edge
  covers keeps a fraction where it is fully covered. Vulkan's `alphaToOne` would cure it and WebGPU has
  none. Over a clear background, or in front of what is drawn later, the edge has a see-through rim.

### 3. `sample_mask`

- Good, because it is one draw, the stored alpha is one, and the samples are chosen by us.
- Bad, because WebGL2 needs another of these options beside it. ADR-0619 pays that for the depth of option 4.

### 4. Depth first

- Good, because it works on every backend, stores an alpha of one, and shades the nearest leaf
  alone: the overdraw of foliage costs a texture read, not the lights.
- Bad, because of the second transform, and because both draws need the same position bit for bit.

### 5. A second colour target for the coverage

- Good, because it is one draw with an alpha of one, on WebGL2 too.
- Bad, because the target that alpha to coverage reads is the first of the pass. Every pipeline of the
  pass would write two, and the pass would hold another image of four samples a pixel for its sake.

### 6. A hashed threshold

- Good, because coverage is right on average at every distance and order does not matter.
- Bad, because a still picture shows the noise, and an interface has no frames to average it over.
