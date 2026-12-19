# ADR-0456: Off-frame pipeline warmup folds dual-source blends, retains precompiled programs, and steps incrementally on the Web

- **Status:** Implemented (2026-12-19)
- **Date:** 2026-12-16
- **Supersedes:** [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md)
  §2's first set (what a format's first frame waits for), its wasm32 clause and its rule that the
  worker's copy carries no program pipeline, and §1's context clause that leaves an application's
  programs to `HeadlessRenderer::precompile_fragment_program`
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (one GPU context and its raster executor),
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (four samples on a pass that draws a tessellated edge, `Samples::{One, Four}`),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) (the executor's turn),
  [gaps](../gaps.md#a-frame-can-still-build-a-pipeline)
- **Revised:** 2026-12-19: rewritten to the decision as built. `SrcOver` keeps its own pipeline,
  so a family takes eight pipelines, not seven; the fold covers the shape and the three gradients;
  the first set's head entries cross one by one; registration is a `Result`; the web steps after
  each executor turn that drew; a windowed application's entry through `flui-app` is not built.
- **Sources:** `crates/flui-engine/src/pipelines/deferred.rs`,
  `crates/flui-engine/src/pipelines/warmup.rs`,
  `crates/flui-engine/src/pipelines/variants.rs`,
  `crates/flui-engine/src/pipelines/precompile.rs`,
  `crates/flui-engine/src/gpu_context/warmup.rs`,
  `crates/flui-engine/src/shaders/include/fragment_folded_modes.wgsl`,
  `wgpu-types` 31.0.1 (`Features::DUAL_SOURCE_BLENDING`, `BlendFactor::Src1`),
  Skia Graphite precompilation overview
  ([Introducing Skia Graphite](https://blog.google/chromium/introducing-skia-graphite-chromes/)),
  Flutter Impeller precompiled shader architecture
  ([Impeller](https://docs.flutter.dev/perf/impeller)); the files of Skia and Impeller cited by
  ADR-0420.

## Context and problem statement

ADR-0420 gave each context a worker (`PipelineWarmup`) that builds a format's pipelines off the
frame thread. Four facts were left open ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)):

| Fact | Evidence at the parent commit |
|---|---|
| A format's first frame waits for 36 pipelines, eleven of them the filter and advanced blend pipelines and one the filtered image's `SrcOver` composite, which a plain frame never draws | `FIRST_SET_PIPELINES = 36` (`pipelines/deferred.rs` tests) |
| The shape and each gradient kind build one pipeline per Porter-Duff mode: fourteen at each sample count | `PORTER_DUFF_MODES`, `PipelineSet::deferred` |
| An application's `FragmentProgram` is built ahead only by `HeadlessRenderer::precompile_fragment_program`, for `SrcOver` over a quad in the format selected last, and a critical trim or a device rebuild lets it go | `the_copy_a_warm_up_grows_carries_no_program_and_no_count` |
| wasm32 has no thread: the frame builds every keyed pipeline it first draws with | ADR-0420 §2 |

How does `flui-engine` cut what a first frame waits for and how many pipelines a format needs,
let an application build its programs ahead so that they survive a trim and a device loss, and
warm pipelines between frames where no worker thread exists?

Targets, each held by a test:

| Target | Bar | Held by |
|---|---|---|
| Pipelines a format's first frame waits for | 24 (was 36); the first capture of bench `first_frame` drops (More information) | `FIRST_SET_PIPELINES`, `building_every_deferred_pipeline_leaves_none_to_build`, `a_frame_that_builds_its_own_library_reports_every_pipeline_of_it` |
| Pipelines for the 14 Porter-Duff modes of the shape and of each gradient kind, per sample count, on a device with `DUAL_SOURCE_BLENDING` | 8 (was 14) | `a_two_source_device_draws_fourteen_modes_with_eight_pipelines` |
| A folded mode against the coverage-correct definition at coverage 0, the fringe's and 1 | within the oracle's tolerance, on the folding device and on one without the feature | `coverage_blend_reads_back_as_specified` (its folded case), `gradients_read_back_as_specified` |
| `pipeline_builds` of a window format's first frame through every cache once warmed, a registered program included | 0 | `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` |
| `pipeline_builds` of a registered program's draw after `MemoryPressureLevel::Critical` and after a device rebuild | 0 | `registered_fragment_program_survives_trim_and_device_rebuild` |
| A context with no worker drains its sets' lists in bounded calls, and then builds nothing on a frame | more than one call at a zero budget; 0 builds after | `step_warmup_drains_deferred_list_in_bounded_slices` |

## Decision drivers

- **No frame compiles what could be compiled before it.** A pipeline a frame builds is a dropped
  frame (ADR-0420); what an application declares, and what a frame does not draw, is built
  elsewhere.
- **A smaller key space beats a faster build.** A pipeline that does not exist costs no compile,
  no driver memory and no cache entry on any backend (Skia Graphite's precompile model,
  `PrecompileContext.h`).
- **No `wgpu` type in the application's call.** An application names a program, its blend modes
  and its geometry; the context builds for every format it draws to.
- **A device without `DUAL_SOURCE_BLENDING`** (WebGL2, part of GLES) keeps a pipeline per mode and
  draws exactly as before.
- **The frame path stays synchronous:** no lock, no `async`, no wait on a pipeline the frame does
  not draw.

## Considered options

1. **ADR-0420 alone:** fourteen pipelines per family, a 36-pipeline first set, headless-only
   program precompile, every keyed pipeline built by the frame on wasm32.
2. **Offline compilation, as Impeller does:** compile every shader and blend combination at build
   time into the backend's binary format.
3. **A smaller key space, a smaller first set, registered programs and stepped warm-up:** fold
   the modes that read no destination alpha into one dual-source pipeline per family, move what a
   plain frame does not draw to the head of the worker's list, keep registered programs on the
   context, and build the list in budgeted slices where no thread exists.
4. **Readiness per pipeline, as Impeller's `GetPipeline` waits on one future:** let the first
   frame wait for exactly the pipelines it draws with.

### 1. ADR-0420 alone

- Good, because it is built and measured.
- Bad, because the first frame waits for twelve pipelines it does not draw, and the list holds
  pipelines that a second blend source makes redundant.

### 2. Offline compilation

- Good, because no driver compiles at run time.
- Bad, because `wgpu` takes WGSL and builds a pipeline per driver: there is no portable compiled
  pipeline object to ship (wgpu 31 exposes `PipelineCache` on Vulkan only).

### 3. Smaller key space, smaller first set, registered programs, stepped warm-up

- Good, because every part removes or moves work the measurements name.
- Bad, because a folded pipeline's fragment stage branches on the draw's mode, and the mode
  travels with the draw (the shape's batch uniform, a gradient's instance flags).

### 4. Readiness per pipeline

- Good, because a frame waits for nothing it does not draw.
- Bad, because a set becomes a structure of futures each cache consults, where option 3 gets most
  of the gain by moving twelve pipelines and leaves the set one value.

## Decision

Chosen option: **3**. Option 4 stays open for the 24 pipelines the first set still holds
([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).

### §1. An application registers its programs with the context

```rust
pub struct ProgramPrecompileSpec { /* program, blend modes, quad, mesh */ }

impl ProgramPrecompileSpec {
    pub fn new(program: FragmentProgram) -> Self; // SrcOver over a quad
    pub fn blend_modes(self, modes: impl IntoIterator<Item = BlendMode>) -> Self;
    pub fn quad(self, quad: bool) -> Self;
    pub fn mesh(self, mesh: bool) -> Self;
}

impl GpuContext {
    pub fn register_fragment_program(&mut self, spec: ProgramPrecompileSpec) -> Result<()>;
    pub fn unregister_fragment_program(&mut self, program: &FragmentProgram);
}
```

- Registration checks the program with `naga` and the device's binding limits first, and
  registers nothing when either refuses. A spec of a program registered before takes its place.
  A mode the frame draws through an isolated layer (an advanced mode, or one whose coverage does
  not fold into its alpha) builds the `SrcOver` pipeline, the one that draw uses
  (`shader_fill_draw_mode`, which the frame path calls too).
- The context keeps the list (`RegisteredPrograms`) through a trim and a device rebuild. Each set
  holds the list and keeps the registered pipelines apart from the bounded cache a frame fills:
  neither its bound nor `MemoryPressureLevel::Critical` lets one go, only the program's
  unregistration.
- At registration the context takes every library and set the worker owes, then builds the
  pipelines into each set it holds. Every later order carries the list, and the worker builds
  its pipelines into a set before it answers with it, so the library a rebuilt device's first
  frame waits for holds them. A set built after registration also lists them at the head of its
  deferred list (`DeferredPipeline::Programs`). Where no worker serves the context, a set the
  frame builds takes the list and the frame that first draws a program builds it, counted.
- `HeadlessRenderer::register_fragment_program` and `unregister_fragment_program` forward to the
  context; `precompile_fragment_program` is removed.

### §2. A second blend source folds seven modes into one pipeline

On a device with `wgpu::Features::DUAL_SOURCE_BLENDING`, the shape and the three gradient kinds
draw `Clear`, `Src`, `Dst`, `DstIn`, `DstOut`, `Plus` and `Modulate` (`FOLDED_MODES`) through one
pipeline per sample count (`BlendPipeline::Folded`). Its blend state is `src = One`,
`dst = Src1`, `Add` for colour and alpha (`folded_blend_state`). For the draw's mode the fragment
stage computes the source term `S` and the destination weight `W` at full coverage, and with
coverage `c` hands the blender:

- `src0 = c * S`
- `src1 = (1 - c) + c * W`

so the result is `c * (S + dst * W) + (1 - c) * dst`, the coverage-correct definition:

| Mode | `S` | `W` |
|---|---|---|
| `Clear` | 0 | 0 |
| `Src` | `src` | 0 |
| `Dst` | 0 | 1 |
| `DstIn` | 0 | `src.a` |
| `DstOut` | 0 | `1 - src.a` |
| `Plus` | `src` | 1 |
| `Modulate` | 0 | `src` |

`SrcOver` keeps a fixed-function pipeline of its own: it is the first set's mode, drawn by
nearly every frame, and its fragment stage chooses nothing. The six modes that read the
destination's alpha (`DstOver`, `SrcIn`, `SrcOut`, `SrcAtop`, `DstAtop`, `Xor`) keep a
fixed-function state each. So each family takes eight pipelines at a sample count where it took
fourteen. The draw's mode reaches the stage as its `blend_mode_number`
(`folded_mode_number`): a shape's in the second word of its batch's clip uniform
(`ClipUniform::for_key`), a gradient's in bits 8 to 12 of its instance flags
(`folded_mode_flags`), which a batch of mixed folded modes shares one pipeline with.

The texture composite, the filtered image composite and the image shader keep a pipeline per
mode: their shaders have no second-source assembly. A device without the feature keeps a
pipeline per mode and its isolated path for the modes whose coverage does not fold.

### §3. The first set holds what a plain frame draws

`PipelineSet::new` builds 24 pipelines on a device that isolates, filters and blends from two
sources. The filter and advanced blend pipelines (`FilterPipelines`) and the filtered image's
`SrcOver` composite leave it for the head of the deferred list, after the four-sample twins, the
background clear and the clip masks, and before the path shadow. Each entry of that head
(`DeferredPipeline::hands_over_at_once`) crosses back to the context as soon as it is built; the
rest of the list crosses every 16 pipelines (`HAND_OVER_EVERY`). A frame that draws a filter
before the worker reaches it builds the filter pipelines itself (`PipelineSet::ensure_filters`),
counted. The worker is not told of a pipeline a frame built.

### §4. Without a worker, the context builds its lists between frames

```rust
impl GpuContext {
    pub fn step_warmup(&mut self, budget: web_time::Duration) -> bool;
}
```

Where no worker serves the context (wasm32, which has no thread, or a worker the OS refused or
that ended), each call walks the deferred lists of the sets the context holds and builds entries
until `budget` has passed, at least one entry that builds anything, and answers whether it
stopped before the end of the lists. It keeps no list of its own: the sets are the record of what
is built, so a set replaced by a rebuild or a torn painter is walked as it is. On wasm32 the
executor's `end_turn` calls it with 2 ms after each turn that drew. A context a worker serves
builds nothing here.

## Consequences

- Good, because a first frame waits for 24 pipelines instead of 36, and a format's list holds 173
  pipelines on a device that isolates and filters, with one blend source or two, where it held 203
  with two.
- Good, because an application's programs are built before the frames that draw them, in every
  format, and stay built through memory pressure and device loss.
- Good, because a Web context stops building its key space on the frames that first draw it.
- Bad, because a folded pipeline's fragment stage switches on the mode, and the per-fragment cost
  of that switch is not measured.
- Bad, because a frame that draws a filter in the first moments of a format still builds the
  filter pipelines, and a registration that races an order already sent is served only by waiting
  for that order's answer.
- Bad, because a windowed application has no entry to register a program through: `flui-app`
  hands it no `GpuContext` ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).
- Neutral, because a device without `DUAL_SOURCE_BLENDING` draws exactly as before.

## Confirmation

- `flui-engine`: `a_two_source_device_draws_fourteen_modes_with_eight_pipelines`,
  `coverage_blend_reads_back_as_specified` (`folded_modes_match_the_coverage_correct_definition`),
  `gradients_read_back_as_specified`, `every_blend_mode_has_one_number_in_wgsl_and_rust` (the
  folded assemblies' numbers), `every_shader_text_parses_and_validates_as_wgsl`,
  `building_every_deferred_pipeline_leaves_none_to_build` (the first set's count and the head of
  the list), `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline`,
  `registered_fragment_program_survives_trim_and_device_rebuild`,
  `step_warmup_drains_deferred_list_in_bounded_slices`.

## More information

- Bench `first_frame` (`crates/flui-engine/benches/first_frame.rs`, `FLUI_BENCH_BUILD_MS` 0),
  Windows 11, an RTX 3070 Ti on Direct3D 12, five cold processes each, 2026-12-19. The first
  capture, which waits for the first set: 18.0 to 29.3 s at the parent commit (36 pipelines),
  5.8 to 6.2 s with this record (24 pipelines). The device request (0.30 to 0.53 s before, 0.34
  to 0.44 s after) and the second capture (under 1 ms) did not move. Which of the twelve
  pipelines that left the first set took the time is not split out. No other backend and no
  phone has been timed.
- Not measured: the per-fragment cost of the folded pipeline's switch, and the driver memory a
  format's key space holds after the fold ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).
