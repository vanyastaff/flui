# ADR-0513: A pipeline is built once a device, by whoever needs it first, and found in one table

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-24: §1 names a pipeline's shaders and not their modules, which are compiled where a pipeline
  is created from the text, and §4 what is saved on Direct3D 12 as well (ADR-0519); §1 makes a pipeline layout with
  the first pipeline over it; 2026-12-28: §4 warms an adapter that is the processor with the likely list alone
- **Supersedes:**
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  §1 for who builds a registered program's pipelines, and when, only; §3 in full (the first set);
  §4 for what `step_warmup` walks only; §5 for what a frame's count holds and where a second asker finds
  a pipeline only; §6 but for its list of the closed key space (the worker's orders, answers, hand-overs
  and panics);
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1's
  `GpuContext::pipelines` field, §7's clause that a torn painter's pipeline library is kept for the
  next painter, and §9's clause that a frame waits for the warm-up worker only;
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) §4 for
  the blitter's pipelines a frame out of memory frees only
- **Related:**
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  §2 and §6 (the closed key space) and §5 (the one seam that creates a pipeline, which holds the table);
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md) §2
  (a table of handles behind a lock is what the threads share);
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (the sample counts a pipeline is built at);
  [gaps](../gaps.md#a-frame-can-still-build-a-pipeline)
- **Sources:** `flutter/flutter@3.50.1 engine/src/flutter/impeller/renderer/backend/vulkan/`
  (`pipeline_library_vk.cc:155-205`, `pipeline_compile_queue_vulkan.cc:67-103`);
  `google/skia@chrome/m149 src/gpu/graphite/PipelineManager.cpp:38-110`;
  `bevyengine/bevy@v0.16.0 crates/bevy_render/src/render_resource/pipeline_cache.rs:520-575`; wgpu 31.0.1

## Context and problem statement

ADR-0456 gives a window's format to a worker, which builds 23 pipelines as one value, the first set, and
hands it over. The format's other 387 or 410 pipelines (ADR-0456 §2) follow in copies of that set. The
first frame waits for the whole first set.

Measured on a UHD 770 under Direct3D 12 with the driver's cache warm (2026-12-24, one process a run):

| What | Time |
|---|---|
| Process start to the context | 293 ms |
| The first set, on eight threads | 334 ms |
| Of it, an opaque rectangle, a rounded one, a circle, a line of text, each alone | 3 to 31 ms |
| Of it, the same under a clip | 74 to 106 ms |
| Of it, a shadow, an image, an elliptical box, a gradient | 211 to 243 ms |
| First draw with a pipeline built before, against the second | under 1.6 ms, against 0.6 ms |

A first frame of rectangles and text waits for shadows, images and gradients it does not draw. A program
that starts on that adapter shows its window a third of a second later than its pipelines allow.

The hand-over has other costs. A frame that needs a pipeline the worker is building right now builds a
second one beside it. The worker is not told, and builds again what a frame built before it. Each new
cache of the set needs a rule for merging two copies, and what a context holds, what is on its way and
what the worker holds are three records that must agree (`owed`, `ordered`, `owes_library`).

Scope: `flui-engine` (`device/`, `pipelines/`, `replay/`, `gpu_context/`, `blit.rs`). How does a frame wait
for the pipelines it draws with and for no other, and how is no pipeline built twice?

Targets, each held by a test:

| Target | Bar | Held by |
|---|---|---|
| Pipelines a frame waits for | those it draws with | `a_frame_waits_for_no_pipeline_it_does_not_draw_with`, `a_first_frame_builds_only_what_it_draws_with` |
| Times a pipeline is created on a device, whoever asks and however many sets, formats and threads | 1 | `a_warm_up_and_its_frames_build_each_pipeline_once`, `threads_that_ask_for_one_pipeline_get_the_one_that_was_built` |
| Frames a pipeline the device refused fails | the one that asked | `a_pipeline_the_device_refused_is_not_kept` |
| `pipeline_builds` of a warmed format's first frame through every cache | 0, as before | `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` |
| Pipelines a registration builds on the thread that registers | 0 (every one of the program, before) | `a_registration_builds_nothing_itself` |
| A frame's lock on the table for a pipeline its painter has drawn with | none | `a_drawn_pipeline_is_found_without_the_table` |

And one no test can hold: a window's first frame of rectangles and text on the UHD 770 with the driver's
cache warm takes under 100 ms from the context, where it waited 334 ms for pipelines alone. A timed run
answers for it: 30 ms (More information).

## Decision drivers

- A frame waits for nothing it does not draw with, and is never drawn with content missing.
- No pipeline is compiled twice on a device: a shader costs up to a quarter of a second on Direct3D 12.
- One owner for what exists: no copy to merge, no record of what is on its way.
- A new pipeline costs its author its constructor and one entry of the list, and no merging rule.
- The frame path stays synchronous, and a warm frame takes no lock for a pipeline (AGENTS.md).
- A context's retirement and a device rebuild wait for the builds under way, never for the list.

## Considered options

1. Keep the first set as one value, and make it smaller or its threads more.
2. Share one set of write-once cells between the worker and the painter.
3. Intern layouts and pipelines at the seam that creates them, in one table a device.
4. Start each pipeline as its draw is recorded, and wait as the pass is encoded.
5. Skip a draw whose pipeline is not ready.

## Decision

Chosen: option 3. Every pipeline is already created at one place (ADR-0456 §5), so the rule "found or
built once" is held there for every cache at once, and the worker needs no way to hand anything over: it
asks for the pipelines first.

### §1. One table a device holds the layouts and the pipelines

```rust
// crates/flui-engine/src/device/pipeline_table.rs
#[derive(Clone, Default)]
pub(crate) struct PipelineTable { /* Arc: shaders, group layouts, pipeline layouts, pipelines */ }
/// Layouts the table made: nothing else can make one. Where the engine compiles the shaders
/// itself (ADR-0519), each also holds what it binds, which wgpu does not tell.
pub(crate) struct GroupLayout { handle: wgpu::BindGroupLayout, /* … */ }
/// A pipeline layout is a name for its groups until a pipeline is created over it.
pub(crate) struct PipelineLayout(Arc<LaidOut>);

// crates/flui-engine/src/device/pipeline_device.rs
impl PipelineDevice<'_> {
    /// The layout of a group of `entries`: one object a device for equal entries.
    pub(crate) fn bind_group_layout(
        self, label: &str, entries: &[wgpu::BindGroupLayoutEntry],
    ) -> GroupLayout;
    /// The layout of a pipeline over `groups`: one object a device for equal groups. `None` is a
    /// group the pipeline does not bind.
    pub(crate) fn pipeline_layout(
        self, label: &str, groups: &[Option<&GroupLayout>],
    ) -> PipelineLayout;
    /// The shader of `text`, compiled with the first pipeline created from it.
    pub(crate) fn shader(self, label: &str, text: ShaderText) -> Shader;
    /// The pipeline `descriptor` describes over `layout`: the one the device has, or a new one.
    pub(crate) fn render_pipeline(
        self, layout: &PipelineLayout, descriptor: &PipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline;
}
```

- The table lives in `DeviceDomain` and holds the engine's shaders (`Shaders`) too, so a device's pipelines go
  with the device.
- A pipeline is described by a `PipelineDescriptor`, `wgpu`'s with a `Shader` in place of a module. Its key is that
  description without the labels: the handles of its layout and its shaders, the entry points, the constants (a float
  by its bits), the vertex buffers, and the primitive, depth, multisample and target states. A handle in the key can be
  equal only where the object is the same one, so shaders are interned first, by their text, and layouts by their
  entries.
- wgpu's pipeline layout is made with the first pipeline over it, by the thread that builds that one. Asked for, a
  layout is a name for its groups. Intel's Direct3D 12 driver takes 160 to 250 ms for each it has never seen, and a set
  asks for ten as it is made (§2): made there, eight or nine stood one after another on one thread before the
  frame's first pipeline.
- An entry is a place (`BuiltOnce`): empty, being built, or holding the pipeline. The first asker marks it,
  builds on its own thread with no lock held, and leaves it filled. Another that asks meanwhile waits on the
  place's condition variable for that build and for no other. Where the build unwinds, or the device
  refuses it (Failure paths), the place is empty again and one of those that waited builds it. The table's
  lock is held for a lookup alone.
- `wgpu::Device::create_bind_group_layout` and `create_pipeline_layout` join `create_render_pipeline` and
  `create_shader_module` in `clippy.toml`'s `disallowed-methods`: a layout made beside the table would
  make two pipelines out of one, and `render_pipeline` does not take one.
- A pipeline stays until its device goes, as ADR-0456's sets kept it, a frame out of memory and a critical
  trim included. The two presentation pipelines stay with the rest, where a critical trim let them go and
  the next frame built them again. An application's program goes as §5 says.

### §2. A set starts with its layouts and fills as it is asked

`PipelineSet::new` builds no pipeline. Every family is found by a small typed key: `RunPipeline` (what an
ordered pass draws with, at a sample count and a stroke depth), `EarlyZPipeline`, a gradient's kind and
blend, a filter's `FilterKind`, and a shape's `ShapeGeometry` (vertices of its own, a mesh kept on the GPU,
tiles) and `PipelineKey`. The set keeps a handle of each pipeline it was asked for, so a frame asks the
table once a pipeline and a painter, and a warm frame takes no lock. There is no first set and no method
that merges two sets. A painter that unwound takes its set with it: the next one finds the pipelines in the
table.

### §3. A frame builds what is missing and counts it

`RasterCounters::pipeline_builds` counts the pipelines that were not ready when a frame asked for them,
whether the frame built each or waited for the thread that was building it. Both delay the frame by that
pipeline, and the count of ADR-0456 §5 left the second out. It says the same on every machine only once
the format is warm; before that it depends on how far the worker got.

### §4. The worker is a queue and the threads that empty it

```rust
// crates/flui-engine/src/gpu_context/pipeline_warmup.rs
pub(crate) enum Order {
    /// What the frames of a window draw into its working format with.
    Frames(wgpu::TextureFormat),
    /// What puts a finished frame on a surface of this format.
    Presentation(wgpu::TextureFormat),
    /// What draws the debug overlays on a surface of this format.
    Overlays(wgpu::TextureFormat),
    /// What the programs of this version of the context's list are drawn with into this format.
    Programs(wgpu::TextureFormat, u64),
}

pub(crate) struct PipelineWarmup { /* the queue, shared with its threads */ }

impl PipelineWarmup {
    /// Queues what each of `orders` names; nothing for one that was queued before.
    pub(crate) fn order(&mut self, orders: impl IntoIterator<Item = Order>);
    /// Lets go of what is still queued for a format none of `formats` names.
    pub(crate) fn keep_formats(&mut self, formats: &[wgpu::TextureFormat]);
    /// Builds on the calling thread for about `budget`; whether anything is left.
    pub(crate) fn step(&mut self, budget: Duration) -> bool;
}
```

- **An entry is one pipeline, or the few of one route** (`DeferredPipeline`). A thread that takes an entry
  asks a `PipelineSet` of its own of that format for it, through the method a frame calls: the table then
  has it. That set goes when the thread ends.
- **Three lists.** The programs an application registered go first: it named them as what its frames draw.
  The likely list (`DeferredPipeline::LIKELY`) holds what a plain first frame draws with, the cheap ones
  first: one of the two pipelines every window frame ends with, then rectangles, rounded boxes, text and
  circles without a clip, the same under a clip, the tiles of a path's fill, and images, shadows, gradients
  and arcs. The last list holds the rest of the key space in ADR-0456 §6's order. Every format's likely list
  goes before any format's rest. The order is a judgement, which costs only time: a frame that needs an
  entry out of turn builds it.
- **An adapter that is the processor** (`wgpu::DeviceType::Cpu`: lavapipe, WARP) **is warmed with the programs and the
  likely list alone** (`WarmUpExtent`), and a frame builds the others it draws with. There the warm-up compiles on the
  cores that rasterise the frames, and keeps the code in the process: on lavapipe (4 cores, 2026-12-28) a test that
  builds one format's key space takes 14 s and 1.36 GB, and one that builds the likely list on two devices 0.5 s and
  0.22 GB. A device on hardware gets the whole key space: no run has shown there what it costs a frame or the memory.
- **Threads live while there is work.** An order starts as many as the entries left and the machine allow:
  every core but one, up to eight, for the first two lists, and a quarter of the cores, up to four, for the
  rest; one on OpenGL, whose context is current on one thread at a time. A thread that builds an entry of
  the rest, or saves, is not one of those the first two lists get. A thread that finds nothing to do
  ends, and the last to end says so in the log. An entry waits while another compiles its shaders: on
  Direct3D 12 two that ask at the same time compile a shader twice where nothing is kept, and with
  bytecode kept one thread would stand and wait for the other (ADR-0519).
- **The threads run at the default priority.** A frame that needs a pipeline waits for the thread that is building it,
  and on a loaded machine one of a lower priority would keep the frame waiting.
- **A window's formats are ordered at its attach**, on a restored surface, on a change of its colour and
  for each slot of a rebuilt device, and every window frame orders the formats it draws in, which costs a
  few comparisons where they were ordered. An offscreen slot orders the registered programs and what draws
  its debug overlays, and a headless renderer names its format as it is made for the programs' sake: a test
  or a capture draws a few frames and builds what else they use. On a lost device, and while its
  replacement is installed, nothing is ordered.
- **A format no slot draws any more leaves the queue** at the detach or the colour change that let it go,
  and is ordered anew if a slot takes it up again.
- **What is kept between runs is saved** (the driver's pipeline cache on Vulkan, bytecode on Direct3D 12:
  ADR-0519 §4) when the likely list ends, after each 64 pipelines, and when nothing is left; one save at a time,
  by a thread of the warm-up. The first order that names a pipeline makes the warm-up, with what the context
  keeps by then, so it may be loaded after a program is registered and before the first slot attaches.

### §5. An application's program is found in one list, with its pipelines

```rust
// crates/flui-engine/src/pipelines/registered.rs
/// The programs a context registered, and what a device has built of them.
#[derive(Clone, Default)]
pub(crate) struct ProgramTable { /* Arc: the list, its pipelines, a version */ }
```

- The context, its painter's sets and the warm-up's threads hold one `ProgramTable`, so a registration
  reaches all of them at once and no set takes a list of its own. A pipeline in it is found by the target's
  format and the program's key (id, blend mode, geometry, use), and a program's module by its id. An entry
  exists only for a key the list asks for. A program nobody registered is compiled beside the table and
  kept by the painter's bounded cache, as before.
- Registering checks the program as ADR-0456 §1 says, puts it in the list (`ProgramTable::register`), offers
  the table the pipelines of it the painter's bounded cache holds (`offer`), and queues the rest ahead of
  everything else, for every format a slot of the context draws in. It builds nothing and waits for
  nothing: a frame that draws the program right after waits for the build under way or builds it, and
  counts it. ADR-0456's target that such a draw counts nothing holds once the queue is empty.
- Unregistering, or registering again with fewer draws, drops the entries whose key the list no longer
  holds and moves the version. A set compares the version, an atomic load, before it uses a handle it keeps
  of a registered program, and drops those whose key has gone. A build under way for such a key finds no
  entry and is dropped.
- The list outlives a memory trim, a painter and a device. A rebuilt device starts with the same list and
  no pipelines, and its first orders queue them.

### §6. Without a thread, the context empties the same queue

`GpuContext::step_warmup(budget)` keeps ADR-0456 §4's contract. Where no thread can be started (wasm32, or
the system refused every one), it takes entries of the same queue on the calling thread until the budget
has passed, one that builds anything at least, and answers whether anything is left. The painter's sets
are not walked, and an empty queue answers without an allocation.

### Failure paths

- *The device refuses a pipeline, a layout or a module* (no memory, a validation error, a driver's compiler
  that gives up). wgpu does not unwind: it answers an invalid object and reports the error to the device's
  handler, on the thread that asked. The table compares how many errors that handler heard on this thread
  before the create and after it (`frame_errors::raised_on_this_thread`), so it knows without a scope of its
  own. The caller gets the invalid object, the error goes to that thread's frame as before (`FrameErrors`),
  or to the log where no frame is open, and the table keeps nothing: whoever waited builds it for itself
  and has a refusal of its own. The key goes too, since each try to make a refused layout or module leaves
  another handle for the next keys to name; a pipeline layout has a key before it is made, and loses it as the first
  pipeline over it finds it refused. The frame's painter goes with it, and the presentation blitter,
  and on a warm-up's thread the sets it asked, so nothing keeps a handle of the invalid object.
- *A browser answers late.* There the errors of a frame are read from scopes after it (ADR-0460 §1), so a
  refused object may be in the table by then. Such a fault lets the warm-up go, empties the table and the
  programs' built pipelines, and orders anew what the slots drew in. There is one thread to agree with.
  What `step_warmup` builds there is under no scope: a refusal is logged, and the first frame that draws
  with the refused pipeline fails and starts the table anew.
- *A build panics* (a `tracing` subscriber, a caller's error handler). On a warm-up's thread the panic is
  logged and discarded and the thread takes the next entry; a frame that waited builds the pipeline
  itself, and a panic there is that frame's own (ADR-0305 §7). On a frame's thread it unwinds the frame,
  and the next frame asks again.
- *A subscriber runs while others wait.* The seam's own event is sent after the entry is let go. What wgpu,
  the driver and the device's error handler log inside a create runs before it ends, with no lock held: a
  subscriber that waits there for the raster thread waits for ever where that thread waits for the
  pipeline, as it did where a frame waited for the first set.
- *The context retires or the device is rebuilt.* `PipelineWarmup`'s `Drop` empties the queue and joins
  its threads, each at the end of the entry it is building. The join precedes the request for a new
  device, as ADR-0456 §6 has it and for its reason. A driver that hangs inside a create holds the join.
- *A driver hangs in a build a frame waits for.* The frame hangs with it, as it would have in its own.
- *The owner waits for a raster thread that waits for a build* (ADR-0305 §9). The seam beats after every
  wait that ends, as after every build, so the thread shows a sign of life a pipeline; and the join of a
  drop lives by the beats of the warm-up's threads.
- *The device is lost.* The threads take no further entry and save nothing: what is queued goes with the
  warm-up as the next device is asked for.
- *The system refuses a thread.* The threads that did start take the work; with none, §6.
- *The storage panics on a save.* The save is lost, and the warm-up goes on.

### Consequences

- Good, because a first frame waits for the longest pipeline it draws with, and a cheap frame no longer
  waits for a gradient.
- Good, because a second window, a second format, a rebuilt painter, the presentation blit, the
  downsamplers and the 3D scene all find what any of them built.
- Good, because three records of what is on its way, seven merging rules and the copies of sets go.
- Good, because a test or a capture builds the two or three pipelines it draws with and not 23.
- Good, because a pipeline the device refused ends with the frame it failed; a set kept it before.
- Bad, because a key of about 300 bytes is built and hashed for each pipeline a painter first asks for:
  microseconds, once a pipeline and a painter.
- Bad, because a frame that needs several pipelines nobody has started builds them one after another on
  its thread (option 4 would build them side by side).
- Bad, because pipelines never drawn stay in the driver's memory as before, now under one owner that a
  bound can be given to; what they weigh is not measured ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).
- Bad, because on OpenGL a first frame now meets the warm-up's thread at the context's lock, which wgpu gives
  up on after one to six seconds, where it used to wait for the first set beside it. Later frames met it
  before; one build at a time holds that lock.
- Neutral, because two contexts of one process share nothing, as before.

### Confirmation

- The compiler: only the table makes a `GroupLayout` or a `PipelineLayout`, and a pipeline is created over
  those alone, so a layout from beside the table, the generated filter bindings' included, does not
  compile. The key's constructor destructures the descriptor and `wgpu`'s types in it, so a field a later
  `wgpu` adds to one does not compile until the key holds it.
- clippy: `create_render_pipeline` and `create_shader_module` under `disallowed-methods`, as before, and
  `create_bind_group_layout` and `create_pipeline_layout` beside them.
- The tests the targets name, with a hold a test puts on one pipeline at the seam in place of timing, and
  `each_state_of_a_pipeline_is_part_of_its_key` (two descriptors that differ in one field are two
  pipelines), `equal_layouts_are_one_object_until_the_table_is_emptied`,
  `a_build_that_panics_is_built_by_the_next_that_asks`, `a_wait_for_another_threads_build_is_a_beat`,
  `an_entry_waits_for_the_build_that_compiles_its_shaders`, `what_presents_a_frame_is_built_first`,
  `an_urgent_order_waits_for_no_busy_thread`, `a_program_is_queued_once_however_often_the_list_changes`,
  `a_panic_in_a_build_costs_that_entry_alone`, `a_refusal_costs_the_sets_that_may_hold_it`,
  `a_refused_object_leaves_no_key_behind`, `a_format_no_slot_draws_leaves_the_queue`,
  `a_software_adapter_is_warmed_with_the_likely_alone`,
  `a_processors_warm_up_builds_the_likely_pipelines_alone`,
  `a_dropped_warm_up_builds_nothing_more`, `a_lost_device_is_ordered_no_pipelines`,
  `a_lost_device_ends_the_threads_with_the_queue_as_it_is`,
  `a_cache_loaded_after_a_registration_is_the_warm_ups`,
  `a_slot_that_turns_its_overlays_on_is_ordered_their_pipeline`,
  `a_registered_program_has_a_pipeline_a_format`, `an_unregistered_programs_pipeline_leaves_the_table`,
  `a_presentation_pipeline_the_device_refused_does_not_outlive_its_frame`,
  `a_fault_a_browser_reports_late_has_every_pipeline_built_anew`.
- §6: `step_warmup_builds_the_queue_in_bounded_slices`, whose system refuses every thread, and
  `step_warmup_after_completion_allocates_nothing_and_wakes_on_new_work`.
- The key space (ADR-0456 §2) from both sides: `building_every_deferred_pipeline_leaves_none_to_build` finds
  each entry of the list once. `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` and
  `a_one_source_devices_key_space_is_every_pipeline_its_frames_ask_for` draw scenes that ask for no pipeline
  the warm-up did not build, and list those it built that no scene asks for: the shapes only a pass
  short of a four-sample target or a mesh drawn on two frames in a row draws, two formats of a mip level and
  the clear of a partial frame's part. `the_adapter_draws_through_every_cache_with_what_the_threads_built`
  builds the key space on the adapter's driver, and `a_release_build_makes_every_pipeline_on_direct3d_12`
  on Direct3D 12's compiler as a release build asks it.

## Pros and cons of the options

### 1. Keep the first set as one value

- Good, because a set stays plain handles, with no lookup at all.
- Bad, because the wait stays the longest of the set, 243 ms by itself, whatever the threads, and a smaller
  set only moves what a frame of images waits for to the frame's own thread.

### 2. One set of write-once cells, shared

The painter and the worker hold one `Arc<PipelineSet>` whose caches are arrays of `OnceLock`.

- Good, because a frame reads a cell by index, with no key to build.
- Good, because layouts need no interning: there is one set.
- Bad, because each cache holds the rule for itself (today seven, the blit and the downsamplers beside
  them), where the seam holds it once, and the next cache has to remember it.
- Bad, because two formats still build twice what does not depend on the format.
- Bad, because an application's programs are no fixed array, and need a map under a lock beside it.

### 3. Interned at the seam

Impeller's `PipelineLibraryVK::GetPipeline` finds a future by the descriptor under a lock, and a frame that
needs one still queued takes the job and does it itself (`PerformJobEagerly`). Bevy interns its pipeline
layouts by the ids of their groups for the same reason §1 does.

- Good, because the rule holds for every cache, present and to come, and a cache need not know there is a
  worker.
- Good, because what else a pipeline may be made from (kept bytecode, a cache on disk) has one place to go.
- Bad, because every layout has to come from the seam, some fifty sites, or the key would miss silently;
  types of the table's own (`GroupLayout`, `PipelineLayout`) are what hold it.
- Bad, because Impeller's queue has no order (its jobs are a hash map's), which §4 has to add.

### 4. Start at recording, wait at encoding

Graphite makes a task for a pipeline as a draw is recorded (`PipelineManager::createHandle`), its threads
compile while the recording goes on, and the frame waits where the pass is encoded (`resolveHandle`).

- Good, because a frame that needs six cold pipelines waits for the longest and not for their sum.
- Bad, because which pipeline a draw takes is known in FLUI only when its run is closed and its pass is
  chosen (early-Z or ordered, the sample count, the clip's form), which is the replay, moments before the
  pass is encoded: a walk of the frame ahead of its encoding would have to repeat those choices.
- Neutral, because a window's likely list is started at its attach, so its first frame seldom finds two
  that nobody has started.

Not chosen, and open on top of option 3: a walk that asks the table for a frame's pipelines ahead of its
passes. It is worth its walk when a timed first frame shows two or more builds of its own.

### 5. Skip the draw

- Bad, because a window would show a frame without its shadow or its picture and then change: ADR-0456
  option 6.

## More information

- The measurement: Windows 11, UHD 770 and RTX 3070 Ti, Direct3D 12, `flui-engine` at opt-level 3, a
  capture of 96 by 96 pixels in one process after a pause of 300 ms and of 3 s, 16 runs. On the RTX the
  first capture after 300 ms takes 42 to 48 ms, on the UHD 49 to 428 ms, by how far the first set is.
  Neither adapter compiles again at the first draw with a pipeline; Mesa's software driver does, 40 to
  160 ms a pipeline, and nothing here removes that.
- The result on the same machine and day: the first frame of a cold process, 1280 by 720 pixels, medians of
  7 runs with the driver's cache warm. "Before" is main at `953bd8d82`. "Plain" is 12 rounded rows with text, "rich"
  adds a gradient, a rounded clip and a circle. The pause between the context and the frame stands for the
  application's first build. The third frame of a run takes what it took, 1.2 to 4.3 ms.

  | Adapter, scene, pause | Before | A window | An offscreen capture |
  |---|---|---|---|
  | UHD 770, plain, none | 453 ms | 30 ms | 50 ms |
  | UHD 770, plain, 100 ms | 756 ms | 11 ms | 57 ms |
  | UHD 770, rich, none | 850 ms | 243 ms | 290 ms |
  | RTX 3070 Ti, plain, none | 498 ms | 40 ms | 48 ms |
  | RTX 3070 Ti, plain, 100 ms | 382 ms | 9 ms | 54 ms |
  | RTX 3070 Ti, rich, none | 479 ms | 246 ms | 306 ms |

- A program never run on the machine, whose pipelines the driver compiles too: 2.34 to 2.65 s before and
  1.89 to 1.98 s now on the UHD, 0.55 to 0.56 s and 0.11 to 0.15 s on the RTX. On the UHD about 1.5 s of
  it pass with no pipeline under way, before the first one of a painter's set; what the driver does then
  is not known.
- Revisit §4's two lists when a run of an application has recorded what its first seconds draw, and
  option 4 as said there.
