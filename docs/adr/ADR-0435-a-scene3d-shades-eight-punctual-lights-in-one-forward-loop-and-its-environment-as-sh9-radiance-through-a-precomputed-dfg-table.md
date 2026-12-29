# ADR-0435: A `Scene3d` shades eight punctual lights in one forward loop, and its environment as SH9 radiance through a precomputed DFG table

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Revised:** 2026-12-29: a material's occlusion map scales the light of the environment (§3)
- **Superseded-by:**
  [ADR-0569](ADR-0569-a-scene-reflects-an-environment-map-filtered-once-on-the-cpu-into-a-cube-of-one-level-for-each-roughness.md)
  for §3 only (what a light with an environment map reflects),
  [ADR-0573](ADR-0573-every-light-of-a-3d-scene-that-casts-a-shadow-draws-it-into-its-tiles-of-one-depth-atlas.md)
  for §2 only (the shadows of point and spot lights)
- **Related:** [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (instanced batches and the scene's region of the frame buffer, which these uniforms open),
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (no pipeline built on a frame), [ADR-0404](ADR-0404-the-webs-webgl2-fallback-is-a-feature-an-application-names.md)
  (WebGL2 behind `webgl2`)
- **Sources:** Khronos `KHR_lights_punctual` (range window, cone ramp),
  <https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_lights_punctual>;
  Filament, "Physically Based Rendering in Filament" §5.2.2 (punctual lights), §5.3.4
  (pre-integrated DFG), and its froxel light culling, <https://google.github.io/filament/Filament.html>;
  Karis, "Real Shading in Unreal Engine 4", SIGGRAPH 2013 course notes (split sum, windowed
  inverse square); Karis, "Physically Based Shading on Mobile", 2014 (the analytic `EnvBRDFApprox`);
  Ramamoorthi and Hanrahan, "An Efficient Representation for Irradiance Environment Maps",
  SIGGRAPH 2001; Heitz, "Understanding the Masking-Shadowing Function in Microfacet-Based BRDFs",
  JCGT 3(2), 2014; Bevy's clustered forward renderer (`bevy_pbr` clusters, storage buffers with a
  uniform fallback on WebGL2) and `EnvironmentMapLight` (prefiltered KTX2 cubemaps made offline),
  <https://docs.rs/bevy_pbr/>; three.js `PMREMGenerator` (runtime prefilter into a cube-UV atlas),
  <https://threejs.org/docs/#api/en/extras/PMREMGenerator>; OpenGL ES 3.0 §6.2 (a uniform block
  holds at least 16 384 bytes), wgpu 30 `Limits::downlevel_webgl2_defaults`

## Context and problem statement

After ADR-0434 a `Scene3d` is lit by at most four directional lights and a two-colour hemisphere
whose specular term is a hand-tuned `1 - 0.75·roughness`. The targets are point and spot
lights, image-based light with a split-sum BRDF table and spherical-harmonic or cubemap
irradiance, and a readback of 1 000 instances lit by point and spot lights through WBOIT. How
many lights does a scene shade, how does it find them per fragment, and where does the
environment's specular come from, on every backend FLUI draws with, WebGL2 included?

## Decision drivers

- Instancing stays: one draw per batch per pass, and a warm frame creates no bind group and
  allocates nothing per instance or per light (ADR-0434).
- No pipeline and no integration on a frame (ADR-0456): what is precomputed is computed before the
  first frame.
- WebGL2 has no storage buffers and no compute; its uniform block guarantees 16 KiB. The layout is
  the same under WGSL's uniform rules and std140.
- Falloff and cone follow `KHR_lights_punctual`, so a light a glTF asset names draws as authored.
- Results are checkable against an analytic expectation by a readback.

## Considered options

Lights:

1. A bounded uniform array walked by every fragment (forward, Filament's punctual model).
2. Clustered forward: lights binned into view-space froxels each frame, a fragment walking its
   cluster's list (Bevy, Filament's froxels).
3. Deferred shading: a G-buffer pass, then a pass per light volume.

Environment:

4. The two-colour hemisphere with a tuned specular factor.
5. SH9 radiance: diffuse from its cosine convolution, specular from it blurred toward that
   convolution as roughness grows, both scaled by a precomputed split-sum DFG table.
6. A prefiltered specular cubemap, one mip per roughness (Karis 2013; Bevy's prefiltered
   environment maps; three.js PMREM).
7. Option 5 with the analytic `EnvBRDFApprox` fit in place of the table.

## Decision

Chosen: option 1 with a bound of eight, and option 5.

### §1 Eight punctual lights in the scene uniforms

```rust
pub const MAX_PUNCTUAL_LIGHTS: usize = 8;
#[non_exhaustive] pub enum PunctualLight3d { Point(PointLight3d), Spot(SpotLight3d) }
impl Scene3d { pub fn punctual_light(self, light: impl Into<PunctualLight3d>) -> Self }
#[repr(C)] struct GpuPunctualLight { position: [f32; 4] /* w = 1/range² */, color: [f32; 4],
    direction: [f32; 4], cone: [f32; 4] /* x scale, y offset */ } // 64 bytes
```

The first eight in the order they were added are drawn. A point light is a spot whose cone passes
everything (`cone = [0, 1]`), so the shader has one loop and no branch per kind. Every member of the
uniforms is a `vec4` or an array of them; with the shadows of ADR-0573 they are 2 048 bytes.

### §2 Falloff and cone

A surface at distance `d` receives `I·(1 - (d²/range²)²)²₊ / max(d², 10⁻⁴)` (Filament's and
Karis's smooth window, which `KHR_lights_punctual` recommends), and a spot multiplies that by
`t²`, `t = clamp(cos θ · scale + offset, 0, 1)` with `scale = 1/(cos inner - cos outer)` and
`offset = -cos outer · scale`. The BRDF is the directional lights' (GGX, height-correlated Smith,
Schlick), and a light that asks for a shadow casts one (ADR-0573).

### §3 SH9 radiance and the DFG table

`EnvironmentLight3d { radiance: RadianceSh9, intensity }` replaces the sky and ground fields;
`EnvironmentLight3d::new(sky, ground, intensity)` projects the hemisphere exactly, so its irradiance
is unchanged, and `RadianceSh9::try_from_equirect` projects an image on the CPU when the
application builds the scene. The shader evaluates the nine coefficients with band weights
`(2/3, 1/4)` for diffuse (the clamped-cosine kernel over π) and blends them toward `(1, 1)` at the
reflection vector as `α = roughness²` falls, then scales specular by `F0·A + B` and diffuse by
`1 - (F0·A + B)`. `(A, B)` come from a 32 × 32 `Rg16Float` table (4 KiB) integrated with the
shader's own GGX and visibility terms, checked into `crates/flui-engine/src/scene3d/dfg_table.bin`
and uploaded once with the scene's fallback textures; its test integrates it again.

A material's occlusion map says how much of its surroundings a point sees (`o`, by
`occlusion_strength`), and scales the light of the environment alone: diffuse by `o`, specular by
`clamp((n·v + o)^exp2(-16α - 1) - 1 + o, 0, 1)`, Lagarde's fit as Filament states it, which is `o`
for a rough surface and darkens a smooth one less head-on. A lamp's light passes it, as glTF asks:
what stands between a lamp and a point is the shadow atlas's to know (ADR-0573).

### Consequences

- Good, because a thousand lit instances, half translucent, still draw one opaque and one WBOIT
  draw, and lights add no pass, no bind group and no allocation.
- Good, because the table costs one 4 KiB upload per device and no frame work, and the WebGL2
  path reads the same uniforms and texture.
- Good, because the hemisphere a scene has by default keeps the irradiance it had.
- Bad, because a scene of more than eight point and spot lights drops the rest, and every
  fragment pays for all eight a scene names; a city of lamps needs option 2.
- Bad, because SH9 holds only low frequencies: a smooth metal under a light without an environment
  map reflects a blurred environment (ADR-0569 gives a light a map).
- Neutral, because the default environment's specular changes from the tuned factor to the
  split-sum result, and its diffuse is weighted by `1 - (F0·A + B)` in place of `1 - F(n·v)`.

### Confirmation

- `tests::scene3d_lights_readback::point_and_spot_lights_fall_off_by_the_inverse_square_and_the_cone`,
  `a_uniform_environment_reflects_its_radiance_scaled_by_the_dfg_table`,
  `spherical_harmonic_radiance_lights_each_face_by_its_normal`,
  `scene3d_materials_readback::an_occlusion_map_darkens_the_environment_and_no_lamp` and
  `a_thousand_instances_lit_by_point_and_spot_lights_draw_their_analytic_radiance`.
- `scene3d_instancing::a_thousand_lit_half_translucent_instances_draw_once_per_batch_per_pass`
  and `warm_frame_allocations::a_warm_instanced_scene3d_encode_allocates_what_one_instance_allocates`.
- `scene3d::dfg::tests::the_dfg_table_is_the_split_sum_integral` and
  `scene3d::radiance::tests::an_upper_hemisphere_projects_onto_its_analytic_coefficients`.

## Pros and cons of the options

### 1. A bounded forward array

- Good, because it needs no per-frame binning and no storage buffer, so WebGL2 runs it as is.
- Bad, because cost per fragment grows with the lights the scene names, not those that reach it.

### 2. Clustered forward

- Good, because a fragment walks only the lights near it, which scales to hundreds (the current
  best result for many lights, in Bevy and Filament).
- Bad, because the binning is a CPU or compute pass per frame and its lists want storage buffers;
  on WebGL2 Bevy falls back to fixed uniform arrays. A UI scene names a handful of lights, where
  the binning costs more than it saves. Revisit when a measured scene names more than eight.

### 3. Deferred

- Good, because light cost is per covered pixel.
- Bad, because the G-buffer fights MSAA and WBOIT translucency, and WebGL2's attachment limits.

### 4. The hemisphere

- Bad, because its specular factor is no integral of any BRDF and cannot take a real environment.

### 5. SH9 radiance and the DFG table

- Good, because nine `vec4`s and a 4 KiB table carry diffuse and rough specular for any
  environment, and the projection runs once when the scene is built.
- Bad, because it blurs mirror reflections.

### 6. A prefiltered cubemap

- Good, because it reflects a sharp environment on smooth surfaces.
- Bad, because it needs a cubemap input and a prefilter pass per environment (offline in Bevy, a
  runtime blur chain in three.js). ADR-0569 builds it, over this ADR's table.

### 7. The analytic fit

- Good, because it needs no texture.
- Bad, because the fit was made for Unreal Engine 4's separable Smith term, not the
  height-correlated one the shader uses, and drifts from it at rough grazing angles; the table is
  exact for the shader.

## More information

Revisit option 2 when a measured scene names more than eight point and spot lights.
