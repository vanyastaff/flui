# ADR-0456: Off-frame pipeline warmup folds dual-source blends, retains precompiled programs, and steps incrementally on the Web

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Partially supersedes:** [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md)
  (extends the worker and `PipelineSet` with dual-source Porter-Duff folding, per-pipeline readiness
  for the first set, retained application `FragmentProgram` precompilation, and incremental
  between-frame warmup on `wasm32`)
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (one GPU context and its raster executor),
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (four samples on a pass that draws a tessellated edge, `Samples::{One, Four}`),
  [gaps](../gaps.md#a-frame-can-still-build-a-pipeline)
- **Sources:** `crates/flui-engine/src/pipelines/deferred.rs`,
  `crates/flui-engine/src/pipelines/warmup.rs`,
  `crates/flui-engine/src/pipelines/variants.rs`,
  `crates/flui-engine/src/gpu_context.rs`,
  `wgpu-types` 31.0.1 (`Features::DUAL_SOURCE_BLENDING`, `BlendFactor::Src1`),
  Skia Graphite precompilation overview
  ([Introducing Skia Graphite](https://blog.google/chromium/introducing-skia-graphite-chromes/)),
  Flutter Impeller precompiled shader architecture
  ([Impeller](https://docs.flutter.dev/perf/impeller)).

## Context and problem statement

ADR-0420 introduced a per-context background worker (`PipelineWarmup`) and `wgpu::PipelineCache`
so keyed pipelines for a window's surface format are built off the frame thread. Four gaps remain
open ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)):

| Fact | Evidence |
|---|---|
| `PipelineSet::new` eagerly builds 36 pipelines before the first frame of a format can draw | `FIRST_SET_PIPELINES = 36` (`crates/flui-engine/src/pipelines/deferred.rs`) |
| Each shader family (`Shape`, `TextureComposite`, `Gradient`, `FilteredComposite`, `ImageShader`) compiles one pipeline per Porter-Duff blend mode (14 modes) | `PORTER_DUFF_MODES` (`crates/flui-engine/src/pipelines/variants.rs`), `PipelineSet::deferred` (`pipelines/deferred.rs`) |
| `FragmentProgram` precompilation exists only on `HeadlessRenderer::precompile_fragment_program`, compiles only `SrcOver` over a quad for the last selected format, and is dropped by `trim_memory` or device rebuild | `crates/flui-engine/src/headless.rs`, `pipelines/deferred.rs::the_copy_a_warm_up_grows_carries_no_program_and_no_count` |
| `wasm32` has no OS worker thread, so every keyed pipeline is built synchronously on the frame that first draws it | `crates/flui-engine/src/pipelines/warmup.rs` |

How should `flui-engine` reduce cold first-frame wait and pipeline count, allow windowed
applications to precompile `FragmentProgram`s that survive memory trims and device loss, and warm
pipelines off-frame on single-threaded Web targets?

Targets, each held by a test or perf scenario in Confirmation:

| Target | Bar |
|---|---|
| Mid-frame `RasterCounters::pipeline_builds` in a warmed window scenario | `0` from frame 1 onward |
| Porter-Duff pipeline count per shader family on `DUAL_SOURCE_BLENDING` devices | `7` instead of `14` (8 modes folded into 1 dual-source pipeline) |
| Dual-source folded blend accuracy against fixed-function Porter-Duff | within `1` code of `255` for all 8 folded modes |
| Registered `FragmentProgram` after `trim_memory(Critical)` and device rebuild | `0` mid-frame `pipeline_builds` on first draw after recovery |
| Web (`wasm32`) / single-threaded warmup slice | completes the deferred list across bounded `step_warmup` calls without stalling a frame |

## Decision drivers

- **Zero mid-frame compilation after warmup:** an application that declares its custom fragment
  programs ahead of time must not stutter on first draw, after memory pressure, or after device
  loss.
- **Smaller key space beats faster compilation:** every pipeline eliminated from the closed key
  space cuts compile time, driver memory, and `PipelineCache` size across every backend (Skia
  Graphite's core lesson).
- **No `wgpu` format leak in public API:** application code describes programs, blend modes, and
  geometry forms, never raw `wgpu::TextureFormat` values; `GpuContext` compiles for every attached
  surface format.
- **Graceful fallback without `DUAL_SOURCE_BLENDING`:** devices that lack dual-source blending
  (GLES 3.0, WebGL2, WebGPU without the extension) keep the existing per-mode pipelines.
- **Synchronous frame path:** warmup never blocks a frame on a pipeline the frame does not use.

## Considered options

1. **Status quo (ADR-0420 alone):** keep all 14 per-mode pipelines, 36-pipeline synchronous first
   set, headless-only `FragmentProgram` precompile, and on-demand compilation on `wasm32`.
2. **Impeller-style build-time monolithic compilation:** pre-compile every shader and blend
   combination offline into target-specific shader libraries. Rejected because `wgpu` accepts WGSL
   at runtime and cannot ship pre-compiled DXIL/MSL/SPIR-V pipeline state objects across arbitrary
   GPU drivers.
3. **Skia Graphite-style reduced key space + explicit program registration + incremental Web
   stepping:** fold the 8 `dst_a`-independent Porter-Duff modes into one dual-source pipeline where
   hardware supports it, split the first set into a minimal synchronous core plus worker-fed
   entries with per-pipeline readiness, retain `ProgramPrecompileSpec` on `GpuContext`, and expose
   budgeted `step_warmup` for single-threaded hosts.

## Decision

Chosen option: **3**.

### §1. Application `FragmentProgram` precompilation

`GpuContext` exposes a typed registration API (forwarded through `flui-app` and `HeadlessRenderer`
without exposing `wgpu::TextureFormat`):

```rust
pub struct ProgramPrecompileSpec {
    pub program: FragmentProgram,
    pub blend_modes: SmallVec<[BlendMode; 2]>, // default: [BlendMode::SrcOver]
    pub quad: bool,                            // default: true
    pub mesh: bool,                            // default: false
}

impl GpuContext {
    pub fn register_fragment_program(&mut self, spec: ProgramPrecompileSpec);
    pub fn unregister_fragment_program(&mut self, id: FragmentProgramId);
}
```

- `GpuContext` keeps the registered `ProgramPrecompileSpec` list across `trim_memory` and device
  loss/rebuild.
- When a program is registered, or when a new format attaches, or when a new device is installed
  after loss, `PipelineWarmup` queues the program's `(blend_mode, quad/mesh)` pipelines for every
  active format on the worker thread.
- `HeadlessRenderer::precompile_fragment_program` forwards to `register_fragment_program` with
  default `[BlendMode::SrcOver]` over a quad so existing callers keep working and gain survival
  across trims.

### §2. Dual-source Porter-Duff folding (ADR-0420 option 7)

On adapters advertising `wgpu::Features::DUAL_SOURCE_BLENDING`, eight of the fourteen Porter-Duff
modes depend only on source color and source alpha (never on `dst_a`):

| Mode | `src0` (factor `One`) | `src1` (factor `Src1`) |
|---|---|---|
| `Clear` | `(0, 0, 0, 0)` | `(0, 0, 0, 0)` |
| `Src` | `src` | `(0, 0, 0, 0)` |
| `Dst` | `(0, 0, 0, 0)` | `(1, 1, 1, 1)` |
| `SrcOver` | `src` | `(1 - src.a)` |
| `DstIn` | `(0, 0, 0, 0)` | `(src.a)` |
| `DstOut` | `(0, 0, 0, 0)` | `(1 - src.a)` |
| `Plus` | `src` | `(1, 1, 1, 1)` |
| `Modulate` | `(0, 0, 0, 0)` | `src` |

With hardware blend state `src_factor = One`, `dst_factor = Src1`, `operation = Add`, and
per-pixel anti-aliased coverage `c` in `0..=1`:

- `out0 = c * src0`
- `out1 = (1.0 - c) + c * src1`

This evaluates `c * (src0 + dst * src1) + (1 - c) * dst` in a single pass with one pipeline per
shader family instead of eight, and removes portable-coverage isolation passes for `Clear`, `Src`,
`DstIn`, `DstOut`, and `Modulate` on dual-source adapters. The remaining six `dst_a`-dependent
modes (`DstOver`, `SrcIn`, `SrcOut`, `SrcAtop`, `DstAtop`, `Xor`) keep fixed-function blend states,
reducing each family from 14 Porter-Duff pipelines to 7.

On adapters without `DUAL_SOURCE_BLENDING`, the engine keeps the existing per-mode pipelines and
portable coverage fallback unchanged.

### §3. Per-pipeline readiness for the first set

`PipelineSet::new` currently builds all 36 `FIRST_SET_PIPELINES` synchronously before frame 1 can
begin. Under this decision:

- `PipelineSet::new` builds only the minimal core set needed by a plain UI frame (solid/instanced
  shapes, glyphs, blit/present) synchronously.
- The remaining first-set entries (gradients, shadows, blur/filter effects, advanced blends) move
  to the front of `PipelineSet::deferred`, handed over in small batches (`HAND_OVER_EVERY = 4` for
  priority entries, `16` for tail entries).
- A frame that draws only core primitives never waits for gradient, shadow, or blur compilation;
  a frame that draws one of those before the worker finishes builds only that single entry on
  demand and notifies the worker to skip it.

### §4. Incremental between-frame warmup on Web (`wasm32`)

On `wasm32` (no worker thread), `GpuContext` exposes:

```rust
pub fn step_warmup(&mut self, budget: web_time::Duration) -> bool
```

- Each call builds deferred entries for active formats until `budget` elapses (always building at
  least one entry when work remains) and returns `true` while entries remain.
- The web host calls `step_warmup` with a 2 ms budget after presenting each frame (or during idle
  ticks), draining the deferred list across early frames instead of stalling the first frame that
  uses a new blend mode or filter.

## Consequences

- **Good:** cuts Porter-Duff pipelines per shader family in half on desktop/mobile GPUs with
  `DUAL_SOURCE_BLENDING`, shrinking cold compile time, driver memory, and `PipelineCache` size.
- **Good:** eliminates mid-frame stalls for registered `FragmentProgram`s even across memory trims
  and device loss.
- **Good:** cuts time-to-first-frame by building only core pipelines synchronously.
- **Good:** brings off-frame warmup to `wasm32` without requiring Web Workers or async wgpu
  pipeline creation.
- **Bad:** shader families that participate in dual-source folding carry a small branch on the
  blend-mode tag in their fragment stage (8-way `switch` on a uniform/instance integer).
- **Neutral:** adapters without `DUAL_SOURCE_BLENDING` keep the existing 14-mode path.

## Confirmation

- `flui-engine`:
  - `dual_source_folded_porter_duff_matches_fixed_function` (readback oracle comparing all 8 folded
    modes with partial coverage against fixed-function Porter-Duff within 1 code of 255).
  - `registered_fragment_program_survives_trim_and_device_rebuild` (asserts `pipeline_builds == 0`
    on first draw after `trim_memory(Critical)` and after simulated device loss/rebuild).
  - `first_frame_with_core_primitives_waits_only_for_core_pipelines` (asserts synchronous core
    build count is strictly below `FIRST_SET_PIPELINES` and deferred priority entries complete on
    the worker).
  - `step_warmup_drains_deferred_list_in_bounded_slices` (verifies `step_warmup` completes all
    deferred entries across multiple calls with `pipeline_builds == 0` afterward).
- Perf scenario: window warmup scenario in `flui-engine` recording before/after time-to-first-frame,
  pipeline count, and `pipeline_builds == 0` from frame 1 onward, written into
  `docs/plans/specs/engine-capabilities/design.md`.
