# ADR-0609: A texture ends as its material says, and an interface ends at its sides

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
  (how an image is read),
  [ADR-0568](ADR-0568-a-meshs-live-surface-is-rasterised-at-the-size-the-camera-shows-it.md)
  (an interface on a surface),
  [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  (a ray reads the alpha the shader does)
- **Sources:** glTF, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `specification/2.0/Specification.adoc:2368`, section "Samplers" from line 2540; WebGPU,
  `gpuweb/gpuweb@375fd01398683db48c8b2fadab482d0abce0a9d9` `spec/index.bs:6036-6040`; Bevy,
  `bevyengine/bevy@dcba42879860faf8513a4b53c1cc2b8b04567c04`
  `crates/bevy_gltf/src/loader/gltf_ext/texture.rs:7-49`; three.js,
  `mrdoob/three.js@d87745a154ea3690be879fb728b812cabfcfd9cb` `examples/jsm/loaders/GLTFLoader.js:3433-3437`,
  `src/textures/Texture.js:50`

## Context and problem statement

One sampler read every map of every 3D material: it repeated them along both axes and mixed their texels. A `.glb`
that says otherwise was read all the same, and shown wrong: a leaf or a label had a line of its opposite side along its
edge, a sheet turned round at each repeat had seams, and a picture of large squares was a blur. An interface on a mesh
had the same line, since the pixels at its left side were mixed with those at its right. What does a surface show at
the side of its texture and past it, and between two texels from near?

## Decision drivers

- A file is shown as it says. glTF: "Client implementations **MUST** follow the specified wrapping modes."
- An interface needs no setting to look right at its sides.
- A tap goes through the holes the picture has (ADR-0583), past the sides as well.
- No binding more in the shader, whose textures are at the bound of WebGL 2.
- The defects others live with: Bevy leaves the filters of a file out, without a word, once a reader asks for
  anisotropic textures (`texture.rs:19-21`); three.js repeats a texture of a file and clamps one an application makes,
  so the same picture on the same mesh differs by where it came from.

## Considered options

1. The material says it, once for all its maps, and what it leaves out follows from what the texture is.
2. Each map says it.
3. An `Image` says it.
4. The shader folds the coordinates.

## Decision

Chosen: option 1.

```rust
pub struct PbrMaterial {
    // …
    /// `None`: an image repeats and a live surface clamps.
    pub wrap: Option<[TextureWrap; 2]>,
    pub pixelated: bool,
}

#[non_exhaustive]
pub enum TextureWrap { Repeat, Mirror, Clamp }
```

A material that says nothing repeats an image, as before and as glTF does, and ends an interface at its sides:
nothing in it leads from the right edge of a dialog to the left. An application that wants an interface in tiles says
`wrap(Repeat, Repeat)`.

`pixelated` shows the texels as squares from near. From afar such a surface is read as any other, through its levels,
since a nearest texel there is noise that moves with the camera. WebGPU has anisotropic reads only where every filter
is linear, so a pixelated surface that turns from the camera is softer than another.

The engine makes a sampler when the first material asks for it and keeps it: 18 at most. A material's bind group names
the sampler beside its textures, so two that differ in it are two batches, and two that do not are one, as they were.

A ray finds the alpha of a cut-out by the same rule on the CPU (`TextureWrap::texel`), and a tap past the side of an
interface lands on the part that shows there (`TextureWrap::part_at`).

A `.glb` brings the sampler of the first map of a material, in the order the reader takes the coordinates of its maps
from (base colour, metal and roughness, normals, occlusion, glow). A number that names no mode refuses the file. The
filter a file asks for from afar is not taken: the choice above holds for it too.

### Consequences

- Good, because a leaf, a label and an interface have clean sides.
- Good, because a picture of 16 by 16 squares needs no image of 1024 by 1024 to have hard ones.
- Neutral, because a frame without either costs what it did: the same sampler, the same groups.
- Bad, because a file whose maps differ in their sampler has that of the first for all.

### Confirmation

- `flui-engine`'s `scene3d_wrap_readback`: `a_texture_goes_on_past_its_sides_as_its_material_says`,
  `texels_of_a_pixelated_surface_have_hard_sides`, `an_interface_ends_at_its_sides`.
- `flui-painting`'s `scene3d_glb_maps`: `a_file_states_how_its_maps_are_read`; `scene3d_cutout_rays`:
  `a_ray_finds_what_is_past_the_sides_of_a_picture`,
  `a_tap_past_the_side_of_an_interface_lands_on_what_shows_there`.

## Pros and cons of the options

### Option 1: the material, once

- Good, because the maps of a material lie over one another: a normal that repeats over a colour that ends fits
  nothing.
- Good, because one sampler is bound, as before.
- Bad, because a file may say otherwise of each map.

### Option 2: each map

- Good, because it is all glTF can say. three.js and Bevy do so.
- Bad, because five samplers are bound for a material, and an application states five times what it means once.

### Option 3: the image

- Good, because a picture in squares is one wherever it is drawn.
- Bad, because an image is drawn in the plane too, where its side is its end and the filter is the painter's
  (`FilterQuality`), and because an interface is no image.

### Option 4: the shader folds

- Good, because no sampler is added.
- Bad, because the level of a texel comes from how fast the coordinates change, which jumps at a fold: a line of
  the smallest level shows there. Clamping by hand mixes with the texel past the side all the same.
