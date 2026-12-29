# ADR-0580: A material states how its alpha is read, and a cut-out settles its depth before it is shaded

- **Status:** Proposed (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (batches, their order and the translucent pass),
  [ADR-0435](ADR-0435-a-scene3d-shades-eight-punctual-lights-in-one-forward-loop-and-its-environment-as-sh9-radiance-through-a-precomputed-dfg-table.md) (materials and the glTF loader),
  [ADR-0573](ADR-0573-every-light-of-a-3d-scene-that-casts-a-shadow-draws-it-into-its-tiles-of-one-depth-atlas.md)
  (the shadow atlas)
- **Sources:** Khronos glTF 2.0, "Alpha Coverage" (`alphaMode`, `alphaCutoff`), `KhronosGroup/glTF@main
  specification/2.0/Specification.adoc`; Filament, `google/filament@main
  shaders/src/surface_depth_main.fs` (a masked material discards below its threshold in the depth pass)

## Context and problem statement

`PbrMaterial` says with `alpha_blend: bool` whether it is translucent. Every other material is drawn as a
painted surface: its texture's alpha blends over what is behind, and its depth is written wherever that
alpha is not zero. That suits a live 2D surface with soft edges, and is wrong for two of the three modes a glTF file
states. `OPAQUE` says the alpha is ignored, and FLUI lets it cut holes. `MASK` says a point is there or
not by a cutoff, and FLUI blends a leaf's edge over whatever was drawn before it, so within one mesh a far leaf behind
a near one's edge is missing. A shadow is cast by the whole quad in every mode. How does a material
say what its alpha means, and how is a cut-out drawn so that its edge is smooth, its order does not
matter and its shadow has its shape, on every backend, WebGL2 included?

## Decision drivers

- One statement of what alpha means: no pair of fields that can disagree.
- The picture of cut-outs does not depend on the order of instances or of triangles in a mesh.
- An edge at four samples is as smooth as that of geometry; at one sample it is where the cutoff puts it.
- The same picture on WebGL2: no `sample_mask`, no per-sample shading (ESSL 3.00 has neither).
- A scene without a cut-out pays nothing: no draw, no bind, no byte of an instance.

## Considered options

1. Discard below the cutoff in the lit pass.
2. Alpha to coverage in the lit pass, the alpha sharpened to one pixel by its screen derivative.
3. The lit pass writes `sample_mask` from the sharpened alpha.
4. The depth of the cut-outs first, by alpha to coverage, then their light where the depth is equal.
5. Alpha compared with a hashed threshold in every pixel.

## Decision

Chosen: option 4, and an enum in place of the flag.

### §1 `AlphaMode`

```rust
#[non_exhaustive]
pub enum AlphaMode {
    /// A painted surface: a texture's alpha blends over what is behind it, and a base colour whose
    /// alpha is below one makes the whole translucent.
    #[default]
    Painted,
    /// Alpha is ignored: the surface covers all of itself.
    Opaque,
    /// A point is there where its alpha is at least `cutoff`, and is not where it is less.
    Cutout { cutoff: f32 },
    /// The whole is translucent.
    Blend,
}
impl PbrMaterial { pub fn alpha_mode(self, mode: AlphaMode) -> Self; }
```

It replaces `PbrMaterial::alpha_blend`, field and method. `is_translucent` is `Blend`, or `Painted` with a base alpha below one.
The loader reads `OPAQUE` (the default of a file) as `Opaque`, `MASK` as `Cutout` with `alphaCutoff` or 0.5, `BLEND` as
`Blend`. A cutoff that is not finite makes the material not finite, which leaves its instance undrawn as
any such number does.

### §2 A cut-out is drawn twice in the opaque pass

The batches of a scene's cut-outs are drawn after the plain opaque ones and before the painted ones with a texture:

1. Their depth, with no colour written. At four samples the pipeline has alpha to coverage on and the
   shader answers `saturate((alpha - cutoff) / max(fwidth(alpha), 1e-4) + 0.5)`: a ramp one pixel wide, half where
   the alpha is the cutoff. At one sample it discards where the alpha is below the cutoff.
2. Their light, with alpha one, no discard, the depth compared for equality and not written.

`vs_main` marks its position `@invariant`, so both draws have one depth. A sample is shaded once however many leaves
overlap in it, and is covered by the nearest: nothing is blended, so no order shows.

`BatchKey` carries what a batch is (`Solid`, `Cutout`, `Painted`, `Translucent`) in place of a flag, and a
`Solid` one needs no order either. The cutoff and whether alpha is ignored go in the two free components of the instance's
normal matrix, so an instance stays 160 bytes and cut-outs of different cutoffs share a batch.

### §3 A cut-out casts its shape

A batch of cut-outs is drawn into the shadow atlas by a pipeline whose fragment stage reads the base
colour's alpha and discards below the cutoff; it binds the group of its material beside the view's. Batches of a mesh
that are not cut-outs are drawn as one run without a fragment stage, as before. The atlas has one sample, and its
comparison is filtered, so the edge of the shadow is as soft as any other.

### Consequences

- Good, because leaves of one mesh hide each other right at every sample, whatever their order.
- Good, because an `Opaque` file draws no holes, and its textured instances need no order.
- Bad, because the vertices of a cut-out are transformed twice, and its base colour is sampled twice.
- Bad, because the levels of a texture average its alpha: a cut-out thinner than its gaps loses area as it goes away.
  `docs/gaps.md` says so. The cure is a level 1 averaged from the alpha already compared with the cutoff.
- Bad, because a ray and a drag still meet the whole mesh, holes included.
- Neutral, because which samples a coverage of one half fills is the device's choice.

### Confirmation

- `scene3d_cutout_readback`: the share of an edge at four samples and its place at one; two leaves of one mesh
  in both orders draw the same bytes; the background shows through a hole; the shadow has the hole.
- `scene3d_glb_maps`: the three modes of a file and the default cutoff.
- The pipelines count of `building_every_deferred_pipeline_leaves_none_to_build`.

## Pros and cons of the options

### 1. Discard in the lit pass

- Good, because it is one draw.
- Bad, because every edge has steps of a whole pixel beside smooth geometry.

### 2. Alpha to coverage in the lit pass

- Good, because it is one draw with smooth edges on every backend.
- Bad, because the coverage is taken from the alpha the colour target also stores: an edge sample keeps a
  fraction where it is fully covered. Vulkan's `alphaToOne` would cure it and WebGPU has none. On a scene with
  a clear background, or in front of what is drawn later, the edge has a rim that is see-through.

### 3. `sample_mask`

- Good, because it is one draw, the stored alpha is one, and the samples are chosen by us.
- Bad, because ESSL 3.00 has no `gl_SampleMask`, so WebGL2 needs another of these options beside it.

### 4. Depth first

- Good, because it is one path on every backend, stores an alpha of one, and shades each sample once: the
  overdraw of foliage costs a texture read, not the lights.
- Bad, because of the second transform, and because both draws need the same position bit for bit.

### 5. A hashed threshold

- Good, because coverage is right on average at every distance and order does not matter.
- Bad, because a still picture shows the noise, and an interface has no frames to average it over.
