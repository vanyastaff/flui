# ADR-0564: A fragment program's image is tiled by the sampler and read at the footprint it names

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Supersedes:** [ADR-0467](ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md)
  §1 only for where a slot's texels lie (an atlas rectangle), how they are tiled (in the shader) and which
  level is read (zero);
  [ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
  §6 only for its last point (`flui_image` weighs its texels one by one) and §1 only for a program's image
  read as given at every quality;
  [ADR-0457](ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md)
  §3 only for a program reading its image as given
- **Related:** [ADR-0457](ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md)
  (what each `FilterQuality` promises),
  [ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md)
  (the groups a program binds)
- **Sources:** `flutter/flutter@493b58a7` (3.50.3), cited inline

## Context and problem statement

A program reads an image it was given by `flui_image(slot, uv)`. The host tiles and weighs the texels in the
shader, since a slot may be a rectangle of the atlas, which no address mode wraps.

| Fact | Evidence |
|---|---|
| It reads level zero whatever the slot's `FilterQuality`, so a minified image aliases, where the same `ImageShader` as a paint reads its levels | `resolve_program_slots` |
| The image is uploaded with straight texels, so one also drawn by an image draw or an image shader is held twice | `TextureKey::as_given` |
| Texels are tiled by an integer remainder. The image shader dropped the same code: it cost Direct3D's compiler 1.45 s of a start | ADR-0501 §6 |
| Every program carries that code four times, once a slot, whether it reads an image or not | `flui_sample_slot` |

An application's program computes `uv` as it likes, and may call `flui_image` under a branch. Which level
does such a read take, and who tiles it?

Flutter hands a program's image to the hardware sampler of its `FilterQuality`
(`engine/src/flutter/lib/ui/painting.dart:6496`, `FragmentShader.setImageSampler`;
`engine/src/flutter/impeller/entity/contents/runtime_effect_contents.cc:306`), and GLSL's `texture()` takes
the level from the derivatives of the coordinate at the call.

Targets, each held by a test in Confirmation unless it says otherwise:

| Target | Bar |
|---|---|
| `flui_image` beside the same `ImageShader` as a paint, at every quality and tile mode, magnified and minified | within 2 codes |
| A read under a branch on the fragment | the same pixel as outside it |
| Textures held for an image a program and an image shader read at one quality, `Low` or better | 1 |
| A texel read at `None` | its own four bytes, whatever its alpha |
| The HLSL naga writes of a program that reads one image | no longer than before: missed, 47.1 KB for 45.0 KB, with none of the integer remainders the compiler spent its time on. Direct3D's own time over it was not measured, as this machine cannot run it |

## Decision drivers

- **One picture for one request:** an `ImageShader` is the same type in a paint and in a slot.
- **A read stays legal anywhere in a program** (ADR-0467 §1). WGSL allows an implicit derivative in uniform
  control flow alone, and Tint refuses a program that breaks this, in every browser.
- **A shader's size is a start's time** on Direct3D 12 (ADR-0501).
- **No guess an author cannot correct.**

## Considered options

1. A texture of the slot's own, tiled by the sampler; the footprint of the fill's own `uv`, and a second
   function that takes the footprint from the program.
2. The derivatives of the coordinate at the call, taken inside `flui_image`.
3. `textureSampleGrad` with an anisotropic sampler.
4. The walk kept, with levels added to it.
5. Level zero from `flui_image`, levels only from a second function.

## Decision

Chosen: option 1, because the common read, `flui_image(slot, uv)`, is then right with nothing said, any
other can be made right, and the sampler's work leaves the shader.

### §1. A slot has a texture of its own

- A slot of quality `Low` or better, or of none named, is a colour. It loads
  `TextureKey::standalone(image, reads_levels)`, the entry an image shader of the same quality reads, with
  levels at `Medium` and `High`. The texels are premultiplied where the upload multiplies them (ADR-0501 §1);
  a straight one is multiplied as it is weighed.
- A slot of `FilterQuality::None` loads `TextureKey::as_given(image, false)` and is answered texel by texel, so
  a table, a noise or a displacement map whose alpha is a channel of its own keeps its bytes. Any other
  quality weighs a colour by its alpha, and is no use to such data: a texel of a byte a channel comes back
  as precise as its product with the alpha was, 77 as 64 at an alpha of 8.
- It is bound with the sampler `samplers::Tiling::of` gives its `ImageShader`: `Clamp`, `Repeat` and `Mirror`
  are address modes. A decal is clamped and the share of the read past its edge taken away.
- `FragmentProgramSlot` loses its atlas rectangle, 48 bytes for 64: the texture answers its own size.

### §2. One read for a paint and a slot

`include/tiled_read.wgsl` holds the read of a tiled image: the nearest texel, the levels and the points of a
footprint, the cubic in nine fetches, the decal's share. Its functions take the texture, the sampler and
the image's flags. `image_shader.wgsl` and the host of a program call it; `include/tiled_image.wgsl` goes.

### §3. The footprint

```wgsl
fn flui_image(slot: u32, uv: vec2<f32>) -> vec4<f32>;
fn flui_image_grad(slot: u32, uv: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec4<f32>;
fn flui_uv_dx() -> vec2<f32>;
fn flui_uv_dy() -> vec2<f32>;
```

- Both answer straight colour, as `flui_image` did: the read is premultiplied and divided once, at its end.
- `flui_image` reads the footprint of the `uv` the host hands to `flui_fragment`: how far it moves from one
  pixel to the next. The host takes these steps before the program runs, in uniform control flow, so a read
  is legal under any branch and in any loop. They are of `uv` before it is clamped to the box, so a pixel at
  the edge has the footprint of its neighbours. `flui_uv_dx()` and `flui_uv_dy()` answer them.
- It is exact for `uv` and for `uv` moved by a constant. A coordinate that is scaled, bent or unrelated to `uv`
  states its own steps across and down to `flui_image_grad`, whose name and arguments are those of WGSL's
  `textureSampleGrad`: `flui_image_grad(0u, uv * 8.0, flui_uv_dx() * 8.0, flui_uv_dy() * 8.0)`. Steps of zero
  read level zero, through the cubic at `High`; a table read by a value wants `None`, or `Low` for a smooth
  one.
- Steps and coordinate go through the slot's transform alike.
- Either reads levels at `Medium` and `High` alone, and at `High` takes the cubic where the footprint
  magnifies. At `None` and `Low` the footprint changes nothing.
- Where either step is not finite the read is of level zero.

### §4. What a slot still does not do

An image with a range (ADR-0477) shows its base: its gain map and parameters would take two more textures
a slot, thirteen of the sixteen a stage may bind, and `image_rendition` in every program.

### Consequences

- **Good:** a minified slot is averaged, and a slot and a paint draw one picture through one function.
- **Good:** an image shader and a program at one quality share a texture.
- **Bad:** a small image also drawn by an image draw holds a texture beside its atlas slot.
- **Bad:** at `Medium` or `High` a program that shows a part of an image enlarged by `uv * 0.25`, or reads a
  table by a value, takes a coarser level than it needs until it names its steps. It read level zero before.
- **Bad:** a program that scales or bends `uv` and does not say so aliases where it compresses, as it did.
- **Bad:** a slot at `None` and an image shader at `None` hold a texture each.
- **Bad:** a slot of no quality named, the default, answers a translucent texel with the precision of its
  product with the alpha, where it answered the texel's own bytes.
- **Bad:** a program that reads four images compiles the read for each. One that reads none calls none of it.
- **Neutral:** a point between two texels is weighed with the eight bits a sampler keeps.

### Confirmation

- `flui_image_matches_an_image_shader_under_every_filter_quality_and_tile_mode`, magnified and minified, from
  a translucent image of bytes and one of half floats.
- `a_program_names_the_steps_of_its_own_coordinate`: `flui_image_grad` over `uv * n` beside the image shader
  that tiles `n` times, `n` in the program alone and half of it in the slot's transform, in a box, a turned
  box, a path, a mesh, a mask and a filter.
- `steps_of_zero_and_not_finite_read_level_zero`.
- `a_slot_at_none_answers_the_texels_as_given`: the bytes of texels whose alpha is 0, 8 and 128.
- `a_read_under_a_branch_is_the_read_outside_it`.
- `a_program_and_an_image_shader_share_a_texture`, by the texture cache's entries, from `Low` up.
- `the_first_frame_of_a_program_filter_reads_the_levels_of_its_slot`: the chain is built in that frame.
- The WGSL of every assembly is validated by naga, and the uniformity rule is read for (`AGENTS.md`).

## Pros and cons of the options

### 1. A texture of its own, the footprint of the fill's `uv`, and a second function

- Good, because it needs no derivative in the program and is exact for the common read.
- Good, because it removes the code that tiles by index.
- Bad, because the level of a scaled coordinate is the author's to say.

### 2. The derivatives at the call

- Good, because it is right for any coordinate, as in GLSL.
- Bad, because every read of a program must then stand in uniform control flow. A program that reads under
  a branch, which ADR-0467 §1 promises is legal, is refused by Tint, and Direct3D's older compiler refuses a
  derivative in a loop that ends by the pixel. WGSL can silence the first by a `diagnostic`, and the value
  is then indeterminate.

### 3. `textureSampleGrad` with an anisotropic sampler

- Good, because one instruction does the read.
- Bad, because the adapter chooses the level and its points, so a slot and a paint would draw two pictures,
  and two adapters two (ADR-0501, option 5).

### 4. The walk, with levels

- Good, because a small image stays in the atlas.
- Bad, because each level costs the integer remainders again, at two levels and up to four points a pixel,
  in four slots of every program.

### 5. Levels only from the second function

- Good, because no read ever takes a level its author did not name.
- Bad, because `FilterQuality::Medium` on a slot would promise what `flui_image` does not do, and the
  shortest program would be the aliased one.
