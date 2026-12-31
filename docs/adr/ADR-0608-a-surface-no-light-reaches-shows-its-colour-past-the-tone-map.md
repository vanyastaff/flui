# ADR-0608: A surface no light reaches shows its colour past the tone map

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0435](ADR-0435-a-scene3d-shades-eight-punctual-lights-in-one-forward-loop-and-its-environment-as-sh9-radiance-through-a-precomputed-dfg-table.md)
  (how light reaches the other surfaces),
  [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  (what an alpha means),
  [ADR-0568](ADR-0568-a-meshs-live-surface-is-rasterised-at-the-size-the-camera-shows-it.md)
  (an interface on a surface)
- **Sources:** glTF, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `extensions/2.0/Khronos/KHR_materials_unlit/README.md`; the renderer of the Khronos samples,
  `KhronosGroup/glTF-Sample-Renderer@e7d11c9d02c747783915334ddb3927bc3891e24b`
  `source/Renderer/shaders/pbr.frag:174-190`, `tonemap_main.frag:25-32`; Bevy,
  `bevyengine/bevy@0438cc105c4d53f3f640a20e9604df241fd52028` `crates/bevy_pbr/src/render/pbr.wesl:83-92`,
  `pbr_functions.wesl:1002-1003`; three.js, `mrdoob/three.js@33f7dedd58bd75e16e468e7c84cd7fa6a70ee888`
  `src/materials/Material.js:458-467`

## Context and problem statement

Some surfaces are not for the light of a scene: a screen in a room, a label, a model whose light is painted into
its texture. glTF names them (`KHR_materials_unlit`), and FLUI refused a file that requires it and lit the surfaces
of one that only names it. An application that put an interface on a surface got its colours changed by the lamps
and by the tone map. How does a surface show the colour it is of?

## Decision drivers

- An interface on a surface has the colours it has in the plane, to the step of a level.
- An application says it in one word, on any material, and may take it back.
- No pipeline more, and no more bytes in an instance.
- The defects others live with: Bevy leaves the light out and then fits the colour to the screen as light
  (`pbr.wesl:83-92`), so a white of one is shown grey. three.js does so too until the application sets `toneMapped`
  to false beside it.

## Considered options

1. A flag of the material that leaves out the light and the tone map.
2. A flag that leaves out the light alone.
3. A material type of its own.
4. A black base colour that gives off light, as an application can write today.

## Decision

Chosen: option 1.

`PbrMaterial::unlit` is a field and a setter beside `double_sided`. The shader reads it where it reads where the
finish is found, and answers the base colour, which is the factor times the texture and the colours of the vertices,
encoded for the target. The metal, the roughness, the glow, the normals and the occlusion count for nothing. The alpha,
the cut-out and the order of blending are those of any surface (ADR-0583), and it casts a shadow and takes none.

A `.glb` that names `KHR_materials_unlit` for a material sets it, and `encode_single_mesh_glb` writes it. The renderer
of the Khronos samples shows such a surface without its tone map as well.

### Consequences

- Good, because a button on a screen in the scene is the blue it is in a dialog beside it.
- Good, because the lamps are not summed for such a surface.
- Neutral, because an image of a wide range is brought down to the range of the screen as an image in the plane is
  (ADR-0477), and a factor past one is cut off at white.

### Confirmation

- `flui-engine`'s `scene3d_unlit_readback`: `an_unlit_surface_shows_its_own_colour`.
- `flui-painting`'s `scene3d_glb_maps`: `a_file_states_that_no_light_reaches_a_material`.

## Pros and cons of the options

### Option 1: past the light and the tone map

- Good, because the colour on the screen is the colour the application wrote.
- Bad, because beside lit surfaces that a tone map darkens, a white of one looks brighter than a lit white.

### Option 2: past the light alone

- Good, because both kinds of surface go through one curve. Bevy does so.
- Bad, because no colour is what the application wrote: white comes out at about 80 percent of the light.

### Option 3: a type of its own

- Good, because a surface without light has no roughness to state.
- Bad, because an instance, a file and a fingerprint then know two types, and a material that is lit in one theme and
  not in another changes its type.

### Option 4: a glow

- Good, because nothing is added.
- Bad, because the glow goes through the tone map, and the image of the base colour does not reach it.
