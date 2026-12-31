# ADR-0467: A fragment program reads up to four images, and draws as a filter with a declared reach

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-16
- **Revised:** 2026-12-24: §1 gives the textures of a program and its uniform block a group each (ADR-0524).
- **Revised:** 2026-12-29: §5 states the range of a program's answer, which the host cut to `0..=1`.
- **Revised:** 2026-12-29: §1 states the images of a slot as ADR-0564 has them.
- **Supersedes:** [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  §1 for `ProgramDraws`' fields only: `ProgramDraws` and
  `ProgramPipelineKey` gain the program's uses (`Paint`, `Filter`, `Mask`)
- **Superseded-by:** [ADR-0564](ADR-0564-a-fragment-programs-image-is-tiled-by-the-sampler-and-read-at-the-footprint-it-names.md)
  §1 only for where a slot's texels lie, how they are tiled and which level is read
- **Related:** [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (§1, a program registered and built off the frame: its `ProgramDraws` gains the program's use),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (an image filter lowers onto the frame graph: a program filter is one more pass kind),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) (§5, a filter's
  lengths are the node's: a reach is such a length, with a map of its own to the device),
  [ADR-0468](ADR-0468-a-backdrop-filter-runs-any-image-filter-chain-planned-against-the-live-attachment.md)
  (§1, a backdrop runs a layer's filter chain: a program filters the backdrop through it)
- **Revised:** 2026-12-24: §2 names the function that maps a reach to the device, which is not the one that
  maps a kernel, and states the closure of a program filter as the footprint its reach grows, taken whole

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A program is WGSL defining `flui_fragment(frag_coord, uv) -> vec4<f32>` and reading `flui_uniform(i)`; `FragmentProgram::try_new` validates it with naga, and pipelines are cached per target format by `ProgramPipelineKey = (u64, BlendMode, ProgramGeometry)` at one sample | `crates/flui-painting/src/paint/shader.rs:669-775`, `crates/flui-engine/src/pipelines/fragment_program.rs:208,393,425-472`, `crates/flui-engine/src/replay.rs:835-845` |
| The host bind group has one binding, the 4208-byte uniform block; a program cannot sample an image | `pipelines/fragment_program.rs:32,78-87,314-328` |
| A program is a paint's shader only; a shader mask refuses it as `Error::UnsupportedMaskShader`, and draws its mask over the whole working viewport | `crates/flui-engine/src/error.rs:195`, `crates/flui-engine/src/painter/shader_mask.rs:22-31,45-47,80,88-113` |
| `FragmentShader` is `{ program, uniforms }`; its `PartialEq` and serde cover both, and the display list compares a paint through them | `crates/flui-painting/src/paint/shader.rs:1102-1108` |
| `FragmentShader::with_f32` and `with_vec4` ignore a non-finite value or an out-of-range offset and return the shader unchanged | `crates/flui-painting/src/paint/shader.rs:1136-1160` |
| An image shader carries `image`, `tile_mode_x`, `tile_mode_y`, `transform` and `filter_quality`, and its WGSL samples with `textureSampleLevel` through the atlas `uv_rect` | `crates/flui-painting/src/paint/shader.rs:526-545`, `crates/flui-engine/src/shaders/image_shader.wgsl:253-254` |
| The layer damage closure matches `ImageFilter` with wildcard arms in several functions, which give an unknown filter no reach | `crates/flui-layer/src/damage/closure.rs:273-290,328-375,510-530` |

So a custom effect that reads a texture (a displacement map, a noise lookup, a ripple over the
content below) cannot be written, and the content under a widget cannot be filtered by a program.

Other engines answer the same question:

- Skia's `SkImageFilters::RuntimeShader` takes a `sampleRadius`, the most a child is sampled away
  from the output pixel, and documents that the output is unbounded unless the caller restricts it
  to the input's bounds (`include/effects/SkImageFilters.h`).
- SwiftUI splits `colorEffect`, `distortionEffect` and `layerEffect`, and gives the last two a
  per-axis `maxSampleOffset`.
- Flutter's `ImageFilter.shader` binds the input as sampler 0. Its tracker records:
  - an input sampler fixed to nearest (flutter/flutter#188365);
  - a wrong UV or rect when the child is clipped (#185175, #181660);
  - padding that differs per backend (#177795).

## Decision drivers

- **A program reads images,** with the sampling an image shader has.
- **A program can filter a layer's content, the backdrop, and mask content,** as the built-in
  filters and shaders do.
- **The reach is a bound the engine holds, not a promise:** a program cannot read its input
  farther than it declared, so damage and input bounds stay exact on full and partial frames.
- **One bind-group layout for every program and use.**
- **A wrong input is refused where it is written,** and a refusal at replay fails closed.

## Considered options

1. Keep programs as paint shaders over uniforms only.
2. Image slots, and a program filter whose input is read through an offset clamped to a per-axis
   reach the author declares, with output restricted to the input's bounds.
3. Image slots, and a program filter that samples its input at any uv and declares a reach it is
   trusted to keep (Flutter's shape).
4. Image slots, and a program filter with unbounded reach, whose damage is its whole output region.
5. A bind-group layout per program, derived from its WGSL by naga reflection.

## Decision

Chosen option: 2. It turns the reach from a promise into a clamp, so a wrong reach draws a
clamped sample rather than stale pixels on a partial frame. Option 3 shows the stale edge Skia's
and Flutter's contracts leave to the author. Option 4 repaints the whole region whenever anything
under it changes. Option 5 gives up the one layout.

### §1. Image slots

A program binds four `texture_2d<f32>` slots, their samplers and the input of §2 at group 1, which is kept
while they stand, and its host block at group 2, at an offset of the frame's uniform ring
([ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md) §1).
The block holds one 48-byte record per slot (its inverse 2×3 transform, the two tile modes, the filter
quality and the levels it reads): 4512 bytes, held by a `const` size assertion, of which a draw
writes those up to the last uniform its program was given. A slot is an `ImageShader`, the
type an image paint already uses, so a slot has per-axis tile modes, a transform and a filter
quality, and reads the texture an image shader of its quality reads (ADR-0564 §1).

A program reads a slot through `flui_image(slot: u32, uv: vec2<f32>) -> vec4<f32>`:
- `uv` is normalised to the slot image, 0 to 1 over its width and height, before the slot's
  transform;
- the read uses `textureSampleLevel` with an explicit level, so it is legal in non-uniform
  control flow;
- the sampler tiles it, the footprint of the fill's own `uv` names the level at `Medium` and `High`, and a
  program names another footprint by `flui_image_grad` ([ADR-0564](ADR-0564-a-fragment-programs-image-is-tiled-by-the-sampler-and-read-at-the-footprint-it-names.md) §3).

A slot that is not given reads a 1 × 1 transparent texture.

`FragmentShader` becomes `{ program, uniforms, images: [Option<ImageShader>; 4] }`, so its
`PartialEq`, its serde form and the display list's comparison cover the images. A new image in a
slot is a new paint, and its chunk repaints. The image is set with
`FragmentShader::try_image(self, slot: ImageSlot, image: ImageShader) -> Result<Self,
FragmentShaderError>`, `ImageSlot` a newtype over `0..4`.

An image the texture cache cannot load refuses the draw. One counter covers that refusal for an
image shader and for a program slot: `RasterCounters::shader_images_missing`, with a trace event.

### §2. A program as a filter

`ImageFilter::Program { shader: FragmentShader, reach: Reach }`. `Reach` holds two lengths, x and
y, in the node's space, each in `0..=256`. `Reach::mapped_device_reach` takes them to the device: the half
sides of the box around the rectangle of the two under the map.
`ImageFilter::try_program` builds it; a reach out of range or non-finite is `FragmentShaderError`.

The filter's input is not an image slot. A program reads it through `flui_input(offset:
vec2<f32>) -> vec4<f32>`, where `offset` is in device pixels from the output pixel and the host
clamps each axis to the mapped reach. The four slots stay the author's in every use. The input's
sampling is bilinear, and a sample past the input's content reads transparent. The pass draws only
over the input's content bounds (Skia's restricted output), so a program that inks transparent
input does not draw outside them. `uv` is normalised over the input's content bounds and
`frag_coord` is in the node's space, so neither depends on the frame's attachment or its damage.

The engine lowers the filter as one image-filter pass on the frame graph (ADR-0429). Its input
region is the output grown by the mapped reach. Its damage closure is every kernel's (ADR-0304 §6,
`filter_closure`): the box of its content grown by the mapped reach, taken whole, read and written, by
damage that meets it. Every `ImageFilter` match in `closure.rs` loses its wildcard arm, so a new
variant states its reach in each.

A backdrop runs the filter through ADR-0468 §1's chain and needs that record. A shader mask
accepts a program as its mask. The mask draws over the mask's bounds, not the working viewport,
and its `uv` is normalised over those bounds.

### §3. Pipelines, keys and refusals

A program's `ProgramPipelineKey` (inside each target format's `FragmentProgramPipelines`) and
ADR-0456 §1's `ProgramDraws` (`crates/flui-engine/src/pipelines/registered.rs:25`) gain its use
(`Paint`, `Filter`, `Mask`), all drawn in one-sample passes (ADR-0454 §1), so a program registered
for a filter is built as a filter pipeline for each warmed target format. The bind-group layout
stays one for every program and use.

A program refused at replay fails closed:
- a filter or mask whose pipeline cannot be built, or whose slot image is missing, draws nothing
  for the content it covers;
- the content is not drawn unfiltered or unmasked: the quad that shows the layer of a refused mask, or the output
  of a refused filter, is left out of its segment, and the layers beside it in the same target are shown
  (ADR-0429 §4). A mask mixed by a mode that reads what is under it is a layer over the content it masks, and that
  content is left out with it;
- the refusal is counted.

### §4. Inputs written once

`try_f32` and `try_vec4` replace `with_f32` and `with_vec4`. They return `FragmentShaderError` for
a non-finite value or an offset outside the declared uniform bytes. Every caller moves in the same
change, and the old names go.

### §5. The answer

A program answers a straight colour in extended sRGB, in the range of a `Color` (ADR-0470 §2): each channel
within `±65504`, so an HDR highlight and a colour outside sRGB reach the target, and the alpha within
`0..=1`. The host bounds both (`answeredColor`), so that no answer stores infinity in a half float, which a
blur would spread. A target of 8 bits clips what it stores, as it does any other paint's.

### Consequences

- Good, because a program samples textures and filters what lies below a widget, and a wrong reach
  clamps rather than leaving stale pixels.
- Good, because every program shares one bind-group layout, and a slot is the image shader the
  engine already draws.
- Bad, because a program filter cannot read farther than 256 px or outside its input's content.
- Bad, because the public `with_f32` and `with_vec4` change name and return type.

### Confirmation

- A readback test: a program sampling an asymmetric four-channel image at slot 2 with
  `tile_mode_x: Repeat`, `tile_mode_y: Decal` reads the expected texels; an unbound slot reads
  transparent.
- A readback test: a program filter with reach (8, 2) that reads `flui_input((12, 0))` reads the
  texel 8 px away, on a full frame and on a partial frame whose damage touches the filter's edge.
- A readback test: a program filter over a layer equals the same program over a captured image of
  the layer; through ADR-0468 the same over a backdrop.
- A damage test: `ImageFilter::Program` with reach (8, 2) under a scale of 2 grows damage by
  (16, 4) device px; no `ImageFilter` match in `crates/flui-layer/src/damage/closure.rs` has a
  wildcard arm.
- A display-list test: two paints whose program shaders differ only in a slot's image are unequal
  and repaint.
- Refusal tests: `try_f32(_, f32::NAN)`, `try_image` with a slot past 3, and `try_program` with a
  reach of 300 return `FragmentShaderError`; a filter whose slot image is missing draws nothing
  and counts one `shader_images_missing`.
- A registration test: a program registered for `Filter` draws its first filter frame with the
  painter's pipeline-build count (`FramePainter::take_pipeline_builds`,
  `crates/flui-engine/src/painter.rs:1236`, reported through
  `crates/flui-engine/src/frame/painter_reports.rs:137`) at 0.
- A readback test: `a_program_answers_an_extended_colour` (`crates/flui-engine/src/tests/hdr_readback.rs`).

## Pros and cons of the options

### 1. Uniforms only

- Good, because nothing changes.
- Bad, because no effect that reads a texture or filters content can be written.

### 2. Slots, clamped per-axis reach, restricted output

- Good, because damage and input bounds hold whatever the program reads, and one layout serves
  every use.
- Bad, because a program filter cannot sample its input at an arbitrary uv.

### 3. Any uv, trusted reach

- Good, because the program reads its input like any texture.
- Bad, because a wrong reach shows stale pixels at the edge on a partial frame.

### 4. Unbounded reach

- Good, because any effect can be written.
- Bad, because the filter's whole region repaints whenever anything beneath it changes.

### 5. Layout per program

- Good, because a program declares any number of images.
- Bad, because the pipeline cache and `ProgramDraws` gain a layout per program.
