# ADR-0420: A context's worker builds every keyed pipeline ahead of the frames, and one seam creates and counts them

- **Status:** Superseded (2026-12-19)
- **Date:** 2026-12-08
- **Superseded-by:** [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  in full: it states the whole rule, this record's creation seam as its §5 and its worker as its
  §6, with the first set, the deferred list, the fold of seven blend modes, an application's
  registered programs and the warm-up without a thread as they are built. Before it,
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §1 replaced the sentence that counts the key space as kinds times blend modes and the deferred
  list's contents and counts.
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
  `render_phase/mod.rs`); `google/skia@5db0949ba318d248ebc3d33c73ad1251bf95c243` (`include/gpu/graphite/`
  `PrecompileContext.h` and `precompile/Precompile.h`, `src/gpu/BlendFormula.cpp`); Epic Games, "PSO
  Precaching for Unreal Engine"
  (<https://dev.epicgames.com/documentation/en-us/unreal-engine/pso-precaching-for-unreal-engine>, read
  2026-12-08). Each is cited inline.

## Context and problem statement

A render pipeline costs the driver milliseconds to compile: 4 to 23 ms each on lavapipe and about
100 ms for one that samples through the image filter (More information), more on a mobile driver
with a cold cache. A frame has 8.3 ms at 120 Hz, so one pipeline built by a frame is a dropped
frame.

`flui-engine` builds a `PipelineSet` per target format. ADR-0305 §1 moved the set a first frame
draws with (37 pipelines) to a worker thread. Everything else a frame can ask a set for was built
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
zero. Each site that created a pipeline counted by hand (four cells, one in each of four
structures), and the
uncounted ones are the sites where nobody did. The pipeline cache saved between runs held only
the first set, so each launch compiled the rest again.

The key space is closed: a set's pipelines are named by a small enum of kinds times 14
fixed-function blend modes. Its one open part is an application's `FragmentProgram`s, which this
record leaves as they are: a host that wants one built ahead calls
`HeadlessRenderer::precompile_fragment_program`, and how a windowed application says so is a
decision of its own (`docs/gaps.md`).

Scope: `flui-engine` (`pipelines/`, `gpu_context.rs`, `gpu_context/`, each pipeline site), `clippy.toml`. How does
a frame of a window come to build no pipeline, and how does a build a frame does make stay
visible?

## Decision drivers

- A frame of a window builds no pipeline once its format is warmed: `pipeline_builds == 0` for any
  2D, clip, filter or 3D content.
- The first frame waits for no more than the set ADR-0305 has it wait for; the rest of the key
  space delays it by nothing.
- A build a frame does make is counted wherever it is made; a new site cannot leave the count or
  the driver's cache out (AGENTS.md, "Rules are types").
- The frame path stays synchronous and takes no lock; a value crosses to a worker as ADR-0323 §2
  allows.
- What a context lacks has one owner: the context decides each order from what it holds, at the
  one place every frame passes, and no path that gives a slot a surface has to remember to order
  (AGENTS.md, "Recurring defects": state spread over several records, a rule held by one caller).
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
meets the first, second and eighth drivers together: the first frame waits for 37 pipelines as
before, the other 202 are built while the application builds and shows its first frames, and a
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
pipeline of it, the mipmap downsampler included. The presentation blit states who asks the same
way: the two pipelines a slot's warm-up builds go through `ahead`, and the ones a frame builds for
a format no warm-up reached go through `on_frame`.
`RasterCounters::pipeline_builds` is their sum since the previous report, as before. A worker's
builds are never a frame's: `PipelineSet::build_deferred` answers how many pipelines it created
and leaves the set's count as it was. The count is of pipelines a frame created, not of time a
frame waited: a frame that waits for the worker's first set (§2) reports none.

### §2. The context's worker builds each format's set, then what the set leaves to first use

```rust
// crates/flui-engine/src/pipelines.rs
pub(crate) enum WarmupScope { FirstFrame, EveryKey }

// crates/flui-engine/src/pipelines/deferred.rs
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
  later one down a channel.
- **Every frame orders the format it draws in.** `GpuContext::take_painter` orders before it
  takes anything: `EveryKey` for a window's frame, `FirstFrame` for an offscreen slot's, since a
  test or a capture draws a few frames and pays for what they use. It is the one place where the
  format a frame draws in is known for certain, and every frame passes it, so the order is owed
  to no other path. The earlier orders only start the worker sooner, to overlap the application's
  first build: an offscreen slot's attach, the headless renderer, and `GpuContext::warm_slot` for
  a window at its attach, a restored surface and a display colour change (whatever the configure
  answered: the slot holds the surface and the colour either way) and for every slot of a
  rebuilt device. `warm_slot` reads a window's formats from its surface's capabilities, before a
  size is known, and builds the two presentation pipelines of its swapchain format, which is the
  format the blit is keyed by and need not be the working one. It decides no operation's
  outcome: a panic in it is logged and discarded, and the first frame orders and builds what it
  did not reach. Nothing is ordered on a lost device, nor while its replacement is being
  installed.
- **The context decides each order from what it holds; the worker answers as asked.** A context
  that holds the format's set at a scope the worker has reached orders nothing. Otherwise the
  order names its answer: `Library` when the context has no library and none is on its way,
  `Set` when its library lacks the format, `Held` with a copy of the set its frames draw with
  (`PipelineSet::to_grow`) when it has the format and wants only the rest built. What is on its
  way is kept per format (`PipelineWarmup::owes`; a library is owed with the set of the format
  it is made over), so a frame of one format does not take another format's hand-over for its
  own. The worker keeps every set it built, grown as far as it got, and answers every order from
  it. So a context that lost its library to a painter whose drop panicked orders it again at its
  next frame and is answered with a library over the grown set. A grown set that arrives while
  the context has no library to put it in is dropped, and the frame that draws in its format
  orders it again.
- **First sets come first.** For an order the worker builds the format's `PipelineSet` unless it
  holds one, and answers at once. Only with no order waiting does it build deferred pipelines, one
  `PipelineSet::build_deferred` at a time on its own copy of the set, looking for new orders
  before each. A copy crosses back at the end of an entry once 16 or more pipelines were built
  since the last one, and when the list is done. Lists are built in the order they were asked
  for, and none is cancelled.
- **The closed key space is one list.** `PipelineSet::deferred` names every pipeline a frame can
  ask a set for that `new` leaves to first use, narrowed by the rules the frame path draws by: the
  four-sample twins of the first set, which a pass holding a tessellated edge draws with
  (ADR-0454 §1), the partial frame's background clear (ADR-0469), the clip masks, the path shadow's mask and blur (ADR-0428), the isolation pipelines and their composite, the image-shader cache, the shape, the
  texture composite and the gradients under each fixed-function blend mode (`PORTER_DUFF_MODES`,
  `Plus` first), an image shader over a quad, a mesh and a textured mesh (ADR-0457) under the
  modes whose partial coverage folds into the source alpha, the Y'CbCr pipeline of an external surface (ADR-0444), the 3D pipelines, and last the
  filtered image, isolated and under the twelve modes other
  than `SrcOver` and `Plus`, which costs more than half of the list's time and is the rarest
  drawn. A gradient under a mode that needs the portable compositor is drawn isolated, so the list
  holds no pipeline for it. On a device that can isolate, filter and blend from two sources the
  list is 170 entries and 203 pipelines; where the device blends from one source it is 128 and
  161.
  A frame and the worker build an entry through the same builder, so the two cannot disagree on a
  pipeline's state. The order of the list is a judgement: no run of an application has recorded
  which pipelines its first seconds draw (option 4).
- **A frame takes what is ready and waits only for what it cannot draw without.** After its
  order, `GpuContext::take_painter` drains the worker's channel without blocking and adopts each
  set (`PipelineLibrary::adopt`, `PipelineSet::absorb`: the pipelines the held set lacks). It
  blocks only while the worker owes the library, or the set of the format this frame draws in; a
  set owed to another format does not hold it. The wait is for the whole first set, the
  pipelines of it this frame does not draw with included. A deferred pipeline the worker has not
  reached is built by the frame, counted (§1); the worker is not told, so it later builds its
  own, which the absorb drops.
- **Pipelines cross by value; three handles are shared.** Orders and sets cross on
  `std::sync::mpsc` channels as values (`Send` by the compiler's proof, ADR-0323 §2's `job` and
  `worker-result`). `wgpu` handles are reference-counted, so a set's copy names the same
  pipelines. The two threads share the device, its `DeviceDomain` and the storage the pipeline
  cache is saved to (ADR-0323 §2's `handle`). The worker reads the domain's loss flag before each
  list entry and each save, through the mutex of the submission ledger, which a frame's
  submissions hold for a counter update; no lock is held across a pipeline's creation, and the
  frame path takes none of the worker's.
- **`absorb` names every field**, in the set, in the program cache and in the clip mask cache: a
  cache added to one of them is absorbed or does not compile. An application's program pipelines
  stay with the frames' set: the worker's copy carries none, so a memory trim that lets them go
  is not undone by a copy made earlier.
- **The pipeline cache is saved after each hand-over.** The worker saves a set it has just built
  as soon as it has handed it over, again after each hand-over of a grown set, and before it
  waits for its next order when anything is unsaved. A run that ends after its first frame, or
  part way through the list, leaves the next run what it compiled.
- **A device rebuild orders again.** `GpuContext::install` drops the lost device's worker and
  calls `warm_slot` for every slot of the new device. Those orders cannot unwind the
  installation, so the slots the new device refused always reach their owners.
- **wasm32** has no thread: the frame builds what it draws with, counted, and `warm_slot` creates
  a window's two presentation pipelines at its attach, on the only thread. A warm-up cut into
  slices between frames is not built (`docs/gaps.md`).

Failure paths:

- *The worker panics* (wgpu's error handler, a tracing subscriber). Its thread ends and the
  channel closes. A frame that was waiting for the library or its format's first set resumes the
  panic (`PipelineWarmup::wait`), settles `Retry` as any panicking frame does (ADR-0305 §7), and
  the next frame builds what it needs itself. On the headless renderer the frame that waits is a
  public call (`render`, `precompile_fragment_program`), which resumes the panic to its caller.
  A frame that waited for nothing finds the closed channel in `PipelineWarmup::poll`: the
  panic's text is copied, the payload discarded (`discard_payload`, ADR-0281) and the event
  logged inside a containment of its own, so a subscriber that panics again costs the log and
  not the frame. The ended warm-up stays in the context and takes no order, so that device's
  pipelines are not ordered again; the frames build what they lack, counted, until a rebuild
  starts another worker.
- *A slot's warm-up panics on the context's thread* (the presentation pipelines log as they are
  created). The panic is logged and discarded the same way. The attach, the restore, the colour
  change or the installation answers what it had answered, and the slot's first frame orders its
  format and builds the presentation pipelines that were not reached, counted.
- *The context retires or the device is rebuilt with the worker at work.* `PipelineWarmup`'s
  `Drop` closes the order channel and joins. The worker looks for the close before each order and
  each list entry and after a first set, and ends there: orders it had not started are dropped
  unbuilt, a set built for a context that has gone is neither handed over nor saved, and the
  wait is for the first set or the one entry under way, and the save that follows its hand-over
  (0.34 s and 0.16 s at most on lavapipe, saves apart). The join precedes the request for a new
  device, as ADR-0305's warm-up did, because the Vulkan loader races a pipeline's naming against
  a device's creation, and no worker starts until the new device is installed. A driver that
  hangs inside a create holds the join, and the raster thread with it, without bound: no
  timeout is built (`docs/gaps.md`).
- *The device is lost mid-list.* The worker builds no further entry (a lost device refuses each
  create), hands over what it has, saves nothing, and the rebuild drops it.
- *The storage panics on a save.* The save is lost, not the warm-up (`FirstPanic::contain`), and
  the log of it is contained the same way.
- *The OS refuses the thread.* No warm-up exists and frames build what they draw with, counted.
- *An order arrives for a worker that has ended.* `PipelineWarmup::order` answers `false`, nothing
  is owed, and the frame builds the set.
- *A format stops being drawn* (its window is detached, or moves to another working format).
  Its list is still built to the end, ahead of a list ordered after it.

### Consequences

- Good, because a window's frames build no pipeline once its format is warmed, for the price of
  one background thread's work at launch.
- Good, because a pipeline built by a frame is counted at the one place it can be created, so
  `pipeline_builds` is a number a perf scenario can hold at zero.
- Good, because on Vulkan, where wgpu has a pipeline cache, the saved cache covers the whole key
  space for the next launch. No second launch has been timed, and a create served from the cache
  still validates its descriptor and, on some backends, translates its shader again (option 8).
- Good, because a frame is served whatever path gave its slot a surface: the frame orders for
  itself, and a library or a set the context lost comes back from the worker.
- Bad, because a window's context holds every keyed pipeline of its format where it held the
  first set and what it drew: 148 with the library's downsampler on a device that isolates,
  filters and blends from two sources, 127 where it blends from one. The driver memory of
  pipelines never drawn is not measured on any hardware driver, there is no bound on it, and
  nothing lets a keyed pipeline go: a critical memory trim lets go the presentation pipelines
  and an application's program pipelines only (option 8; `docs/gaps.md`).
- Bad, because a frame that draws a deferred pipeline before the worker reaches it still builds
  it. The list's order (the background clear a window's first partial frame draws, clip masks,
  isolation, `Plus`) puts the likeliest first by judgement,
  and a draw through the isolated path could stand in for a blend mode not yet built (option 5).
- Bad, because the first frame of a format waits for all 37 pipelines of its first set, where
  Impeller's waits for the ones it draws with (option 3), and that wait is in no counter.
- Bad, because the worker is one more thread compiling during the application's start, at the
  default priority and on every native target, with no switch a host can turn. On a device with
  two cores it competes with the first build; the cost is not measured. Bevy creates its
  pipelines on the calling thread on macOS, where it does not use its task pool for them
  (`pipeline_cache.rs:1069-1092`). FLUI's worker runs under the nightly's engine suite on Metal
  and D3D12 (`.github/workflows/nightly-platforms.yml`), which shows it works there and times
  nothing (`docs/gaps.md`, `docs/platform-parity.md`).
- Bad, because `pipeline_builds` now reads higher on a frame that builds a clip mask, 3D
  pipelines, a second format or its own library: the count was wrong before.
- Neutral, because an offscreen context still builds deferred pipelines on first use: its scope
  is `FirstFrame`.

### Confirmation

- clippy: `wgpu::Device::create_render_pipeline` under `disallowed-methods` in `clippy.toml`, with
  one `#[expect]` at `PipelineDevice::create_render_pipeline`, and `create_mesh_pipeline` (a
  render pipeline too) and `create_compute_pipeline` beside it: the engine creates neither, and
  the first of each comes with a method of the seam. The engine's tests are exempt from the lint
  (`lib.rs`), so a test may create a pipeline of its own.
- The compiler: the exhaustive destructuring in `PipelineSet::absorb`,
  `FragmentProgramPipelines::absorb` and `ClipMaskPipeline::absorb`; `Order` and `Warmed` cross a
  channel, so each is `Send` or the worker does not compile.
- `crates/flui-engine/src/gpu_context/warm_up_tests.rs`:
  `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` (frames that draw every
  blend mode over shapes, paths, gradients, images, filtered images and image shaders, the three
  clip masks, the isolated forms, a 3D card scene and a precompiled program report zero builds
  warmed, and unwarmed report exactly the list's pipelines and the program's),
  `a_one_source_devices_key_space_is_every_pipeline_its_frames_ask_for` (the same on a device
  without the second blend source),
  `a_format_a_frame_drew_in_is_warmed_from_the_set_the_context_holds`,
  `a_frame_reports_the_clip_mask_and_3d_pipelines_it_builds`,
  `a_second_formats_set_is_built_ahead_of_its_first_frame`,
  `a_worker_panic_fails_no_frame_that_waits_for_nothing`,
  `a_library_lost_at_a_windows_scope_comes_back_grown_from_the_worker`,
  `a_frame_waits_for_its_own_library_past_another_formats_grown_sets`,
  `a_lost_device_is_ordered_no_pipelines` (nor one being installed),
  `a_frame_that_builds_its_own_library_reports_every_pipeline_of_it`,
  `the_worker_saves_the_pipeline_cache_again_once_the_key_space_is_built`.
- `crates/flui-engine/src/pipelines/deferred.rs`:
  `building_every_deferred_pipeline_leaves_none_to_build` (the list's counts and its order),
  `a_set_absorbs_what_a_copy_of_it_built`,
  `a_library_adopts_a_grown_set_of_a_new_format_with_no_build_counted`,
  `a_library_a_frame_builds_reports_its_set_and_its_downsampler`,
  `the_copy_a_warm_up_grows_carries_no_program_and_no_count`.
- `crates/flui-engine/src/pipelines/variants.rs`:
  `the_keyed_modes_are_every_mode_with_a_fixed_function_state`.
- `crates/flui-engine/src/pipelines/warmup.rs`:
  `the_first_set_is_handed_over_before_the_rest_of_the_key_space`,
  `widening_a_formats_scope_grows_the_set_the_context_holds`,
  `an_order_is_answered_as_it_asks_whatever_the_worker_holds`,
  `a_library_is_owed_with_the_set_of_its_format`,
  `a_second_formats_set_is_built_ahead_of_the_first_formats_key_space`,
  `orders_still_waiting_when_the_context_goes_are_not_built`,
  `a_context_that_goes_while_a_set_is_built_is_handed_nothing`,
  `a_lost_device_ends_the_key_space_under_way`, `a_dropped_warm_up_ends_its_worker`.
- `crates/flui-engine/src/gpu_context/tests/pipelines.rs`:
  `a_device_rebuild_drops_the_warm_up_under_way_and_orders_the_new_devices`,
  `a_library_lost_with_a_torn_painter_is_ordered_and_answered_again`,
  `a_saved_pipeline_cache_seeds_the_next_context`, the warm-up tests ADR-0305 names, which stand,
  and over a scripted window on wgpu's no-op backend:
  `a_window_is_ordered_its_working_formats_key_space_and_its_presentation_pipelines`,
  `warming_a_window_decides_no_operations_outcome` (a panic in the warm-up, and a configure
  refused for its size), `a_panic_warming_a_rebuilt_devices_slots_loses_no_refusal`.
- Held by no test, and read in review: the order at a window's attach and at a restored surface
  (the no-op adapter presents to no surface, so neither path gets past its support check
  headless; they are the lines the colour change's test runs, and the frame's own order serves a
  window they miss); the save that follows a grown set's hand-over, which a test cannot tell
  from the save before the worker waits; that a set owed to another format holds no frame, which
  is a timing. `docs/platform-parity.md` has the row for a run under a real window.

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
  where it waits 0.34 s. Impeller, which starts its pipelines when its context is made, holds
  its first frame only for a pipeline that frame draws with (option 3).

### 3. First set, then the rest, on the worker

- Good, because the first frame's wait is unchanged and the rest overlaps the application's own
  start.
- Good, because the order of the list is the only tuning: no capture, no per-application data.
- Bad, because a draw can still arrive before its pipeline (counted, and rarer as the list
  advances).
- Bad, because a set crosses back several times and is merged; the merge has to name every
  cache, which the destructuring holds.
- Bad, because the first set is one value: the first frame waits for all 37 of its pipelines.
  Impeller's frame waits per pipeline (`GetPipeline` calls `WaitAndGet` on the one it asked for,
  `content_context.cc:204-212`). Readiness per pipeline inside FLUI's first set is not built and
  its gain is not measured (`docs/gaps.md`).
- Bad, because one thread at the default priority is the simplest worker that meets the
  drivers, not a measured choice. A pool, a lower priority, a start held until the first frame
  is shown and a switch for the host are not weighed, for want of a timing on hardware. Bevy has
  the switch (`synchronous_pipeline_compilation`, `pipeline_cache.rs:573-575`).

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
  builds on the frame unless the application declared it. A declaration is work each application
  does and keeps current as its paints change: it breaks the seventh driver.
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
- Good, because FLUI has a stand-in for a blend mode already: `PortableCoveragePipeline` reads
  the mode from a uniform and composites any of the fourteen (`PreparedCoverage::composite`,
  `crates/flui-engine/src/replay/portable_coverage.rs`), and the frame path draws through it,
  isolated, whenever a mode cannot be a blend state on the device. A draw whose blend-mode
  pipeline is not built yet could take that path until the worker arrives.
- Bad, because the stand-in's own pipelines (the compositor and the seven isolation pipelines)
  are in the deferred list today and would have to join the first set, which every first frame
  waits for; because an isolated draw costs a snapshot of its backdrop and an intermediate
  target, so the frames that use it are slower, by an amount not measured; and because the two
  paths are each held to the blend oracle within its tolerance and not to each other, so a
  switch between them between two frames is not known to be invisible.
- Bad, because it covers the blend modes only: a clip mask, an isolation pipeline or a 3D
  pipeline has no stand-in.
- Bad, because FLUI's key space is closed and small, so the time and memory that argue for a
  stand-in in Godot are bounded here (and unmeasured on hardware: Consequences).

Not chosen in this record, and open as an addition to option 3: it would turn "a frame builds a
blend mode's pipeline the worker has not reached" into "a frame draws that mode through the
slower path until the worker arrives" (`docs/gaps.md`).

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
  pixels, and a device without the feature (WebGL2, part of GLES) keeps a pipeline per mode.
  Skia narrows that gap from the other side: with one source and a reverse-subtract equation it
  draws clear, dst-in and modulate under coverage, and dst-out for an opaque source
  (`MakeCoverageSrcCoeffZeroFormula`, `BlendFormula.cpp:60-79`, used at `:122`, `:128`, `:136`,
  `:168`), where FLUI sends `Clear`, `DstIn` and `Modulate` to the portable compositor on such a
  device (`needs_portable`).
- Bad, because it changes how every draw blends, and its gain and its cost per fragment are not
  measured. It is reasoned here, not built.

Not chosen in this record, which decides when pipelines are built and not how many there are.
The list of §2 is what it would shorten, and the count of §1 is what would show its effect.

### 8. Compile into the driver's cache and let the pipeline objects go

Unreal does this for the PSOs it precaches: the engine "deletes PSOs compiled for precaching"
after compiling them, to save memory, and they are "retained in the driver cache", from which a
later load takes a few milliseconds; it also has a switch that keeps some in memory to spare that
load.

Skia Graphite lets go what nothing drew: `PrecompileContext::purgePipelinesNotUsedInMs`
(`PrecompileContext.h:31-37`), and it reports how many precompiled pipelines went unused
(`Skia.Graphite.Precompile.UnusedPrecompiledPipelines`, `PrecompileContext.h:39-44`). FLUI has
neither the purge nor that count, which is the measurement of how much of the key space a window
ever draws.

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
  on a fresh device with dual-source blending, one sample: a format's first set, then 33 pipelines, took
  0.34 s, with the image cache's downsampler 34. What the set left to first use, before the path shadow's three pipelines (ADR-0428) joined it, was 111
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
