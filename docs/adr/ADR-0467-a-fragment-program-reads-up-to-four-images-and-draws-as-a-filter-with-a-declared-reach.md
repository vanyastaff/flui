# ADR-0467: A fragment program reads up to four images, and draws as a filter with a declared reach

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (§1, a program precompiled off the frame: the image slots join its key),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (an image filter lowers onto the frame graph: a program filter is one more pass kind)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A program is WGSL defining `flui_fragment(frag_coord, uv) -> vec4<f32>` and reading `flui_uniform(i)`; the engine wraps it with coverage and the `@group(2)` clip, validates it with naga and caches pipelines by id | `crates/flui-painting/src/paint/shader.rs:485-492`, `crates/flui-engine/src/pipelines/fragment_program.rs:318-357` |
| The host bind group has one binding, the 4208-byte uniform block; a program cannot sample an image | `pipelines/fragment_program.rs:30-46,180-194` |
| A program is a paint's shader only: no image filter, backdrop filter or shader mask takes one; a shader mask refuses it as `UnsupportedMaskShader` | `crates/flui-painting/src/paint/effects.rs:635`, `crates/flui-engine/src/painter/shader_mask.rs:74,170` |
| `FragmentShader::with_f32` and `with_vec4` ignore a non-finite value or an out-of-range offset and return the shader unchanged | `paint/shader.rs:932-958` |
| The layer damage closure matches `ImageFilter` with wildcard arms that give an unknown filter no reach | `crates/flui-layer/src/damage/closure.rs:280-287,612-660` |

So a custom effect that reads a texture (a displacement map, a noise lookup, a ripple over the
content below) cannot be written, and the content under a widget cannot be filtered by a program.

The question: what may a program read, and where may it draw?

## Decision drivers

- **A program reads images,** sampled with a chosen filter and tile mode.
- **A program can filter a layer's content and the backdrop,** as the built-in filters do.
- **Damage stays exact:** a filter that reads pixels around its output says how far, and damage
  grows by that.
- **One pipeline layout for every program,** so a program's pipeline needs no layout of its own.
- **A wrong input is refused where it is written,** not dropped.

## Considered options

1. Keep programs as paint shaders over uniforms only.
2. Image slots on a program, and a program image filter whose reach the author declares.
3. Image slots, and a program filter that may read anywhere in its input (unbounded reach).
4. A bind-group layout per program, derived from its WGSL by naga reflection.

## Decision

Chosen option: 2, because a declared reach keeps damage, input bounds and partial frames exact,
which option 3 cannot, and fixed slots keep one layout, which option 4 gives up for a per-program
layout and a pipeline cache keyed by it.

### §1. Image slots

The host group gains, after the uniform, four `texture_2d<f32>` slots and their samplers. A
program reads them through `flui_image(slot: u32, uv: vec2<f32>) -> vec4<f32>` (premultiplied), and
a slot it is not given reads a 1 × 1 transparent texture, so every program shares one layout.
`FragmentShader` gains `try_image(self, slot: ImageSlot, image: Image, sampling: ImageSampling,
tile: TileMode) -> Result<Self, ProgramInputError>`, with `ImageSlot` a newtype over `0..4`. The
images are the draw's, decoded by the image cache as an image shader's are; a slot whose image
fails to decode is a counted, traced refusal of the draw (`RasterCounters::program_inputs_missing`),
not a silent skip.

### §2. A program as a filter

`ImageFilter` gains `Program { shader: FragmentShader, reach: Reach }`, `Reach` a newtype over the
device pixels the program may read away from each output pixel, `0..=256`. The filter's input, the
layer's content or the backdrop, is bound as slot 0, and its output pixel stands where its input
pixel stood. The engine lowers it as one image-filter pass on the frame graph (ADR-0429), with an
input region of the output grown by `reach`. The damage closure grows a program filter's damage by
`reach`, and its `ImageFilter` matches lose their wildcard arms, so every filter states its reach.
A shader mask accepts a program as its mask.

### §3. Inputs written once

`with_f32` and `with_vec4` become `try_f32` and `try_vec4`, returning `ProgramInputError` for a
non-finite value or an offset outside the declared uniform bytes.

### Consequences

- Good, because a program can sample textures and filter what lies below a widget, with exact damage.
- Good, because every program still shares one layout and one cache key shape.
- Bad, because a program filter that would read farther than 256 px cannot be written.
- Bad, because the public `with_f32` and `with_vec4` change name and return type.

### Confirmation

- A readback test: a program sampling an asymmetric four-channel image at slot 2 with each tile
  mode reads the expected texels; an unbound slot reads transparent.
- A readback test: a program filter with reach 8 over a layer and over a backdrop matches the same
  program applied to a captured image; a partial frame whose damage touches the filter's edge
  repaints the reach.
- A damage test: `ImageFilter::Program` with reach 8 grows damage by 8 device px; the closure's
  `ImageFilter` matches have no wildcard arm (`rg "_ =>" crates/flui-layer/src/damage/closure.rs`
  inside them finds nothing).
- `try_f32` with `f32::NAN` and with an offset past the uniform bytes returns `ProgramInputError`.
- A shader mask with a program as its mask reads back as the mask's alpha.

## Pros and cons of the options

### 1. Uniforms only

- Good, because nothing changes.
- Bad, because no effect that reads a texture or filters content can be written.

### 2. Slots and a declared reach

- Good, because damage and input bounds stay exact, and one layout serves every program.
- Bad, because the author states the reach, and a wrong one shows stale pixels at the edge.

### 3. Unbounded reach

- Good, because any effect can be written.
- Bad, because a program filter's damage and input are the whole layer on every frame.

### 4. Layout per program

- Good, because a program declares any number of images.
- Bad, because the pipeline cache and the precompile key (ADR-0456) gain a layout per program.
