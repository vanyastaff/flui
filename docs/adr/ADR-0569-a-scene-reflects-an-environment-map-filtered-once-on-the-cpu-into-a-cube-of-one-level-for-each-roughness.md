# ADR-0569: A 3D scene reflects an environment map, filtered once on the CPU into a cube of one level for each roughness

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Supersedes:**
  [ADR-0435](ADR-0435-a-scene3d-shades-eight-punctual-lights-in-one-forward-loop-and-its-environment-as-sh9-radiance-through-a-precomputed-dfg-table.md)
  §3 only (the clause that specular light always comes from the nine coefficients; it does where the
  light has no map)
- **Related:**
  [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (the bind groups a warm frame keeps),
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (no pipeline built on a frame),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger that counts and evicts the cubes),
  [ADR-0473](ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md)
  (the image of a still scene, keyed by its content hash)
- **Sources:** Karis, "Real Shading in Unreal Engine 4", SIGGRAPH 2013 course notes (split sum,
  `V = N`); Filament, "Physically Based Rendering in Filament", the sections on importance sampling
  for the IBL and on pre-filtered importance sampling,
  <https://google.github.io/filament/Filament.md.html>; Křivánek and Colbert, "Real-time Shading with
  Filtered Importance Sampling", 2008; three.js `PMREMGenerator` at r185,
  <https://github.com/mrdoob/three.js/blob/r185/src/extras/PMREMGenerator.js>; Bevy 0.18's reflection
  probe example, <https://bevy.org/examples/3d-rendering/reflection-probes/>; Manson and Sloan, "Fast
  Filtering of Reflection Probes", 2016 (abstract)

## Context and problem statement

A `Scene3d` reflects its surroundings as nine spherical-harmonic coefficients (ADR-0435 §3). They
hold no detail narrower than a quarter of a turn, so a polished metal shows a soft gradient where
its surroundings have a window, and looks like plastic. ADR-0435 names a prefiltered cube as the
next step (its option 6) and leaves open where the filter runs. What does a smooth surface
reflect, who filters it, and when, on every backend FLUI draws with, WebGL2 included?

## Decision drivers

- A smooth metal shows an edge of its surroundings as an edge, and a rougher one shows it blurred by
  the lobe its direct light uses.
- No frame filters, builds a pipeline or makes a bind group for it (ADR-0434, ADR-0456).
- One result on every backend. WebGL2 has no compute, and the filter's answer has to be testable
  against its integral without a GPU.
- What it holds on the GPU is counted and evicted by the memory ledger (ADR-0461).
- An application hands over an image, the panorama `RadianceSh9` already reads, and needs no
  offline tool.

## Considered options

1. Filter on the CPU, once, when the application builds the map.
2. Filter on the GPU at upload (three.js `PMREMGenerator`, Bevy's
   `GeneratedEnvironmentMapLight`).
3. Take cubes filtered offline (Bevy's `EnvironmentMapLight` over KTX2 files).
4. Sample the plain mip chain of the panorama, or of an octahedral map of it.
5. Keep the coefficients alone.

## Decision

Chosen option: 1, because it is the only one that costs no frame anything, answers the same on
every backend and can be checked against the integral by a test without a GPU, and it needs
neither a tool nor a new asset format.

### §1 The map is a value the application builds

```rust
#[derive(Clone)] pub struct EnvironmentMap { shared: Arc<Filtered> } // PartialEq by id, then texels
impl EnvironmentMap {
    pub fn try_from_equirect(image: &Image) -> Result<Self, EnvironmentMapError>;
}
#[non_exhaustive] pub struct EnvironmentLight3d {
    pub radiance: RadianceSh9,
    pub reflection: Option<EnvironmentMap>,
    pub intensity: f32,
}
impl EnvironmentLight3d { pub fn from_map(map: EnvironmentMap, intensity: f32) -> Self }
```

The filter runs in `try_from_equirect`, on the thread that calls it: 51 ms for a panorama 512 pixels
wide, 0.12 s for 1024 and 0.29 s for 4096, on one core of the build container (the bench
`scene3d_prepare` of `flui-painting`).
Its documentation sends it to a worker. `Mesh3d` has the same shape: an identity, a content hash and
shared bytes, so a scene that holds one stays cheap to clone and compare.

A light with a map reflects it. One without reflects its coefficients, as before, and diffuse light
comes from the coefficients in both cases.

### §2 One level for each roughness, filtered by the lobe

The sharpest level is the panorama as a cube whose faces are a quarter of its width, a power of two
from 64 to 256. The last has faces of 8 texels. Level `i` of `n` holds what a surface of perceptual
roughness `i / (n - 1)` reflects seen head on: the GGX distribution at the half vector, weighed by
the cosine of the light (Karis 2013). Two rules fill them:

- From roughness 0.5 a level is the integral over every texel of the panorama at 16 texels a face.
- A sharper one reads 32 directions of its lobe, each from the level of the panorama whose texel is
  four times the solid angle the direction stands for (Křivánek and Colbert 2008; Filament's `K = 4`).

A read between texels crosses the edges of faces, so no seam shows. Texels are `RGB9E5`: four bytes,
high dynamic range, filterable on every device. A map of 256-texel faces is 2.1 MB.

### §3 The engine uploads it once and reads one texel

`EnvironmentMaps` (`replay/scene3d/environments.rs`) holds the cubes by the id of the map, as cache
bytes of the ledger under `MemoryHolderKind::SceneEnvironments`; an evicted cube takes the scene's
bind groups along. The scene group binds the cube, or a black one, so a scene has one pipeline
layout, and the groups of a frame are kept however many maps it shows. The shader reads level
`roughness · last` at the mirrored ray, between the two levels about it, at an explicit level that
needs no derivative, and scales it by the intensity and by the DFG terms of ADR-0435 §3.

### Consequences

- Good, because a mirror shows its surroundings, a warm frame does nothing for it, and the pass
  gains one texture read.
- Good, because the filter is one piece of Rust with one answer, on WebGL2 as on Metal.
- Bad, because an application that builds a map on its UI thread stalls it for that long.
- Bad, because the lobe is that of a surface seen head on: a rough one at a grazing angle does not
  stretch its reflection, as in every split-sum renderer.
- Bad, because the surroundings are infinitely far: a mirror that moves reflects the same room, and
  meshes do not reflect each other.
- Neutral, because a mirror's sharpness ends at 256 texels a face, a third of a degree each.

### Confirmation

- `scene3d_environment_map::each_level_is_what_a_surface_of_its_roughness_reflects` (each level
  against the integral over the panorama), `the_sharpest_level_mirrors_the_panorama` (the
  direction of every texel) and `an_even_sky_is_even_at_every_level` in `flui-painting`.
- `tests::scene3d_lights_readback::a_metal_mirrors_the_environment_map_at_its_roughness`
  and `a_uniform_environment_reflects_its_radiance_scaled_by_the_dfg_table` in `flui-engine`.
- `scene3d_instancing::a_warm_frame_of_five_environments_creates_no_bind_group` and
  `the_environment_map_unused_the_longest_is_evicted_with_its_group`.

## Pros and cons of the options

### 1. The CPU, once

- Good, because the result is a value: equal, hashable, testable and shared by every window and
  device, and a lost device uploads it again without filtering it again.
- Bad, because it takes a quarter of a second for a panorama 1024 pixels wide, where a GPU takes
  milliseconds. The surroundings of an interface change rarely.

### 2. The GPU at upload

- Good, because it is fast enough to follow surroundings that change (Manson and Sloan report 160 to
  730 µs for faces of 128 texels on a GTX 980).
- Bad, because the frame that first shows the scene pays for the passes: three.js filters each
  texel with 256 samples (`GGX_SAMPLES`), and a UI frame has no such time to give.
- Bad, because it adds pipelines to warm (ADR-0456) and a second form for WebGL2, which has no
  compute; and a device that is lost filters again.

### 3. Offline cubes

- Good, because loading is the only cost.
- Bad, because an application needs a tool and an asset for each room, and a room it paints itself
  has none. A constructor that takes such a cube can join `EnvironmentMap` without changing the rest.

### 4. A plain mip chain

- Good, because it needs no filter, and one pass makes it.
- Bad, because a box in the panorama is no lobe: a small bright lamp becomes a square, and near the
  poles a texel of the panorama covers a sliver.

### 5. The coefficients alone

- Bad, because a mirror without edges is not a mirror.

## More information

Revisit option 2 when an application has surroundings that change while they are seen, such as a
live scene reflected in its own meshes.
