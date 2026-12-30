# ADR-0609: A texture ends as its material says, and an interface ends at its sides

- **Status:** Implemented (2026-12-30)
- **Revised:** 2026-12-30: the maps at the second coordinates of a mesh are read in a way of their own ([ADR-0611](ADR-0611-a-mesh-has-two-sets-of-texture-coordinates-in-the-bytes-of-one.md)).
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

1. The material says it, once for all its maps at one set of coordinates, and what it leaves out follows from what the
   texture is.
2. Each map says it.
3. An `Image` says it.
4. The shader folds the coordinates.

## Decision

Chosen: option 1.

```rust
pub struct PbrMaterial {
    // …
    /// Along `u` and along `v`. `None`: an image repeats and a live surface clamps.
    pub wrap: [Option<TextureWrap>; 2],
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
is linear, so a pixelated surface that turns from the camera is softer than another. A live surface is never read so:
it is drawn as large as it is shown (ADR-0568), and a file that asks for squares means its own image.

The engine makes a sampler when the first material asks for it and keeps it: 18 at most. A material's bind group names
the sampler beside its textures, so two that differ in it are two batches, and two that do not are one, as they were.

A ray finds the alpha of a cut-out by the same rule on the CPU, and a tap past the side of an interface lands on the
part that shows there (`PbrMaterial::surface_point`). A drag goes on over the copy it began on, the other way round on
one that is turned: `Scene3d::surface_transform_at` maps that copy.

A `.glb` brings the sampler of the first map of a material, and that of the first at the second coordinates, in the order the reader takes the coordinates of its maps
from (base colour, metal and roughness, normals, glow, occlusion). A number that names no wrap mode or no filter from
near refuses the file, and so does a texture that names a sampler the file does not have. The filter a file asks for
from afar is neither taken nor checked: the choice above holds for it too. An axis the file repeats is left unsaid, so
that an interface put on the model ends at its sides along it.

### Consequences

- Good, because a leaf, a label and an interface have clean sides.
- Good, because a picture of 16 by 16 squares needs no image of 1024 by 1024 to have hard ones.
- Neutral, because a frame without either costs what it did: the same sampler, the same groups.
- Bad, because a file whose maps differ in their sampler, though they lie at the same coordinates, has that of the first
  for all of them.

### Confirmation

- `flui-engine`'s `scene3d_wrap_readback`: `a_texture_goes_on_past_its_sides_as_its_material_says`,
  `texels_of_a_pixelated_surface_have_hard_sides`, `an_interface_ends_at_its_sides`.
- `flui-painting`'s `scene3d_glb_maps`: `a_file_states_how_its_maps_are_read`; `scene3d_cutout_rays`:
  `a_ray_finds_what_is_past_the_sides_of_a_picture`,
  `a_tap_past_the_side_of_an_interface_lands_on_what_shows_there`.
- `flui-objects`' `render_object_harness`: `harness_scene3d_view_enters_its_child_where_a_hit_lands_on_its_surface`,
  a press and a drag on a turned copy.

## Pros and cons of the options

### Option 1: the material, once

- Good, because the maps of a material most often lie over one another, where a normal that repeats over a colour that
  ends fits nothing. Those at the second coordinates of a mesh need not, and have their own (ADR-0611 §2).
- Good, because an application says once what it means once.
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
- Good, because a mode the hardware has no name for could be added.
- Bad, because a sampler finds the level from how fast the coordinates change, which jumps at a fold, so each of five
  maps would be read with the steps of the coordinates before it.
- Bad, because the texel past a side is still mixed in: an end needs its coordinates held half a texel inside, which
  is another place on each level, and a side that meets the next copy needs a second read.
