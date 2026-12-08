# ADR-0419: A context's worker builds every keyed pipeline ahead of the frames, and one seam creates and counts them

- **Status:** Accepted (2026-12-08)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  §1's warm-up and cache-save clauses only (which pipelines the worker builds, who builds a second
  format and the keyed variants, where a worker's panic lands, what a device rebuild orders, and
  when the pipeline cache is saved).
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the context, its painter and its pipeline cache, which stand);
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (what may cross to the worker); [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (a worker's panic).
- **Sources:** `flutter/flutter@3.50.1 engine/src/flutter/impeller/entity/contents/content_context.cc`;
  `godotengine/godot-docs@db50fcf144b7ab3fc3382f93e0351f46caed3c2c tutorials/performance/pipeline_compilations.rst`
  (the 4.4 manual); `bevyengine/bevy@v0.16.0 crates/bevy_render/src/` (`render_resource/pipeline_cache.rs`,
  `render_phase/mod.rs`); `google/skia@5db0949ba318d248ebc3d33c73ad1251bf95c243 include/gpu/graphite/`
  (`PrecompileContext.h`, `precompile/Precompile.h`); Epic Games, "PSO Precaching for Unreal Engine"
  (<https://dev.epicgames.com/documentation/en-us/unreal-engine/pso-precaching-for-unreal-engine>, read
  2026-12-08). Each is cited inline.

## Context and problem statement

A render pipeline costs the driver milliseconds to compile: 4 to 23 ms each on lavapipe and about
100 ms for one that samples through the image filter (More information), more on a mobile driver
with a cold cache. A frame has 8.3 ms at 120 Hz, so one pipeline built by a frame is a dropped
frame.

`flui-engine` builds a `PipelineSet` per target format. ADR-0305 §1 moved the set a first frame
draws with (33 pipelines) to a worker thread. Everything else a frame can ask a set for was built
by the frame that first drew with it:

| Built on first use | Pipelines | Counted in `RasterCounters::pipeline_builds` |
|---|---|---|
| Tessellated shape, texture composite and filtered image composite, each under 13 blend modes | 39 | yes |
| Three gradients under the 12 modes a gradient is drawn in directly | 36 | yes |
| Image shader over a quad and over a mesh, under the modes it is drawn in directly | 14 | yes, but not the three its cache is made with |
| Source and coverage isolation (shape, image, filtered image, three gradients) and their composite | 7 | yes |
| Clip mask membership (rectangles, curves, paths) | 3 | no |
| 3D scene (shadow, PBR, cards, their MSAA and order-independent forms) | 12 | no |
| A second target format's whole set | 33 | no |
| A painter's mipmap downsampler, outside the driver's cache | 1 | no |

So a window that fades a layer with `Plus`, clips to a rounded rectangle or shows a 3D card for
the first time dropped a frame, and for four of the rows the counter that should show it read
zero. Each site that created a pipeline counted by hand (five cells in four structures), and the
uncounted ones are the sites where nobody did. The pipeline cache saved between runs held only
the first set, so each launch compiled the rest again.

The key space is closed: a set's pipelines are named by a small enum of kinds times 14
fixed-function blend modes. Its one open part is an application's `FragmentProgram`s, which this
record leaves as they are: a host that wants one built ahead calls
`HeadlessRenderer::precompile_fragment_program`, and how a windowed application says so is a
decision of its own (`docs/gaps.md`).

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
- The context and the worker cannot disagree on what is owed: one rule decides what an order is
  answered with (AGENTS.md, "Recurring defects": state spread over several records).
- A context's retirement and a device rebuild wait for the work under way, never for the list.
- An application captures and ships nothing for its pipelines to be ready.
- A frame is never drawn with content missing because a pipeline was not ready.
- A test or a capture that draws a few frames does not pay for a window's whole key space.

## Considered options

1. Keep building on first use, and count every site.
2. Build the whole key space before the first frame.
3. Build the first set, then the rest of the key space, on the worker; the frames take what is
   ready and build what is not.
4. Build what an application is known to draw: the keys an earlier run recorded, or the paints it
   declares.
5. Draw with a stand-in pipeline until the specialised one is built.
6. Skip a draw whose pipeline is not ready.
7. Fold blend modes into fewer pipelines with a second blend source.
8. Compile into the driver's cache and let the pipeline objects go.

## Decision

Chosen option: 3, with option 1's count as its first section, because it is the only one that
meets the first, second and eighth drivers together: the first frame waits for 33 pipelines as
before, the other 111 are built while the application builds and shows its first frames, and a
draw that outruns the worker is still drawn, by a build the frame makes and reports. The key
space is small enough to build whole: 2.4 s of one background thread on lavapipe, where the first
set takes 0.34 s (More information). Options 7 and 8 would shrink what option 3 builds or holds;
neither removes the need to build it ahead, and neither is decided here.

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
`wgpu::Device::create_render_pipeline`, which `clippy.toml` lists under `disallowed-methods`. The
cache is the seam's to name: a descriptor leaves its `cache` field `None` and the seam fills it
with the device's pipeline cache. A build is counted, when the device was made by `on_frame`, once
the create has returned, so a create that unwinds counts nothing. A site therefore states when it
builds by the constructor it calls, and cannot build outside the cache or the count.

One cell per `PipelineSet` holds the count of builds its frames asked for
(`PipelineSet::frame_device`); the shape, gradient, program and clip mask caches take the device
from the set and keep no cell and no cache of their own. `PipelineSet::on_frame` and
`PipelineLibrary::on_frame` build a whole set, or a library, as a frame's own work and count every
pipeline of it, the mipmap downsampler included (`PipelineLibrary::over_on_frame`). The
presentation blit counts the pipelines a frame builds for a format no attach built them for.
`RasterCounters::pipeline_builds` is their sum since the previous report, as before. A worker's
builds are never a frame's: `PipelineSet::build_deferred` answers how many pipelines it created
and leaves the set's count as it was.

### §2. The context's worker builds each format's set, then what the set leaves to first use

```rust
// crates/flui-engine/src/pipelines.rs
pub(crate) enum WarmupScope { FirstFrame, EveryKey }

// crates/flui-engine/src/pipelines/set.rs
pub(crate) enum DeferredPipeline { ClipMasks, PortableCoverage, Shape(BlendMode), /* … */ Scene3d }

impl PipelineSet {
    /// Every pipeline a frame can ask for that `new` leaves to first use, the likeliest first.
    pub(crate) fn deferred(&self, device: &wgpu::Device) -> Vec<DeferredPipeline>;
    /// Builds one entry ahead of the frames and answers how many pipelines that created.
    pub(crate) fn build_deferred(&mut self, device: &wgpu::Device, which: DeferredPipeline) -> u32;
    /// A copy for the worker to build further: no program pipeline, no build counted.
    pub(crate) fn to_grow(&self) -> Self;
    /// Takes every pipeline a copy of this set built further.
    pub(crate) fn absorb(&mut self, other: Self);
}

// crates/flui-engine/src/pipelines/warmup.rs
/// What the worker answers an order with.
pub(crate) enum WarmupStart { Library, Set, Held(Box<PipelineSet>) }
pub(crate) enum Warmed { Library(PipelineLibrary), Set(wgpu::TextureFormat, Box<PipelineSet>) }
```

- **One worker per context, fed by orders.** `GpuContext::warm_pipelines(format, scope)` starts
  the worker (`PipelineWarmup`, thread `flui-pipeline-warmup`) at the first order and sends every
  later one down a channel. A window orders its working format with `EveryKey` wherever it comes
  to hold a surface or changes the formats it draws in: its attach, a restored surface, a display
  colour change, a device rebuild (`GpuContext::warm_window`). The same call builds the two
  presentation pipelines of the window's swapchain format, which is the format the blit is keyed
  by and need not be the working one. An offscreen slot's attach and the headless renderer order
  `FirstFrame`, since a test or a capture draws a few frames and pays for what they use. A format
  is ordered once per scope. A lost device is ordered nothing.
- **An order names its answer, and the worker answers as asked, whatever it holds.** The context
  decides from what it holds when it orders: `Library` when it has no library and none is on its
  way, `Set` when its library lacks the format, `Held` with a copy of the set its frames draw
  with (`PipelineSet::to_grow`) when it has the format and wants only the rest built. The context
  counts what it is owed from the same value (`PipelineWarmup::owes_library`, `owes(format)`), so
  the two sides cannot disagree: a context that lost its library to a painter whose drop panicked
  orders `Library` again and the worker, which still holds the format's set, answers with a
  library over a copy of it.
- **First sets come first.** For an order the worker builds the format's `PipelineSet` unless it
  holds one, and answers at once. Only with no order waiting does it build deferred pipelines, one
  `PipelineSet::build_deferred` at a time on its own copy of the set, looking for new orders
  before each. A copy crosses back after every 16 pipelines and when the list is done.
- **The closed key space is one list.** `PipelineSet::deferred` names every pipeline a frame can
  ask a set for that `new` leaves to first use, narrowed by the rules the frame path draws by: the
  clip masks, the isolation pipelines and their composite, the image-shader cache, the shape, the
  texture composite and the gradients under each fixed-function blend mode (`PORTER_DUFF_MODES`,
  `Plus` first), an image shader under the modes whose partial coverage folds into the source
  alpha, the 3D pipelines, and last the filtered image, isolated and under the twelve modes other
  than `SrcOver` and `Plus`, which costs more than half of the list's time and is the rarest
  drawn. A gradient under a mode that needs the portable compositor is drawn isolated, so the list
  holds no pipeline for it. On a device that can isolate, filter and blend from two sources the
  list is 97 entries and 111 pipelines; where the device blends from one source it is 76 and 90.
  A frame and the worker build an entry through the same builder, so the two cannot disagree on a
  pipeline's state. The order of the list is a judgement: no run of an application has recorded
  which pipelines its first seconds draw (option 4).
- **A frame takes what is ready and waits only for what it cannot draw without.**
  `GpuContext::take_painter` drains the worker's channel without blocking and adopts each set
  (`PipelineLibrary::adopt`, `PipelineSet::absorb`: the pipelines the held set lacks). It blocks
  only while the worker owes the library, or the first set of the format this frame draws in; a
  set owed to another format does not hold it. A deferred pipeline the worker has not reached is
  built by the frame, counted (§1); the worker later builds its own, which the absorb drops.
- **Nothing is shared but the device.** Orders and sets cross on `std::sync::mpsc` channels as
  values (`Send` by the compiler's proof, ADR-0323 §2's `job` and `worker-result`). `wgpu` handles are
  reference-counted, so a set's copy names the same pipelines. No lock, no atomic.
- **`absorb` names every field**, in the set, in the program cache and in the clip mask cache: a
  cache added to one of them is absorbed or does not compile. An application's program pipelines
  stay with the frames' set: the worker's copy carries none, so a memory trim that lets them go
  is not undone by a copy made earlier.
- **The pipeline cache is saved after each hand-over.** The worker saves a set it has just built
  as soon as it has handed it over, again after each hand-over of a grown set, and before it
  waits for its next order when anything is unsaved. A run that ends after its first frame, or
  part way through the list, leaves the next run what it compiled.
- **A device rebuild orders again.** `GpuContext::install` drops the lost device's worker and
  orders the new device's pipelines for every slot, a window's through `warm_window`.
- **wasm32** has no thread: the frame builds what it draws with, counted. A warm-up cut into
  slices between frames is not built (`docs/gaps.md`).

Failure paths:

- *The worker panics* (wgpu's error handler, a tracing subscriber). Its thread ends and the
  channel closes. A frame that was waiting for the library or its format's first set resumes the
  panic (`PipelineWarmup::wait`), settles `Retry` as any panicking frame does (ADR-0305 §7), and
  the next frame builds what it needs itself. A frame that waited for nothing finds the closed
  channel in `PipelineWarmup::poll`: the panic's text is copied, the payload discarded
  (`discard_payload`, ADR-0281) and then the event logged, and the frame draws. The ended
  warm-up stays in the context and takes no order, so that device's pipelines are not ordered
  again; the frames build what they lack, counted, until a rebuild starts another worker.
- *The context retires or the device is rebuilt with the worker at work.* `PipelineWarmup`'s
  `Drop` closes the order channel and joins. The worker looks for the close before each order and
  each list entry and after a first set, and ends there: orders it had not started are dropped
  unbuilt, and the wait is for the first set or the one entry under way (0.34 s and 0.16 s at
  most on lavapipe). The join precedes the request for a new device, as ADR-0305's warm-up did,
  because the Vulkan loader races a pipeline's naming against a device's creation.
- *The device is lost mid-list.* The worker builds no further entry (a lost device refuses each
  create), hands over what it has, saves nothing, and the rebuild drops it.
- *The storage panics on a save.* The save is lost, not the warm-up (`FirstPanic::contain`), and
  the log of it is contained the same way.
- *The OS refuses the thread.* No warm-up exists and frames build what they draw with, counted.
- *An order arrives for a worker that has ended.* `PipelineWarmup::order` answers `false`, nothing
  is owed, and the frame builds the set.

### Consequences

- Good, because a window's frames build no pipeline once its format is warmed, for the price of
  one background thread's work at launch.
- Good, because a pipeline built by a frame is counted at the one place it can be created, so
  `pipeline_builds` is a number a perf scenario can hold at zero.
- Good, because the saved cache covers the whole key space, so a second launch on a driver
  without a disk cache of its own compiles nothing.
- Good, because the worker needs no shared state, and what it owes has one owner: the order.
- Bad, because a window's context holds 145 pipelines for its format where it held 34 and what it
  drew. The driver memory of pipelines never drawn is not measured on any hardware driver, there
  is no bound on it and nothing lets a pipeline go (option 8; `docs/gaps.md`).
- Bad, because a frame that draws a deferred pipeline before the worker reaches it still builds
  it. The list's order (clip masks, isolation, `Plus`) puts the likeliest first by judgement.
- Bad, because the worker is one more thread compiling during the application's start, at the
  default priority and on every native target, with no switch a host can turn. On a device with
  two cores it competes with the first build; the cost is not measured. Bevy creates its
  pipelines on the calling thread on macOS, where it does not use its task pool for them
  (`pipeline_cache.rs:1069-1092`), and FLUI's worker has not run on Metal (`docs/gaps.md`,
  `docs/platform-parity.md`).
- Bad, because `pipeline_builds` now reads higher on a frame that builds a clip mask, 3D
  pipelines, a second format or its own library: the count was wrong before, and a baseline that
  held it is corrected.
- Neutral, because an offscreen context still builds deferred pipelines on first use: its scope
  is `FirstFrame`.

### Confirmation

- clippy: `wgpu::Device::create_render_pipeline` under `disallowed-methods` in `clippy.toml`, with
  one `#[expect]` at `PipelineDevice::create_render_pipeline`, and `create_compute_pipeline`
  beside it: the engine creates none, and the first one comes with a method of the seam. The
  engine's tests are exempt from the lint (`lib.rs`), so a test may create a pipeline of its own.
- The compiler: the exhaustive destructuring in `PipelineSet::absorb`,
  `FragmentProgramPipelines::absorb` and `ClipMaskPipeline::absorb`; `Order` and `Warmed` cross a
  channel, so each is `Send` or the worker does not compile.
- `crates/flui-engine/src/gpu_context/warm_up_tests.rs`:
  `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` (frames that draw every
  blend mode over shapes, paths, gradients, images, filtered images and image shaders, the three
  clip masks, the isolated forms, a 3D card scene and a precompiled program report zero builds
  warmed, and unwarmed report exactly the list's 111 pipelines and the program's),
  `a_format_a_frame_drew_in_is_warmed_from_the_set_the_context_holds`,
  `a_frame_reports_the_clip_mask_and_3d_pipelines_it_builds`,
  `a_second_formats_set_is_built_ahead_of_its_first_frame`,
  `a_worker_panic_fails_no_frame_that_waits_for_nothing`,
  `a_lost_device_is_ordered_no_pipelines`,
  `a_frame_that_builds_its_own_library_reports_every_pipeline_of_it`,
  `the_worker_saves_the_pipeline_cache_again_once_the_key_space_is_built`.
- `crates/flui-engine/src/pipelines/set.rs`:
  `building_every_deferred_pipeline_leaves_none_to_build` (the list's counts and its order),
  `a_set_absorbs_what_a_copy_of_it_built`,
  `a_library_adopts_a_grown_set_of_a_new_format_with_no_build_counted`,
  `a_library_made_on_a_frame_over_a_warmed_set_reports_its_downsampler`,
  `the_copy_a_warm_up_grows_carries_no_program_and_no_count`.
- `crates/flui-engine/src/pipelines/variants.rs`:
  `the_keyed_modes_are_every_mode_with_a_fixed_function_state`.
- `crates/flui-engine/src/pipelines/warmup.rs`:
  `the_first_set_is_handed_over_before_the_rest_of_the_key_space`,
  `widening_a_formats_scope_grows_the_set_the_context_holds`,
  `an_order_is_answered_as_it_asks_whatever_the_worker_holds`,
  `a_second_formats_set_is_built_ahead_of_the_first_formats_key_space`,
  `orders_still_waiting_when_the_context_goes_are_not_built`,
  `a_lost_device_ends_the_key_space_under_way`, `a_dropped_warm_up_ends_its_worker`.
- `crates/flui-engine/src/gpu_context/tests.rs`:
  `a_device_rebuild_drops_the_warm_up_under_way_and_orders_the_new_devices`,
  `a_library_lost_with_a_torn_painter_is_ordered_and_answered_again`,
  `a_saved_pipeline_cache_seeds_the_next_context`, and the warm-up tests ADR-0305 names, which
  stand.
- No headless test attaches a window, so `GpuContext::warm_window` (the order at an attach, a
  restore and a display colour change, and the blit's pipelines of the swapchain format) is read
  in review and owed a run on a device (`docs/platform-parity.md`).

## Pros and cons of the options

### 1. Keep building on first use, and count every site

- Good, because it is the smallest change, and the count becomes true.
- Bad, because the first frame that draws a blend mode, a clip or a 3D scene still drops: the
  count shows the defect and does not remove it. Godot 4.4 records the same defect for its own 2D
  renderer: "The engine does not currently feature precompilation for 2D elements and stutters
  will show up when the 2D node is drawn for the first time" (`pipeline_compilations.rst:100-102`).

### 2. Build the whole key space before the first frame

- Good, because no frame ever builds a pipeline, with no hand-over of partial sets.
- Bad, because the first frame waits for 145 pipelines where it waits for 34: on lavapipe 2.7 s
  where it waits 0.34 s. Impeller, which starts its pipelines when its context is made, does not
  hold the first frame for them either (option 3).

### 3. First set, then the rest, on the worker

- Good, because the first frame's wait is unchanged and the rest overlaps the application's own
  start.
- Good, because the order of the list is the only tuning: no capture, no per-application data.
- Bad, because a draw can still arrive before its pipeline (counted, and rarer as the list
  advances).
- Bad, because a set crosses back several times and is merged; the merge has to name every
  cache, which the destructuring holds.

Impeller takes the first half of this. It starts every default pipeline when its context is made,
asynchronously (`CreateDefault`, `/*async=*/true`, `content_context.cc:121-136`), orders them
by likelihood because "Futures for the following pipelines may block in case the first frame is
rendered without the pipelines being ready. Put pipelines that are more likely to be used first."
(`content_context.cc:630-632`), and creates a default the frame reaches first on the frame
(`GetDefault`, `/*async=*/false`, `content_context.cc:143-153`). It stops there: a variant beyond
the default (another blend mode, a stencil mode) is created on the frame that first asks for it
(`CreateIfNeeded`, `CreateVariant(/*async=*/false, …)`, `content_context.cc:163-197`), and so is a
runtime effect's pipeline (`GetCachedRuntimeEffectPipeline`, `content_context.cc:988-999`).
FLUI's first set is Impeller's defaults; this option adds the variants, which a closed key space
lets it list.

### 4. Build what an application is known to draw

Skia Graphite has both forms. An application declares ahead the paints it will draw
(`Precompile(PrecompileContext*, const PaintOptions&, DrawTypeFlags, SkSpan<const RenderPassProperties>)`,
`precompile/Precompile.h:41-55`: "Precompilation allows clients to create pipelines ahead of time
based on what they expect to draw"), or replays keys a run recorded
(`PrecompileContext::precompile(sk_sp<SkData> serializedPipelineKey)`, "Serialized pipeline keys can
be acquired via the ContextOptions::PipelineCallback", `PrecompileContext.h:56-63`).

- Good, because it builds exactly what the application uses, and scales to an open key space.
- Bad, because the first run of an application, and the first use of a feature in any run, still
  builds on the frame unless the application declared it. A declaration is the SkSL warm-up
  Flutter retired, written by hand in another form: it breaks the seventh driver.
- Bad, because the recorded form needs a key format stable across versions and a store for it. A
  closed key space of this size is cheaper to build whole.
- Open as an addition, not weighed as a replacement: a list ordered by what an earlier run drew
  would replace the judgement in `PipelineSet::deferred` with a measurement, and it becomes the
  right tool for the list's tail if the key space grows past what a launch can build.

### 5. Draw with a stand-in pipeline until the specialised one is built

Godot 4.4 does this for 3D materials: "Ubershaders are a special version of the shader that are
able to change these constants while rendering, which means Godot can precompile just one
pipeline ahead of time and compile the more optimized versions on the background during gameplay"
(`pipeline_compilations.rst:42-49`). Its reason for not building every pipeline is an open key
space: "for each shader, there can be dozens of pipelines or more! This makes it difficult for an
engine to compile them ahead of time, both because it would be very slow, and because it would
take up a lot of memory" (`pipeline_compilations.rst:28-31`).

- Good, because no draw waits and none is wrong.
- Bad, because a stand-in has to draw the same pixels. FLUI's variants differ by blend state, not
  by a specialisation constant, and a shader stands in for a blend state only where option 7's
  fold exists: for the modes it folds, the stand-in is the pipeline; for the others there is none.
- Bad, because FLUI's key space is closed and small, so the time and memory that argue for a
  stand-in in Godot are bounded here (and unmeasured on hardware: Consequences).

### 6. Skip a draw whose pipeline is not ready

Bevy does this: `PipelineCache::get_render_pipeline` "returns a successfully created render
pipeline if any, or `None` if the pipeline was not created yet" while a task of its pool creates
it (`pipeline_cache.rs:662-678`, `1069-1081`), and the command that binds an item's pipeline
answers `RenderCommandResult::Skip` for `None` (`render_phase/mod.rs:1700-1718`). Unreal's PSO
precaching has it as the default for a primitive whose PSOs are still compiling: its proxy is
created late, which will "skip the draw until the PSO is ready".

- Good, because no frame waits, with a worker of the engine's own and no asynchronous creation
  asked of the graphics API.
- Bad, because the frame is wrong, which the eighth driver forbids: a dialog appears without its
  shadow or its clip, and a golden capture of that frame fails. A game's object arriving a frame
  late is accepted there; a control drawn incomplete is not.
- Bad, because a damage-tracked window does not draw that region again by itself: the pipeline's
  arrival would have to raise damage for every draw that was skipped.

### 7. Fold blend modes into fewer pipelines with a second blend source

With `Features::DUAL_SOURCE_BLENDING` a fragment shader hands the blend unit a second colour.
Under the one state `One, OneMinusSrc1` a uniform can select every mode whose result is
`S' + D·f` with `S'` and `f` computed from the source and the coverage alone: `Clear`, `Src`,
`Dst`, `SrcOver`, `DstIn`, `DstOut`, `Modulate`, and `Plus` at full coverage. That is eight of
the fourteen in one pipeline. The six that weight the source by the destination's alpha
(`DstOver`, `SrcIn`, `SrcOut`, `SrcAtop`, `DstAtop`, `Xor`) keep a state each.

- Good, because it removes pipelines instead of building them earlier: seven of the thirteen
  modes of each keyed cache, and with them about half of the filtered image composites, which
  are 1.27 s of the list's 2.4 s on lavapipe.
- Good, because a mode change between two draws stops being a pipeline change, so runs of mixed
  modes batch.
- Bad, because it needs the feature. It extends what the second-source pipelines of
  `pipelines/variants.rs` already do for partial coverage under the modes that change uncovered
  pixels, and a device without the feature (WebGL2, part of GLES) keeps a pipeline per mode, so
  both forms live.
- Bad, because it changes how every draw blends, and its gain and its cost per fragment are not
  measured. It is reasoned here, not built.

Not chosen in this record, which decides when pipelines are built and not how many there are.
The list of §2 is what it would shorten, and the count of §1 is what would show its effect.

### 8. Compile into the driver's cache and let the pipeline objects go

Unreal does this for the PSOs it precaches: the engine "deletes PSOs compiled for precaching"
after compiling them, to save memory, and they are "retained in the driver cache", from which a
later load takes a few milliseconds; it also has a switch that keeps some in memory to spare that
load.

- Good, because the context holds only the pipelines its frames drew, with the driver's cache
  (and on Vulkan FLUI's saved `wgpu::PipelineCache`) holding the compiled code of the rest.
- Bad, because the frame that first draws with a pipeline still creates it. A create is more than
  the driver's lookup: wgpu validates the descriptor and, on the backends that translate a shader
  for each pipeline, translates it again. The cost of such a hit on the frame is not measured.
- Bad, because it reopens the count: a build that is cheap only when the cache is warm reads the
  same in `pipeline_builds` as one that compiles.

Not chosen: 145 pipelines per window format is a bound, and holding them is what makes the first
driver hold on every backend, the ones without a pipeline cache in wgpu included. It becomes the
measure to take if a hardware driver's memory for the key space proves high (`docs/gaps.md`).

## More information

- Measured on lavapipe (Mesa's software Vulkan, 4 cores, 2026-12-08), each pipeline created once
  on a fresh device with dual-source blending, one sample: a format's first set is 33 pipelines
  and 0.34 s, with the image cache's downsampler 34. What the set leaves to first use is 111
  pipelines in 97 list entries and 2.4 s: the thirteen filtered image composites take 1.27 s
  (about 100 ms each) and the filtered image isolation 0.16 s, the longest single entry; the 36
  gradients take 0.53 s, the 12 pipelines of a 3D scene 0.07 s as one entry, and the other 49
  pipelines 0.35 s. No hardware driver has been timed, on a desktop or a phone, and none has had
  its memory for 145 pipelines read (`docs/gaps.md`).
- The stored pipeline cache is refused past 64 MiB (`MAX_ENVELOPE_BYTES`,
  `crates/flui-engine/src/pipelines/store.rs`), which its source holds to be far above a driver's
  cache for the engine's pipelines. A save over it is skipped with a warning and the earlier
  value kept; the size of a hardware driver's data for the whole key space is not measured.
- Revisit when the key space stops being closed and small: a blend mode or a shader variant per
  material, or MSAA variants of the shape pipeline, would multiply the list, and option 4's
  recorded keys then order or replace the list's tail. Revisit option 7 once a perf scenario
  holds `pipeline_builds` and the list's time on a hardware driver is known.
