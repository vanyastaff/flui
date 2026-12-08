# ADR-0419: A context's worker builds every keyed pipeline ahead of the frames, and one seam creates and counts them

- **Status:** Accepted (2026-12-08)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  §1's warm-up and cache-save clauses only (the first format's library alone built on a worker,
  a second format and the variants built by the frame that first draws them, and pipelines built
  after the warm-up left unsaved).
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the context, its painter and its pipeline cache, which stand);
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (what may cross to the worker); [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (a worker's panic).
- **Sources:** `flutter/flutter@3.50.1 engine/src/flutter/impeller/entity/contents/content_context.cc`,
  `google/skia@chrome/m140 include/gpu/graphite/PrecompileContext.h`, cited inline.

## Context and problem statement

A render pipeline costs the driver milliseconds to compile: 6 to 10 ms each on lavapipe
(`docs/gaps.md`, "Driver pipeline compilation"), more on a mobile driver with a cold cache. A frame
has 8.3 ms at 120 Hz, so one pipeline built by a frame is a dropped frame.

`flui-engine` builds a `PipelineSet` per target format. ADR-0305 §1 moved the set a first frame
draws with (33 pipelines) to a worker thread. Everything else a set holds is built
by the frame that first draws with it:

| Built on first use | Pipelines | Counted in `RasterCounters::pipeline_builds` |
|---|---|---|
| Tessellated shape, texture composite, filtered composite, three gradients, each under 13 blend modes | 78 | yes |
| Image shader over a quad and over a mesh, under 14 blend modes | 25 | yes, but not the three its cache is made with |
| Source and coverage isolation (shape, image, filtered image, three gradients) and their composite | 7 | yes |
| Clip mask membership (rectangles, curves, paths) | 3 | no |
| 3D scene (shadow, PBR, cards, their MSAA and order-independent forms) | 12 | no |
| A second target format's whole set | 33 | no |
| A painter's mipmap downsampler, outside the driver's cache | 1 | no |

So a window that fades a layer with `Plus`, clips to a rounded rectangle or shows a 3D card for
the first time drops a frame, and for four of the rows the counter that should show it reads
zero. Each site that creates a pipeline counted by hand (five cells in four structures), and the
uncounted ones are the sites where nobody did. The pipeline cache saved between runs holds only
the first set, so each launch compiles the rest again.

The key space is closed: a set's pipelines are named by a small enum of kinds times 14
fixed-function blend modes. The only open part is an application's `FragmentProgram`s.

Scope: `flui-engine` (`pipelines/`, `gpu_context.rs`, each pipeline site), `clippy.toml`. How does
a frame of a window come to build no pipeline, and how does a build a frame does make stay
visible?

## Decision drivers

- A frame of a window builds no pipeline once its format is warmed: `pipeline_builds == 0` for any
  2D, clip, filter or 3D content.
- The first frame is not delayed by pipelines it does not draw with.
- A build a frame does make is counted wherever it is made; a new site cannot leave the count or
  the driver's cache out (AGENTS.md, "Rules are types").
- The frame path stays synchronous and takes no lock; a value crosses to a worker as ADR-0323 §2
  allows.
- A context's retirement and a device rebuild wait for one pipeline at most.
- An application captures and ships nothing for its pipelines to be ready.
- A test or a capture that draws a few frames does not pay for a window's whole key space.

## Considered options

1. Keep building on first use, and count every site.
2. Build the whole key space before the first frame.
3. Build the first set, then the rest of the key space, on the worker; the frames take what is
   ready and build what is not.
4. Record the keys an application drew with and replay them at the next launch.
5. Draw with one generic pipeline until the specialised one is built.
6. Skip a draw whose pipeline is still building.

## Decision

Chosen option: 3, with option 1's count as its first section, because it is the only one that
meets the first two drivers together: the first frame waits for 33 pipelines as
today, and the other 128 are built while the application builds and shows its first
frames, in the order they are likeliest to be drawn. The key space is small enough to build
whole: 2.3 s of one background thread on lavapipe, where the first set takes 0.25 s (More
information), which is what makes options 4 and 5 unnecessary here.

### §1. One seam creates a pipeline and counts it

```rust
// crates/flui-engine/src/pipelines.rs
pub(crate) struct PipelineDevice<'a> { /* device, cache, demanded: Option<&'a Cell<u32>> */ }

impl<'a> PipelineDevice<'a> {
    /// Built ahead of the frame that draws with the pipeline.
    pub(crate) fn ahead(device: &'a wgpu::Device, cache: Option<&'a wgpu::PipelineCache>) -> Self;
    /// Built because a frame under way needs the pipeline now; each build adds one to `demanded`.
    pub(crate) fn on_frame(
        device: &'a wgpu::Device,
        cache: Option<&'a wgpu::PipelineCache>,
        demanded: &'a Cell<u32>,
    ) -> Self;
    pub(crate) fn create_render_pipeline(
        self,
        descriptor: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline;
}
```

`PipelineDevice::create_render_pipeline` is the only caller of
`wgpu::Device::create_render_pipeline`, which `clippy.toml` lists under `disallowed-methods`. It
creates through the device's pipeline cache, whatever the descriptor's `cache` holds, and adds one
to `demanded` when the device was made by `on_frame`. A site therefore states when it builds by
the constructor it calls, and cannot build outside the cache or the count.

One cell per `PipelineSet` holds the count of builds its frames asked for
(`PipelineSet::frame_device`); the shape, gradient, program and clip mask caches take the device
from the set and keep no cell and no cache of their own. `PipelineSet::on_frame` and
`PipelineLibrary::on_frame` build a whole set, or a library, as a frame's own work and count every
pipeline of it. The presentation blit counts the pipelines a frame builds for a format no attach
built them for. `RasterCounters::pipeline_builds` is their sum since the previous report, as
before.

### §2. The context's worker builds each format's set, then what the set leaves to first use

```rust
// crates/flui-engine/src/pipelines.rs
pub(crate) enum WarmupScope { FirstFrame, EveryKey }

// crates/flui-engine/src/pipelines/set.rs
pub(crate) enum DeferredPipeline { ClipMasks, PortableCoverage, Shape(BlendMode), /* … */ Scene3d }

impl PipelineSet {
    /// Every pipeline `new` leaves to first use, the likeliest to be drawn first.
    pub(crate) fn deferred(&self, device: &wgpu::Device) -> Vec<DeferredPipeline>;
    pub(crate) fn build_deferred(&mut self, device: &wgpu::Device, which: DeferredPipeline);
    /// Takes every pipeline a clone of this set built further.
    pub(crate) fn absorb(&mut self, other: Self);
}

// crates/flui-engine/src/pipelines/warmup.rs
pub(crate) enum Warmed { Library(PipelineLibrary), Set(wgpu::TextureFormat, Box<PipelineSet>), Settled(u64) }
```

- **One worker per context, fed by orders.** `GpuContext::warm_pipelines(format, scope)` starts
  the worker (`PipelineWarmup`, thread `flui-pipeline-warmup`) at the first order and sends every
  later one down a channel. A window slot's attach orders its format with `EveryKey`; an offscreen
  slot's attach and the headless renderer order `FirstFrame`, since a test or a capture draws a
  few frames and pays for what they use. A format is ordered once per scope; ordered again with
  the wider scope, the set already handed over is grown, not built again.
- **First sets come first.** For an order the worker builds the format's `PipelineSet` and hands
  it over at once (inside a `PipelineLibrary`, with the mipmap downsampler, for a context that has
  none). Only with no order waiting does it build deferred pipelines, one
  `PipelineSet::build_deferred` at a time on a clone of the set, looking for a new order between
  any two. The clone crosses back every 16 pipelines and when the list is done.
- **The closed key space is one list.** `PipelineSet::deferred` names every pipeline a set leaves
  to first use, narrowed to what the device can build: the clip masks, the isolation pipelines and
  their composite, the image-shader cache, each keyed cache under each fixed-function blend mode
  (`PORTER_DUFF_MODES`, `Plus` first), the 3D pipelines, and last the filtered image composite
  under the twelve modes other than `SrcOver` and `Plus`, which costs more than half of the
  list's time and is the rarest drawn. A frame and the worker build an entry
  through the same builder, so the two cannot disagree on a pipeline's state.
- **A frame takes what is ready and waits only for what it cannot draw without.**
  `GpuContext::take_painter` drains the worker's channel without blocking and adopts each set
  (`PipelineLibrary::adopt`, `PipelineSet::absorb`: the pipelines the held set lacks). It blocks
  only while the worker owes the library or the frame's own format's first set. A deferred
  pipeline the worker has not reached is built by the frame, counted (§1); the worker later builds
  its own, which the absorb drops.
- **Nothing is shared but the device.** Orders and sets cross on `std::sync::mpsc` channels as
  values (`Send` by the compiler's proof, ADR-0323 §2's `job` and `worker-result`). `wgpu` handles are
  reference-counted, so a set's clone names the same pipelines. No lock, no atomic.
- **`absorb` names every field.** It destructures the set exhaustively, so a cache added to
  `PipelineSet` is absorbed or does not compile. An application's program pipelines are not
  absorbed: their cache evicts and reclaims, and a clone made earlier still holds what it let go.
- **The pipeline cache is saved whenever the worker runs out of work**, and after each first set
  as before, so the saved cache holds the whole key space from the first run on.
- **A device rebuild orders again.** `GpuContext::install` drops the lost device's worker and
  orders the new device's pipelines for every slot, a window's with `EveryKey`.
- **wasm32** has no thread: the frame builds what it draws with, counted. A warm-up cut into
  slices between frames is not built (`docs/gaps.md`).

Failure paths:

- *The worker panics* (wgpu's error handler, a tracing subscriber). Its thread ends and the
  channel closes. The frame that finds that out while the library or a first set is owed resumes
  the panic, settles `Retry` as any panicking frame does (ADR-0305 §7), and the next frame builds
  what it needs itself; with nothing owed the panic is logged and discarded
  (`discard_payload`, ADR-0281), since it cost only pipelines a frame can build. The context drops
  the ended warm-up, and a format it had ordered is not ordered again on that device.
- *The context retires or the device is rebuilt with the worker mid-list.* `PipelineWarmup`'s
  `Drop` closes the order channel and joins: the worker sees it before its next pipeline, so the
  wait is one list entry: a pipeline, or the twelve `Scene3dPipelines` builds together (127 ms at
  most on lavapipe).
  The join precedes the request for a new device, as ADR-0305's warm-up did, because the Vulkan
  loader races a pipeline's naming against a device's creation.
- *The device is lost mid-list.* The worker stops building deferred pipelines (a lost device
  refuses each create), saves nothing, and the rebuild drops it.
- *The storage panics on a save.* The save is lost, not the warm-up (`FirstPanic::contain`).
- *The OS refuses the thread.* No warm-up exists and frames build what they draw with, counted.
- *An order arrives for a worker that has ended.* `PipelineWarmup::order` answers `false`, nothing
  is owed, and the frame builds the set.

### §3. An application compiles a `FragmentProgram` ahead of the frame that draws it

A program is the one open part of the key space, so its author says when it is needed:
`GpuContext::precompile_fragment_program` builds its `SrcOver` pipeline through
`PipelineDevice::ahead`, uncounted, and the headless renderer forwards to it. A windowed
application reaches it through a raster command and a capability a state acquires in
`create_state`:

```rust
// flui-engine: executor/command.rs
RasterCommand::Precompile { program: FragmentProgram }

// flui-view: a capability of `LifecycleContext`, as `texture_registry` is
ctx.shader_warmup().precompile(&program);
```

The command is lossy by design: refused when the lifecycle queue is full, dropped with a context
that retires, and a program it never reached is built by its first frame, counted. A trim
reclaims program pipelines (`PipelineLibrary::reclaim_fragment_programs`), and the next frame that
draws one builds it again.

### Consequences

- Good, because a window's frames build no pipeline once its format is warmed, for the price of
  one background thread's work at launch.
- Good, because a pipeline built by a frame is counted at the one place it can be created, so
  `pipeline_builds` is a number a perf scenario can hold at zero.
- Good, because the saved cache covers the whole key space, so a second launch on a driver
  without a disk cache of its own compiles nothing.
- Good, because the worker needs no shared state: a set is a value that crosses and is merged.
- Bad, because a window's context holds 162 pipelines for its format where it
  held 34 and what it drew: driver memory for pipelines never drawn, not measured on a device
  (`docs/gaps.md`).
- Bad, because a frame that draws a deferred pipeline before the worker reaches it still builds
  it. The list's order (clip masks, isolation, `Plus`) puts the likeliest first.
- Bad, because `pipeline_builds` now reads higher on a frame that builds a clip mask, 3D
  pipelines, a second format or its own library: the count was wrong before, and a baseline that
  held it is corrected.
- Neutral, because an offscreen context still builds deferred pipelines on first use: its scope
  is `FirstFrame`.

### Confirmation

- clippy: `wgpu::Device::create_render_pipeline` under `disallowed-methods` in `clippy.toml`, with
  one `#[expect]` at `PipelineDevice::create_render_pipeline`.
- The compiler: `PipelineSet::absorb`'s exhaustive destructuring; `Order` and `Warmed` cross a
  channel, so each is `Send` or the worker does not compile.
- `crates/flui-engine/src/gpu_context/warm_up_tests.rs`:
  `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` (every blend mode over
  shapes, paths, gradients, images and image shaders, the three clip masks, a 3D card scene and a
  precompiled program report zero builds, and the same frame unwarmed reports them),
  `a_frame_reports_the_clip_mask_and_3d_pipelines_it_builds`,
  `a_second_formats_set_is_built_ahead_of_its_first_frame`,
  `a_frame_that_builds_its_own_library_reports_every_pipeline_of_it`.
- `crates/flui-engine/src/pipelines/set.rs`: `building_every_deferred_pipeline_leaves_none_to_build`,
  `a_set_absorbs_what_a_clone_of_it_built`.
- `crates/flui-engine/src/pipelines/warmup.rs`:
  `the_first_set_is_handed_over_before_the_rest_of_the_key_space`,
  `widening_a_formats_scope_grows_the_set_already_handed_over`,
  `a_dropped_warm_up_ends_its_worker`.
- `crates/flui-engine/src/gpu_context/tests.rs`:
  `a_device_rebuild_drops_the_warm_up_under_way_and_orders_the_new_devices`, and the warm-up
  tests ADR-0305 names, which stand.
- §3's command and capability are not built: `docs/gaps.md`, "Accepted ADR sections not built
  yet".

## Pros and cons of the options

### 1. Keep building on first use, and count every site

- Good, because it is the smallest change, and the count becomes true.
- Bad, because the first frame that draws a blend mode, a clip or a 3D scene still drops: the
  count shows the defect and does not remove it.

### 2. Build the whole key space before the first frame

- Good, because no frame ever builds a pipeline, with no hand-over of partial sets.
- Bad, because the first frame waits for 162 pipelines where it waits for
  34: on lavapipe 2.5 s where it waits 0.25 s. Impeller creates its
  default pipelines at start and its source says what that costs: "Futures for the following
  pipelines may block in case the first frame is rendered without the pipelines being ready. Put
  pipelines that are more likely to be used first."
  (`flutter/flutter@3.50.1 engine/src/flutter/impeller/entity/contents/content_context.cc:630-632`).

### 3. First set, then the rest, on the worker

- Good, because the first frame's wait is unchanged and the rest overlaps the application's own
  start.
- Good, because the order of the list is the only tuning: no capture, no per-application data.
- Bad, because a draw can still arrive before its pipeline (counted, and rarer as the list
  advances).
- Bad, because a set crosses back several times and is merged; the merge has to name every
  cache, which the destructuring holds.

Impeller goes half of this way: its variants beyond the default are created when first asked for
(`CreateIfNeeded`, `content_context.cc:163-176`) and so are runtime-effect pipelines
(`GetCachedRuntimeEffectPipeline`, `content_context.cc:988-1000`), on the frame. Godot 4.4 goes
the whole way for its own key space: it "will detect which pipelines are needed and precompile
them at load-time" on background threads
(<https://docs.godotengine.org/en/stable/tutorials/performance/pipeline_compilations.html>).

### 4. Record the keys an application drew with and replay them at the next launch

- Good, because it builds exactly what the application uses, and scales to an open key space.
  Skia Graphite does this: `PrecompileContext::precompile(sk_sp<SkData> serializedPipelineKey)`
  with keys gathered through `ContextOptions::PipelineCallback`
  (`google/skia@chrome/m140 include/gpu/graphite/PrecompileContext.h:57-63`).
- Bad, because the first run of an application, and the first use of a feature in any run, still
  builds on the frame: it is the SkSL warm-up Flutter retired, with the capture automated.
- Bad, because it needs a key format stable across versions and a store for it. A closed key
  space of this size is cheaper to build whole. It becomes the right tool if the key space
  grows past what a launch can build.

### 5. Draw with one generic pipeline until the specialised one is built

- Good, because no draw waits and none is wrong: Godot's ubershaders do this for materials.
- Bad, because FLUI's variants differ by fixed-function blend state, which no shader branch can
  stand in for; a generic pipeline per blend mode is the variant itself.

### 6. Skip a draw whose pipeline is still building

- Good, because no frame waits.
- Bad, because the frame is wrong: content appears a frame or more late, and a damage-tracked
  window would have to repaint it when the pipeline lands. `wgpu` 30 exposes no asynchronous
  pipeline creation to hang it on.

## More information

- SwiftUI gives an application the same entry as §3 for its own shaders:
  `func compile(as type: Shader.UsageType) async throws`, which "attempts to asynchronously
  compile a shader function, to minimize the chance of stalling when it is first used for
  rendering" (<https://developer.apple.com/documentation/swiftui/shader/compile(as:)>).
- Measured on lavapipe (Mesa's software Vulkan, 4 cores, release build, 2026-12-08), each
  pipeline created once on a fresh device: a format's first set is 33 pipelines and 0.25 s, with
  the image cache's downsampler 34; what the set leaves to first use is 128 pipelines in 116 list
  entries and 2.3 s, of which the thirteen filtered image composites take 1.35 s (about 100 ms
  each, the longest single entry 127 ms) and the other 115 pipelines 0.95 s. The count and the
  time of a hardware driver, and its memory for 162 pipelines, are not measured (`docs/gaps.md`).
- Revisit when the key space stops being closed and small: a blend mode or a shader variant per
  material, or MSAA variants of the shape pipeline, would multiply the list, and option 4 then
  replaces the list's tail.
