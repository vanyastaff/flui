# ADR-0456: A context builds its pipelines off the frame: one seam counts them, a worker builds each format's key space, a second blend source folds seven modes, registered programs stay, and the Web steps between frames

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-16
- **Superseded-by:**
  - [ADR-0467](ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md)
    for §1's `ProgramDraws` fields and per-program twelve-pipeline cap only: `ProgramDraws` and
    `ProgramPipelineKey` gain the program's uses (`Paint`, `Filter`, `Mask`).
  - [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
    for §1's `ProgramDraws` mesh form and §6's deferred list and pipeline count only:
    `ProgramDraws` gains single-coverage stroked mesh draws, and `PipelineSet::deferred` warms the
    closed built-in `Depth16Unorm` `StrokeDepth::Present` variants.
- **Supersedes:** [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md)
  in full: its creation seam is §5 here, its worker §6, and its first set, wasm32 clause and
  program rule are replaced by §1, §3 and §4;
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1's
  warm-up, cache-save and rebuild-cache clauses only (which pipelines the worker builds, who
  builds a second format and the keyed variants, where a worker's panic lands, what a device
  rebuild orders, when the pipeline cache is saved, and whether a device rebuild starts a cold
  cache or reseeds from the retained verified payload), where ADR-0420 superseded the warm-up and
  cache-save clauses before
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the context, its painter and its pipeline cache, which stand);
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (what may cross to the worker); [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (a worker's panic);
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (four samples on a pass that draws a tessellated edge, `Samples::{One, Four}`, and the families
  built at each);
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) (the executor's turn and the memory trim),
  [gaps](../gaps.md#a-frame-can-still-build-a-pipeline)
- **Revised:** 2026-12-20: states the whole rule ADR-0420 and this record held between them,
  bounds and keys the registered programs by the pipelines their draws ask for, exposes
  registration through the raster executor and `flui-app`, reseeds `PipelineStore` on device
  rebuild, saves once on `step_warmup` completion with zero post-completion allocations, and warms
  the `Rgba16Float` mipmap downsampler.
  2026-12-23: an image is drawn by one of two shaders (ADR-0501), so the counts change, the first set
  holds the sampled one, and the walked `SrcOver` composites head the deferred list.
  2026-12-23: the worker builds with several threads and stops between two builds (§5, §6, option 3,
  Consequences), and option 11 is weighed.
- **Revised:** 2026-12-24: the counts hold the pipeline of a text in a gradient (ADR-0509 §5).
- **Sources:** `crates/flui-engine/src/pipelines.rs`,
  `crates/flui-engine/src/replay/pipeline_deferred.rs`,
  `crates/flui-engine/src/replay/pipeline_warmup.rs`,
  `crates/flui-engine/src/pipelines/variants.rs`,
  `crates/flui-engine/src/pipelines/registered.rs`,
  `crates/flui-engine/src/gpu_context/warmup.rs`,
  `crates/flui-engine/src/shaders/include/fragment_folded_modes.wgsl`,
  `wgpu-types` 31.0.1 (`Features::DUAL_SOURCE_BLENDING`, `BlendFactor::Src1`);
  `flutter/flutter@3.50.1 engine/src/flutter/impeller/entity/contents/content_context.cc` and
  [Impeller](https://docs.flutter.dev/perf/impeller);
  `godotengine/godot-docs@db50fcf144b7ab3fc3382f93e0351f46caed3c2c tutorials/performance/pipeline_compilations.rst`
  (the 4.4 manual); `bevyengine/bevy@v0.16.0 crates/bevy_render/src/` (`render_resource/pipeline_cache.rs`,
  `render_phase/mod.rs`); `google/skia@5db0949ba318d248ebc3d33c73ad1251bf95c243` (`include/gpu/graphite/`
  `PrecompileContext.h` and `precompile/Precompile.h`, `src/gpu/BlendFormula.cpp`) and
  [Introducing Skia Graphite](https://blog.google/chromium/introducing-skia-graphite-chromes/);
  Epic Games, "PSO Precaching for Unreal Engine"
  (<https://dev.epicgames.com/documentation/en-us/unreal-engine/pso-precaching-for-unreal-engine>,
  read 2026-12-08). Each is cited inline.

## Context and problem statement

A render pipeline costs the driver milliseconds to compile: 4 to 23 ms each on lavapipe and about
100 ms for one that samples through the image filter (More information), more on a mobile driver
with a cold cache. A frame has 8.3 ms at 120 Hz, so one pipeline built by a frame is a dropped
frame.

`flui-engine` builds a `PipelineSet` per target format. ADR-0305 §1 moved the set a first frame
draws with (then 37 pipelines) to a worker thread. Everything else a frame could ask a set for was
built by the frame that first drew with it, and four of these builds were in no counter:

| Built on first use, before a worker built the key space | Pipelines | Counted in `RasterCounters::pipeline_builds` |
|---|---|---|
| Tessellated shape, texture composite and filtered image composite, each under 13 blend modes | 39 | yes |
| Three gradients under the 12 modes a gradient is drawn in directly | 36 | yes |
| Image shader over a quad and over a mesh, under the modes it is drawn in directly | 14 | yes, but not the three its cache is made with |
| Source and coverage isolation (shape, image, filtered image, three gradients) and their composite | 7 | yes |
| Clip mask membership (rectangles, curves, paths) | 3 | no |
| 3D scene (shadow, PBR, cards, their MSAA and order-independent forms) | 12 | no |
| A second target format's whole set | 33 | no |
| A painter's mipmap downsampler, outside the driver's cache | 1 | no |

The key space is closed: a set's pipelines are named by a small enum of kinds times the
fixed-function blend modes, at the sample counts ADR-0454 §1 builds. Its one open part is an
application's `FragmentProgram`s.

Scope: `flui-engine` (`pipelines/`, `gpu_context.rs`, `gpu_context/`, each pipeline site),
`clippy.toml`. How does a frame of a window come to build no pipeline, how does a build a frame
does make stay visible, how small can the first set and the key space be, how does an application
build its own programs ahead so that they outlive a trim and a device loss, and how are pipelines
warmed where no worker thread exists?

Targets, each held by a test:

| Target | Bar | Held by |
|---|---|---|
| Pipelines a format's first frame waits for | 23 (36 before §3); the first capture of bench `first_frame` drops (More information) | `FIRST_SET_PIPELINES`, `building_every_deferred_pipeline_leaves_none_to_build`, `a_frame_that_builds_its_own_library_reports_every_pipeline_of_it` |
| Pipelines for the 14 Porter-Duff modes of the shape and of each gradient kind, per sample count, on a device with `DUAL_SOURCE_BLENDING` | 8 (14 before §2) | `a_two_source_device_draws_fourteen_modes_with_eight_pipelines` |
| A folded mode against the coverage-correct definition at coverage 0, the fringe's and 1, for the shape and each gradient kind | within the oracle's tolerance, on the folding device and on one without the feature | `coverage_blend_reads_back_as_specified` (its folded case), `gradients_read_back_as_specified` |
| `pipeline_builds` of a window format's first frame through every cache once warmed, a registered program included | 0 | `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` |
| `pipeline_builds` of a registered program's draw after `MemoryPressureLevel::Critical` and after a device rebuild, with a worker or without | 0 | `registered_fragment_program_survives_trim_and_device_rebuild`, `a_set_made_without_a_worker_keeps_a_registered_program_through_a_trim` |
| Registered pipelines a program keeps after it is registered again with fewer draws, through a trim | the new draws' only | `a_narrower_registration_lets_go_of_what_it_no_longer_draws` |
| Programs a context keeps registered | at most `MAX_REGISTERED_PROGRAMS` (32); the next is refused with `Error::RegisteredProgramLimit` | `a_registration_past_the_bound_is_refused_and_an_unregistration_waits_for_nothing` |
| A context with no worker drains its sets' lists in bounded calls, and then builds nothing on a frame | more than one call at a zero budget; 0 builds after | `step_warmup_drains_deferred_list_in_bounded_slices` |

## Decision drivers

- A frame of a window builds no pipeline once its format is warmed: `pipeline_builds == 0` for any
  2D, clip, filter, 3D or registered-program content.
- The first frame waits for no more than what a plain frame draws with; the rest of the key
  space delays it by nothing.
- A smaller key space beats a faster build: a pipeline that does not exist costs no compile, no
  driver memory and no cache entry on any backend (Skia Graphite's precompile model,
  `PrecompileContext.h`).
- A build a frame does make is counted wherever it is made; a new site cannot leave the count or
  the driver's cache out (AGENTS.md, "Rules are types").
- The frame path stays synchronous and never waits for what the worker is building; a value
  crosses to a worker as ADR-0323 §2 allows.
- What a context lacks has one owner: the context decides each order from what it holds, at the
  one place every frame passes, and no path that gives a slot a surface has to remember to order
  (AGENTS.md, "Recurring defects": state spread over several records, a rule held by one caller).
- A context's retirement and a device rebuild wait for the work under way, never for the list.
- An application captures and ships nothing for its built-in pipelines to be ready, and names no
  `wgpu` type for its own programs: a program, its blend modes and its geometry.
- What an application registers is bounded, and released when it no longer asks for it.
- A frame is never drawn with content missing because a pipeline was not ready.
- A test or a capture that draws a few frames does not pay for a window's whole key space.
- A device without `DUAL_SOURCE_BLENDING` (WebGL2, part of GLES) keeps a pipeline per mode and
  draws exactly as before.

## Considered options

1. Keep building on first use, and count every site.
2. Build the whole key space before the first frame.
3. Build the first set, then the rest of the key space, on a worker; the frames take what is
   ready and build what is not.
4. Build what an application is known to draw: the keys an earlier run recorded, or the paints it
   declares.
5. Draw with a stand-in pipeline until the specialised one is built.
6. Skip a draw whose pipeline is not ready.
7. Fold blend modes into fewer pipelines with a second blend source.
8. Compile into the driver's cache and let the pipeline objects go.
9. Compile offline, as Impeller does.
10. Let the first frame wait per pipeline, for exactly the ones it draws with.
11. Keep the compiler's output on disk, where wgpu keeps none.

## Decision

Chosen: option 3, with option 1's count (§5), option 7 (§2), the declared form of option 4 for an
application's programs (§1), a first set cut to what a plain frame draws (§3), and the same lists
built between frames where no thread exists (§4). Together they meet the first, second and tenth
drivers: the first frame waits for 23 pipelines, the other 387 (two blend sources) or 410 (one
blend source) of a format on a device that isolates and filters (including ADR-0466's instanced
resident-path shape variants, ADR-0481's `StrokeDepth::Present` twins and ADR-0512's tiles of a fill) are built while the
application builds and shows its first frames, and a draw that outruns the worker is still drawn,
by a build the frame makes and reports. Option 10
stays open for the 23 ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).

### §1. An application registers its programs with the context

```rust
pub struct ProgramDraws { /* program, blend modes, quad, mesh, stroked_mesh */ }

impl ProgramDraws {
    pub fn new(program: FragmentProgram) -> Self; // SrcOver over a quad
    pub fn blend_modes(self, modes: impl IntoIterator<Item = BlendMode>) -> Self;
    pub fn quad(self, quad: bool) -> Self;
    pub fn mesh(self, mesh: bool) -> Self;
    pub fn stroked_mesh(self, stroked: bool) -> Self;
}

pub const MAX_REGISTERED_PROGRAMS: usize = 32;

impl GpuContext {
    pub fn register_fragment_program(&mut self, draws: ProgramDraws) -> Result<()>;
    pub fn unregister_fragment_program(&mut self, program: &FragmentProgram);
}
```

- Registration checks the program with `naga` and the device's binding limits, and a context
  keeps at most `MAX_REGISTERED_PROGRAMS` programs; it registers nothing when one of them refuses
  (`Error::InvalidFragmentShader`, `Error::RegisteredProgramLimit`). Draws of a program
  registered before take its place. A mode the frame draws through an isolated layer (an
  advanced mode, or one whose coverage does not fold into its alpha) asks for the `SrcOver`
  pipeline, the one that draw uses (`shader_fill_draw_mode`, which the frame path calls too).
- The context keeps the list (`registered::Programs`) through a trim and a device rebuild. Each
  set holds the list and, from it, the keys of the pipelines the draws ask for
  (`FragmentProgramPipelines::keep_registered`). A pipeline of one of those keys is kept with the
  registration, apart from the bounded cache a frame fills, whoever builds it first: the
  registration, the worker or a frame. Neither that cache's bound nor
  `MemoryPressureLevel::Critical` lets one go; a registration that no longer asks for its key
  does, whether the program was unregistered or registered again with fewer draws. The bound on
  programs bounds what is kept: a program's draws ask for at most twelve pipelines (the six
  modes a program is drawn under directly, under two geometries) in each format a context draws
  to.
- At registration the context takes every library and set the worker owes, then builds the
  pipelines into each set it holds. A panic of the worker found while it waits is logged and
  discarded, as a frame that waited for nothing discards it (§6): the registration answers as if
  the worker had ended, and the frames build what it had not reached. Every later order carries
  the list, and the worker takes the order's list before the set it absorbs, then builds the
  list's pipelines into the set before it answers, so the library a rebuilt device's first frame
  waits for holds them and none the frame thread built is built again. A set built after
  registration lists them at the head of its deferred list (`DeferredPipeline::Programs`). Where
  no worker serves the context, the frame that first draws a program's pipeline builds it,
  counted, and keeps it with the registration.
- An unregistration waits for nothing: it gives the shorter list to the worker's next orders and
  to the sets the context holds, which let the program's pipelines go; a set the worker hands
  over later takes the list as the context adopts it.
- `HeadlessRenderer::register_fragment_program` and `unregister_fragment_program` forward to the
  context. `RasterBackend` and `RasterCommand::{RegisterFragmentProgram, UnregisterFragmentProgram}`
  carry registrations across the executor seam; `AppConfig::fragment_program` pre-registers
  programs at startup on every target (desktop, mobile, web and headless), and
  `AppHandle::register_fragment_program` and `unregister_fragment_program` update the bounded
  desired set while running on desktop, flushing on idle owner wakes, before memory trims and ahead
  of frame submission.

### §2. A second blend source folds seven modes into one pipeline

On a device with `wgpu::Features::DUAL_SOURCE_BLENDING`, the shape and the three gradient kinds
draw `Clear`, `Src`, `Dst`, `DstIn`, `DstOut`, `Plus` and `Modulate` (`FOLDED_MODES`) through one
pipeline per sample count (`BlendKey::Folded`). Its blend state is `src = One`, `dst = Src1`,
`Add` for colour and alpha (`folded_blend_state`). For the draw's mode the fragment stage
computes the source term `S` and the destination weight `W` at full coverage, and with coverage
`c` hands the blender:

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
fourteen. The draw's mode reaches the stage as its `blend_mode_number` (`folded_mode_number`): a
shape's in the high bits of its batch's clip uniform (`ClipSlot::for_key`), a gradient's in
bits 8 to 12 of its instance flags (`folded_mode_flags`, above the tile mode and colour space of
`pack_gradient_flags`), which a batch of mixed folded modes shares one pipeline with. `Plus` under
partial coverage keeps the portable compositor on every device (`needs_portable`): no blend factor
undoes its clamp.

The texture composite, the filtered image composite and the image shader keep a pipeline per
mode: their shaders have no second-source assembly. A device without the feature keeps a
pipeline per mode and its isolated path for the modes whose coverage does not fold.

### §3. The first set holds what a plain frame draws

`PipelineSet::new` builds 23 pipelines on a device that isolates, filters and blends from two
sources. The filter and advanced blend pipelines (`filters::PassSet`) and the filtered image's
`SrcOver` composite are left to the head of the deferred list, after the registered programs, the
four-sample twins, the background clear and the clip masks, and before the path shadow. Each
entry of that head (`DeferredPipeline::hands_over_at_once`) crosses back to the context as soon as
it is built; the rest of the list crosses every 16 pipelines (`HAND_OVER_EVERY`). A frame that
draws a filter before the worker reaches it builds the filter pipelines itself
(`PipelineSet::ensure_filters`), counted. The worker is not told of a pipeline a frame built.

### §4. Without a worker, the context builds its lists between frames

```rust
impl GpuContext {
    pub fn step_warmup(&mut self, budget: web_time::Duration) -> bool;
}
```

Where no worker serves the context (wasm32, which has no thread, or a worker the OS refused or
that ended, whether or not a frame has found that yet: `PipelineWarmup::serves` reads the worker
thread), each call warms the mipmap downsamplers of straight and of `Rgba16Float` texels (the second
when the adapter renders and filters `Rgba16Float`) and walks the deferred lists of the uncompleted
sets the context holds, building entries until `budget` has passed, at least one that builds anything, and answers
whether it stopped before the end of the lists. Each `PipelineSet` marks itself complete once its
deferred list finishes and clears that flag only when `adopt_programs` introduces a registered
pipeline key the set does not yet hold; once every held set and those downsamplers are
complete, `step_warmup` returns `false` in `O(1)` with zero heap allocations. On native targets
where no worker serves the context, `step_warmup` saves `PipelineStore` once when deferred warm-up
transitions to complete (including when a previously drawn unregistered program is promoted into
the registered set). On wasm32 the executor's `end_turn` calls it with 2 ms after each turn that
drew, and `warm_slot` creates a window's two presentation pipelines at its attach, on the only
thread. A context a worker serves builds nothing here and answers `false`.

### §5. One seam creates a pipeline and counts it, and compiles its shader once a device

```rust
// crates/flui-engine/src/device/pipeline_device.rs
#[derive(Clone, Default)]
pub(crate) struct PipelineSource { /* cache: Option<wgpu::PipelineCache>, modules: ShaderModules */ }

impl PipelineSource {
    /// Built ahead of the frame that draws with the pipeline.
    pub(crate) fn ahead<'a>(&'a self, device: &'a wgpu::Device) -> PipelineDevice<'a>;
    /// Built because a frame under way needs the pipeline now; each build adds one to `demanded`.
    pub(crate) fn on_frame<'a>(
        &'a self,
        device: &'a wgpu::Device,
        demanded: &'a BuildCount,
    ) -> PipelineDevice<'a>;
}

pub(crate) struct PipelineDevice<'a> { /* device, source, demanded: Option<&'a BuildCount> */ }

impl PipelineDevice<'_> {
    /// The module of one of the engine's own shaders.
    pub(crate) fn shader_module(
        self,
        label: &str,
        wgsl: impl Into<Cow<'static, str>>,
    ) -> wgpu::ShaderModule;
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
Each create is a `tracing` debug event too, with the pipeline's label, whether a frame asked and the time
it took, so a log of a start on any machine says what its driver spends.

A shader is compiled by the first pipeline that asks for it and shared by the rest
(`ShaderModules`, one store in each `DeviceDomain`, keyed by the source text): every blend mode,
sample count, depth mode and target format of a primitive takes one module, whichever of the
worker, a frame or the presentation blit asks first. So the set a first frame waits for compiles
the shaders of its 23 pipelines and no other. The store's lock is held for a lookup and never while a
source compiles: a thread waits for a source another thread is compiling, and for no other. The modules
live as long as the domain,
which costs little beside the pipelines, since wgpu keeps a pipeline's module with it; a frame out
of memory lets them go, because one of them may be the module the device had no memory for.
`create_shader_module` is a disallowed method too. An application's `FragmentProgram` compiles its
own module, which goes when its pipelines are evicted or it is unregistered.

One counter per `PipelineSet` holds the count of builds its frames asked for
(`PipelineSet::frame_device`); the shape, gradient, program and clip mask caches take the device
from the set and keep no counter and no cache of their own. `PipelineSet::on_frame` and
`PipelineLibrary::on_frame` build a whole set, or a library, as a frame's own work and count every
pipeline of it, the mipmap downsampler of premultiplied bytes included; `GpuMipmapGenerator`'s
downsamplers of straight bytes and of half floats build through `ahead` during deferred warm-up and
through `on_frame` when reached lazily before it finishes, and the one of a one-channel gain map always
through `on_frame`: no warm-up builds it. The presentation blit states who asks the same
way: the two pipelines a slot's warm-up builds go through `ahead`, and the ones a frame builds for
a format no warm-up reached go through `on_frame`. `RasterCounters::pipeline_builds` is their sum
since the previous report. A worker's or a registration's builds are never a frame's:
`PipelineSet::build_deferred` answers how many pipelines it created and leaves the set's count as
it was. The count is of pipelines a frame created, not of time a frame waited: a frame that waits
for the worker's first set (§6) reports none.

### §6. The context's worker builds each format's set, then what the set leaves to first use

```rust
// crates/flui-engine/src/pipelines.rs
pub(crate) enum WarmupScope { FirstFrame, EveryKey }

// crates/flui-engine/src/replay/pipeline_deferred.rs
pub(crate) enum DeferredPipeline { Programs, FourSample, BackgroundClear, ClipMasks, Filters, /* … */ }

impl PipelineSet {
    /// Every pipeline a frame can ask for that `new` leaves to first use, the likeliest first.
    pub(crate) fn deferred(&self, device: &wgpu::Device) -> Vec<DeferredPipeline>;
    /// Builds one entry ahead of the frames and answers how many pipelines that created.
    pub(crate) fn build_deferred(&mut self, device: &wgpu::Device, which: DeferredPipeline) -> u32;
    /// A copy for the worker to build further: no unregistered program's pipeline, no build counted.
    pub(crate) fn to_grow(&self) -> Self;
    /// Takes every pipeline a copy of this set built further.
    pub(crate) fn absorb(&mut self, other: Self);
}

// crates/flui-engine/src/replay/pipeline_warmup.rs
pub(crate) enum WarmupStart {
    Library,
    Set(Option<GpuMipmapGenerator>),
    Held(Box<PipelineSet>, Option<GpuMipmapGenerator>),
}
pub(crate) enum Warmed { Library(PipelineLibrary), Set(wgpu::TextureFormat, Box<PipelineSet>) }
```

- **One worker per context, fed by orders.** `GpuContext::warm_pipelines(format, scope)` starts
  the worker (`PipelineWarmup`, thread `flui-pipeline-warmup`) at the first order and sends every
  later one down a channel, with the registered list (§1).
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
  holds one, and answers at once. Only with no order waiting does it warm the later mipmap
  downsamplers (for `EveryKey` orders, the `Rgba16Float` one when the adapter renders and filters
  that format, sharing the library's cells) and build deferred pipelines, looking for new orders before
  it starts each. A copy of its set crosses back after
  each entry of the list's head (§3), at the end of a later entry once 16 or more pipelines were
  built since the last one, and when the list completes (even if the tail entries were already
  built on-frame, so the context's set receives `deferred_complete`). Lists are built in the order
  they were asked for, and none is cancelled.
- **Pipelines are built side by side.** The worker hands the pipelines of a first set, and then the entries
  of a list, to a few threads of its own (`pipelines::build_pool::BuildPool`, threads
  `flui-pipeline-build`), which wait for more while the set or the list lasts and which it has joined
  before it takes its next order. A first set, which a frame waits for, takes every core but one, up to
  eight, the worker among the builders; a list takes a quarter of the cores, up to four, since frames are
  drawn meanwhile, and the worker builds none of it: it looks at the orders and hands the set over as
  entries end, which it could not do from inside an entry of a second. Where one thread is all, as on
  OpenGL, that is the worker: OpenGL's context is current on one thread at a time, and wgpu panics where a
  thread waits for it past a few seconds. A first set's longest shaders are asked for first, so none is
  left for the end alone. A list's entry is built into a copy of the set, taken as it ends and not in turn,
  so a build of a second holds none of the others; an entry waits while another compiles its shaders
  (`DeferredPipeline::shaders`), because Direct3D 12 compiles a shader once for each of two pipelines that
  ask at the same time. An order is answered once the entries under way have ended. A frame that builds a
  set itself, with no worker, builds it on its own thread, under its own error scopes.
- **The closed key space is one list.** `PipelineSet::deferred` names every pipeline a frame can
  ask a set for that `new` leaves to first use, narrowed by the rules the frame path draws by: the
  registered programs (§1), the four-sample twins of the first set, which a pass holding a
  tessellated edge draws with (ADR-0454 §1), the partial frame's background clear (ADR-0469), the
  clip masks, the filter passes, the filtered image's `SrcOver` composite and those of an image walked
  texel by texel ([ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md) §1), the path
  shadow's mask and blur (ADR-0428), a text in a gradient (ADR-0509 §5), the isolation pipelines and their
  composite, the image-shader cache, the shape and the gradients under each blend state §2 leaves them, the texture composite
  under each fixed-function mode (`PORTER_DUFF_MODES`, `Plus` first), an image shader over a quad,
  a mesh and a textured mesh (ADR-0457) under the modes whose partial coverage folds into the
  source alpha, the Y'CbCr pipeline of an external surface (ADR-0444), the 3D pipelines, and last
  the filtered image, isolated and under the twelve modes other than `SrcOver` and `Plus`, which
  costs more than half of the list's time and is the rarest drawn. A gradient under a mode that
  needs the portable compositor is drawn isolated, so the list holds no pipeline for it. A frame
  and the worker build an entry through the same builder, so the two cannot disagree on a
  pipeline's state. The order of the list is a judgement: no run of an application has recorded
  which pipelines its first seconds draw (option 4).
- **A frame takes what is ready and waits only for what it cannot draw without.** After its
  order, `GpuContext::take_painter` drains the worker's channel without blocking and adopts each
  set (`PipelineLibrary::adopt`, `PipelineSet::absorb`: the pipelines the held set lacks), then
  gives the painter's sets the registered list. It blocks only while the worker owes the library,
  or the set of the format this frame draws in; a set owed to another format does not hold it.
  The wait is for the whole first set (§3), the pipelines of it this frame does not draw with
  included. A deferred pipeline the worker has not reached is built by the frame, counted (§5);
  the worker is not told, so it later builds its own, which the absorb drops.
- **Pipelines cross by value; three handles and a flag are shared.** Orders and sets cross on
  `std::sync::mpsc` channels as values (`Send` by the compiler's proof, ADR-0323 §2's `job` and
  `worker-result`). `wgpu` handles are reference-counted, so a set's copy names the same
  pipelines. The worker, its builders and the context's thread share the device, its `DeviceDomain` and the
  storage the pipeline cache is saved to (ADR-0323 §2's `handle`), and the flag that says the context is
  going. The worker reads the domain's loss flag before each
  list entry and each save, through the mutex of the submission ledger, which a frame's
  submissions hold for a counter update; no lock is held across a pipeline's creation, and the
  frame path takes none of the worker's.
- **`absorb` names every field**, in the set, in the program cache and in the clip mask cache: a
  cache added to one of them is absorbed or does not compile. A program pipeline a frame built
  for a program nobody registered stays with the frames' set: the worker's copy carries none, so
  a memory trim that lets it go is not undone by a copy made earlier. Of a copy's registered
  pipelines, a set takes those its own list asks for (§1).
- **The pipeline cache is saved after each hand-over.** The worker saves a set it has just built
  as soon as it has handed it over, again after each hand-over of a grown set, and before it
  waits for its next order when anything is unsaved. A run that ends after its first frame, or
  part way through the list, leaves the next run what it compiled.
- **A device rebuild reseeds the cache and orders again.** `PipelineStore::restart` reseeds the
  rebuilt device's `wgpu::PipelineCache` inside a validation error scope from the last verified
  loaded or saved payload when `wgpu::util::pipeline_cache_key` matches, starting cold only when
  the adapter changed, wgpu refused the payload, or the cache was invalidated for corruption; a
  rebuilt device's first-set save therefore preserves the warmed key-space cache on disk.
  `GpuContext::install` drops the lost device's worker and calls `warm_slot` for every slot of the
  new device. Those orders cannot unwind the installation, so the slots the new device refused
  always reach their owners.

Failure paths:

- *The worker panics* (wgpu's error handler, a tracing subscriber). A panic on a thread that builds for
  it resumes on the worker, which waits for every build. Its thread ends and the
  channel closes. A frame that was waiting for the library or its format's first set resumes the
  panic (`PipelineWarmup::wait`), settles `Retry` as any panicking frame does (ADR-0305 §7), and
  the next frame builds what it needs itself. On the headless renderer the frame that waits is a
  public call, `render`, which resumes the panic to its caller. A registration that waits for
  the sets the worker owes (§1) logs and discards the panic instead. A frame that waited for
  nothing finds the closed channel in `PipelineWarmup::poll`: the panic's text is copied, the
  payload discarded (`discard_payload`, ADR-0281) and the event logged inside a containment of
  its own, so a subscriber that panics again costs the log and not the frame. The ended warm-up
  stays in the context and takes no order, so that device's pipelines are not ordered again; the
  frames build what they lack, counted, and `step_warmup` builds the lists (§4), until a rebuild
  starts another worker.
- *A slot's warm-up panics on the context's thread* (the presentation pipelines log as they are
  created). The panic is logged and discarded the same way. The attach, the restore, the colour
  change or the installation answers what it had answered, and the slot's first frame orders its
  format and builds the presentation pipelines that were not reached, counted.
- *The context retires or the device is rebuilt with the worker at work.* `PipelineWarmup`'s
  `Drop` sets the flag the builders read before each build, closes the order channel and joins. A build is
  one pipeline of a first set, or one entry of a list: a pipeline or two, except the few entries that name
  a whole route, such as the four-sample twins. So the wait is for what each thread builds then, and for a
  save under way: what had not started is dropped unbuilt, and a set built for a context that has gone is
  neither handed over nor saved. The join precedes the request for a new device, as ADR-0305's warm-up did,
  because the Vulkan loader races a pipeline's naming against a device's creation, and no worker starts
  until the new device is installed. A driver that hangs inside a create holds the join, and the raster
  thread with it, without bound: no timeout is built (`docs/gaps.md`).
- *The device is lost mid-list.* The worker builds no further entry (a lost device refuses each
  create), hands over what it has, saves nothing, and the rebuild drops it.
- *The storage panics on a save.* The save is lost, not the warm-up (`FirstPanic::contain`), and
  the log of it is contained the same way.
- *The OS refuses the thread.* No warm-up exists; frames build what they draw with, counted, and
  `step_warmup` builds the lists (§4).
- *An order arrives for a worker that has ended.* `PipelineWarmup::order` answers `false`, nothing
  is owed, and the frame builds the set.
- *A format stops being drawn* (its window is detached, or moves to another working format).
  Its list is still built to the end, ahead of a list ordered after it.

## Consequences

- Good, because a window's frames build no pipeline once its format is warmed, for the price of
  one background thread's work at launch.
- Good, because a first frame waits for 23 pipelines instead of 36, and a format's list holds 387
  pipelines with two blend sources or 410 with one on a device that isolates and filters (including
  ADR-0466's instanced resident-path shape variants and ADR-0481's `StrokeDepth::Present` twins, up
  from 174 before those two ADRs, ADR-0501's second route over an image, ADR-0509's text in a
  gradient and ADR-0512's tiles of a fill).
- Good, because a pipeline built by a frame is counted at the one place it can be created, so
  `pipeline_builds` is a number a perf scenario can hold at zero.
- Good, because an application's programs, configured through `AppConfig::fragment_program` on
  every target or registered at runtime through `AppHandle::register_fragment_program` on desktop,
  are built before the frames that draw them, in every format, stay built through memory pressure
  and device loss, and are bounded.
- Good, because on Vulkan, where wgpu has a pipeline cache, the saved cache covers the whole key
  space for the next launch. No second launch has been timed, and a create served from the cache
  still validates its descriptor and, on some backends, translates its shader again (option 8).
- Good, because a frame is served whatever path gave its slot a surface: the frame orders for
  itself, and a library or a set the context lost comes back from the worker.
- Good, because a Web context stops building its key space on the frames that first draw it.
- Bad, because a window's context holds every keyed pipeline of its format where it held the
  first set and what it drew. The driver memory of pipelines never drawn is not measured on any
  hardware driver, and nothing lets a keyed pipeline go: a critical memory trim lets go the
  presentation pipelines and the pipelines of programs nobody registered only (option 8;
  `docs/gaps.md`).
- Bad, because a frame that draws a deferred pipeline before the worker reaches it still builds
  it. The list's order (the registered programs, the background clear a window's first partial
  frame draws, clip masks, filters, isolation, `Plus`) puts the likeliest first by judgement, and
  a draw through the isolated path could stand in for a blend mode not yet built (option 5).
- Bad, because the first frame of a format waits for every pipeline of its first set, where
  Impeller's waits for the ones it draws with (option 10), and that wait is in no counter.
- Bad, because a folded pipeline's fragment stage switches on the mode, and the per-fragment cost
  of that switch is not measured.
- Bad, because a registration that races an order already sent is served only by waiting for
  that order's answer.
- Good, because a first frame waits for about its longest shaders and not for the sum of them, wherever the
  machine has the cores, and a context that goes waits for no more than the builds under way.
- Bad, because up to eight threads compile during the application's start, at the default priority and on
  every native target, with no switch a host can turn. One core is left to the application's first build; on
  a device with two the worker is alone and competes with it, at a cost not measured. Bevy creates its
  pipelines on the calling thread on macOS, where it does not use its task pool for them
  (`pipeline_cache.rs:1069-1092`). FLUI's worker runs under the nightly's engine suite on Metal
  and D3D12 (`.github/workflows/nightly-platforms.yml`), which shows it works there and times
  nothing (`docs/gaps.md`, `docs/platform-parity.md`).
- Bad, because each entry of the list is built into a copy of the set, which is handles alone, and merged
  back.
- Neutral, because an offscreen context still builds deferred pipelines on first use: its scope
  is `FirstFrame`.
- Neutral, because a device without `DUAL_SOURCE_BLENDING` draws exactly as before.

## Confirmation

- clippy: `wgpu::Device::create_render_pipeline` under `disallowed-methods` in `clippy.toml`, with
  one `#[expect]` at `PipelineDevice::create_render_pipeline`, and `create_mesh_pipeline` (a
  render pipeline too) and `create_compute_pipeline` beside it: the engine creates neither, and
  the first of each comes with a method of the seam. `create_shader_module` is refused the same
  way, with an `#[expect]` at `ShaderModules::module` and one at an application's program. The
  engine's tests are exempt from the lint (`lib.rs`), so a test may create a pipeline or a module of
  its own.
- The compiler: the exhaustive destructuring in `PipelineSet::absorb`,
  `FragmentProgramPipelines::absorb` and `ClipMaskPipeline::absorb`; `Order` and `Warmed` cross a
  channel, so each is `Send` or the worker does not compile.
- `crates/flui-engine/src/gpu_context/warm_up_tests.rs`:
  `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` (frames that draw every
  blend mode over shapes, paths, gradients, images, filtered images and image shaders, the three
  clip masks, the isolated forms, a 3D card scene and a registered program report zero builds
  warmed, and unwarmed report exactly the list's pipelines and the program's),
  `a_one_source_devices_key_space_is_every_pipeline_its_frames_ask_for` (the same on a device
  without the second blend source),
  `the_adapter_draws_through_every_cache_with_what_the_worker_built` (the warmed frames on the
  driver of the machine's adapter, which refuses no pipeline of the key space; the counting tests
  around it run on wgpu's no-op backend),
  `a_format_a_frame_drew_in_is_warmed_from_the_set_the_context_holds`,
  `a_frame_reports_the_clip_mask_and_3d_pipelines_it_builds`,
  `a_second_formats_set_is_built_ahead_of_its_first_frame`,
  `a_worker_panic_fails_no_frame_that_waits_for_nothing`,
  `a_library_lost_at_a_windows_scope_comes_back_grown_from_the_worker`,
  `a_frame_waits_for_its_own_library_past_another_formats_grown_sets`,
  `a_lost_device_is_ordered_no_pipelines` (nor one being installed),
  `a_frame_that_builds_its_own_library_reports_every_pipeline_of_it`,
  `the_worker_saves_the_pipeline_cache_again_once_the_key_space_is_built`,
  `registered_fragment_program_survives_trim_and_device_rebuild`,
  `a_set_made_without_a_worker_keeps_a_registered_program_through_a_trim`,
  `a_narrower_registration_lets_go_of_what_it_no_longer_draws`,
  `a_registration_past_the_bound_is_refused_and_an_unregistration_waits_for_nothing`,
  `step_warmup_drains_deferred_list_in_bounded_slices`,
  `step_warmup_defers_to_a_serving_worker_and_not_to_one_that_panicked`,
  `device_rebuild_preserves_warmed_pipeline_cache_and_step_warmup_saves_once_on_completion`,
  `wide_gamut_image_with_mipmaps_builds_no_pipeline_after_warmup_and_counts_when_lazy`,
  `window_slot_draws_executor_registered_fragment_program_on_first_frame_with_zero_builds`,
  `a_worker_and_its_frames_compile_each_shader_once`; and in
  `crates/flui-engine/tests/warm_frame_allocations.rs`:
  `step_warmup_after_completion_allocates_nothing_and_wakes_on_new_work`.
- `crates/flui-engine/src/replay/pipeline_deferred.rs`:
  `building_every_deferred_pipeline_leaves_none_to_build` (the first set's count, the list's
  counts and its order), `the_adapter_builds_every_pipeline_of_a_one_source_device` (the list on the
  driver of the machine's adapter), `a_two_source_device_draws_fourteen_modes_with_eight_pipelines`,
  `registered_programs_head_the_list_and_are_handed_over_at_once`,
  `absorbing_a_copy_takes_the_registered_pipelines_its_own_list_asks_for`,
  `a_set_absorbs_what_a_copy_of_it_built`,
  `a_library_adopts_a_grown_set_of_a_new_format_with_no_build_counted`,
  `a_library_a_frame_builds_reports_its_set_and_its_downsampler`,
  `the_copy_a_warm_up_grows_carries_no_program_and_no_count`,
  `the_first_set_compiles_only_the_shaders_it_draws_with`,
  `a_shader_is_compiled_once_for_every_pipeline_of_every_format`,
  `a_set_built_on_threads_is_the_one_a_thread_builds`, `a_stopped_set_builds_nothing_more`,
  `entries_built_side_by_side_compile_no_shader_twice`.
- `crates/flui-engine/src/gpu_context/refusal_tests.rs`:
  `an_out_of_memory_frame_lets_the_compiled_shaders_go`.
- `crates/flui-engine/src/pipelines/registered.rs`:
  `draws_ask_for_one_pipeline_per_drawn_mode_and_geometry`,
  `a_registration_replaces_the_programs_draws_and_stops_at_the_bound`.
- `crates/flui-engine/src/pipelines/variants.rs`:
  `the_keyed_modes_are_every_mode_with_a_fixed_function_state`.
- `crates/flui-engine/src/replay/pipeline_warmup.rs`:
  `the_first_set_is_handed_over_before_the_rest_of_the_key_space`,
  `widening_a_formats_scope_grows_the_set_the_context_holds`,
  `an_order_is_answered_as_it_asks_whatever_the_worker_holds`,
  `a_library_is_owed_with_the_set_of_its_format`,
  `a_second_formats_set_is_built_ahead_of_the_first_formats_key_space`,
  `orders_still_waiting_when_the_context_goes_are_not_built`,
  `a_context_that_goes_while_a_set_is_built_is_handed_nothing`,
  `a_lost_device_ends_the_key_space_under_way`, `a_dropped_warm_up_ends_its_worker`,
  `a_held_sets_registered_program_is_not_built_again_by_the_worker`,
  `a_worker_told_to_stop_starts_no_further_build`,
  `a_worker_with_threads_for_the_list_builds_none_of_it`,
  `an_entry_waits_for_the_build_that_compiles_its_shaders`.
- `crates/flui-engine/src/pipelines/build_pool.rs`: `a_pool_builds_on_every_thread_it_has`,
  `builds_are_answered_as_they_end`, `a_panic_of_a_build_resumes_where_it_is_waited_for`,
  `a_stopped_pool_starts_nothing_more`, `a_dispatcher_builds_only_without_a_helper`,
  `a_build_asked_for_later_finds_the_thread_that_built_the_first`,
  `a_warm_up_takes_its_share_of_the_cores`,
  `a_thread_alone_builds_in_the_order_asked`.
- `crates/flui-engine/src/gpu_context/tests.rs`:
  `a_device_rebuild_drops_the_warm_up_under_way_and_orders_the_new_devices`,
  `a_library_lost_with_a_torn_painter_is_ordered_and_answered_again`,
  `a_saved_pipeline_cache_seeds_the_next_context`,
  `a_device_rebuild_reseeds_the_pipeline_cache_for_the_same_adapter`,
  `pipelines::store::tests::restart_reseeds_matching_adapter_and_starts_cold_on_mismatch_or_invalidation`,
  and in `crates/flui-app/src/app/runner/raster_host/tests.rs`:
  `fragment_programs_configured_and_registered_via_app_handle_reach_the_backend_ahead_of_frames`;
  the warm-up tests ADR-0305 names, which stand,
  and over a scripted window on wgpu's no-op backend:
  `a_window_is_ordered_its_working_formats_key_space_and_its_presentation_pipelines`,
  `warming_a_window_decides_no_operations_outcome` (a panic in the warm-up, and a configure
  refused for its size), `a_panic_warming_a_rebuilt_devices_slots_loses_no_refusal`.
- The fold's pixels: `coverage_blend_reads_back_as_specified`
  (`folded_modes_match_the_coverage_correct_definition`, a shape and each gradient kind under an
  anti-aliased clip), `gradients_read_back_as_specified`
  (`every_gradient_kind_renders_every_porter_duff_mode`),
  `every_blend_mode_has_one_number_in_wgsl_and_rust` (the folded assemblies' numbers),
  `a_gradients_folded_mode_reads_back_from_its_own_bits_of_the_flags_word`,
  `every_shader_text_parses_and_validates_as_wgsl`.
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
- Bad, because the first frame waits for the whole key space, 197 pipelines on a device that
  isolates and filters, where it waits for 23. On lavapipe, at the key space of 2026-12-08, that
  was 2.7 s against 0.34 s. Impeller, which starts its pipelines when its context is made, holds
  its first frame only for a pipeline that frame draws with (option 10).

### 3. First set, then the rest, on the worker

- Good, because the first frame's wait is the first set's and the rest overlaps the application's
  own start.
- Good, because the order of the list is the only tuning: no capture, no per-application data.
- Bad, because a draw can still arrive before its pipeline (counted, and rarer as the list
  advances).
- Bad, because a set crosses back several times and is merged; the merge has to name every
  cache, which the destructuring holds.
- Good, because the pipelines of a set depend on nothing but the device, so as many threads as the machine
  spares can build them side by side: a first set in about the time of its longest shader.
- Bad, because a lower priority, a start held until the first frame is shown and a switch for the host are
  not weighed, for want of a timing on a slow device. Bevy has the switch
  (`synchronous_pipeline_compilation`, `pipeline_cache.rs:573-575`).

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
  does and keeps current as its paints change.
- Bad, because the recorded form needs a key format stable across versions and a store for it. A
  closed key space of this size is cheaper to build whole.

Chosen in its declared form for the key space's open part, an application's programs (§1), which
no list of the engine's can name. A list ordered by what an earlier run drew stays open as an
addition: it would replace the judgement in `PipelineSet::deferred` with a measurement, and it
becomes the right tool for the list's tail if the key space grows past what a launch can build.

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
  are in the deferred list and would have to join the first set, which every first frame waits
  for; because an isolated draw costs a snapshot of its backdrop and an intermediate target, so
  the frames that use it are slower, by an amount not measured; and because the two paths are
  each held to the blend oracle within its tolerance and not to each other, so a switch between
  them between two frames is not known to be invisible.
- Bad, because it covers the blend modes only: a clip mask, an isolation pipeline or a 3D
  pipeline has no stand-in.
- Bad, because FLUI's key space is closed and small, so the time and memory that argue for a
  stand-in in Godot are bounded here (and unmeasured on hardware: Consequences).

Not chosen, and open as an addition to option 3: it would turn "a frame builds a blend mode's
pipeline the worker has not reached" into "a frame draws that mode through the slower path until
the worker arrives" (`docs/gaps.md`).

### 6. Skip a draw whose pipeline is not ready

Bevy does this: `PipelineCache::get_render_pipeline` "returns a successfully created render
pipeline if any, or `None` if the pipeline was not created yet" while a task of its pool creates
it (`pipeline_cache.rs:662-678`, `1069-1081`), and the command that binds an item's pipeline
answers `RenderCommandResult::Skip` for `None` (`render_phase/mod.rs:1700-1718`). Unreal's PSO
precaching has it as the default for a primitive whose PSOs are still compiling: its proxy is
created late, which will "skip the draw until the PSO is ready".

- Good, because no frame waits, with a worker of the engine's own and no asynchronous creation
  asked of the graphics API.
- Bad, because the frame is wrong, which the drivers forbid: a dialog appears without its shadow
  or its clip, and a golden capture of that frame fails. A game's object arriving a frame late is
  accepted there; a control drawn incomplete is not.
- Bad, because a damage-tracked window does not draw that region again by itself: the pipeline's
  arrival would have to raise damage for every draw that was skipped.

### 7. Fold blend modes into fewer pipelines with a second blend source

With `Features::DUAL_SOURCE_BLENDING` a fragment shader hands the blend unit a second colour, and
under one state a mode the stage selects covers every mode whose result is `S + D·W` with `S` and
`W` computed from the source and the coverage alone.

- Good, because it removes pipelines instead of building them earlier: six of the fourteen modes
  of the shape's and of each gradient's cache at each sample count.
- Good, because a mode change between two draws stops being a pipeline change, so runs of mixed
  modes batch.
- Bad, because it needs the feature, and a device without it (WebGL2, part of GLES) keeps a
  pipeline per mode. Skia narrows that gap from the other side: with one source and a
  reverse-subtract equation it draws clear, dst-in and modulate under coverage, and dst-out for
  an opaque source (`MakeCoverageSrcCoeffZeroFormula`, `BlendFormula.cpp:60-79`, used at `:122`,
  `:128`, `:136`, `:168`), where FLUI sends `Clear`, `DstIn` and `Modulate` to the portable
  compositor on such a device (`needs_portable`).
- Bad, because the fragment stage branches on the draw's mode, and the mode travels with the draw
  (the shape's batch uniform, a gradient's instance flags).

Chosen (§2), with `SrcOver` kept fixed-function, for the shape and the gradients. The texture
composite and the filtered image composite, whose shaders have no second-source assembly, keep a
pipeline per mode.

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

Not chosen: 197 pipelines per window format is a bound, and holding them is what makes the first
driver hold on every backend, the ones without a pipeline cache in wgpu included. It becomes the
measure to take if a hardware driver's memory for the key space proves high (`docs/gaps.md`).

### 9. Compile offline, as Impeller does

- Good, because no driver compiles at run time.
- Bad, because `wgpu` takes WGSL and builds a pipeline per driver: there is no portable compiled
  pipeline object to ship (wgpu 31 exposes `PipelineCache` on Vulkan only).

### 10. Let the first frame wait per pipeline

Impeller's frame waits per pipeline (`GetPipeline` calls `WaitAndGet` on the one it asked for,
`content_context.cc:204-212`).

- Good, because a frame waits for nothing it does not draw.
- Bad, because a set becomes a structure of futures each cache consults, where §3 gets most of
  the gain by moving twelve pipelines and leaves the set one value.

Not chosen; open for the 23 pipelines the first set holds, and its gain is not measured
(`docs/gaps.md`).

### 11. Keep the compiler's output on disk

wgpu has a pipeline cache on Vulkan alone: Direct3D 12 compiles every shader again at each start.
`Features::PASSTHROUGH_SHADERS` takes compiled bytecode, so the engine could keep what the compiler
answered and hand it back.

- Good, because from the second start on nothing is compiled, whatever the number of cores.
- Bad, because the bytecode names the registers that `wgpu-hal` lays a pipeline's bindings out in, which
  wgpu exposes nowhere: the engine would have to copy that layout, and follow it at each release.
- Bad, because the first start after an installation, an update or a change of adapter is as long as
  before.

Not chosen: threads shorten every start, the first among them, and depend on nothing private. Open as an
addition, best made in wgpu, which knows the layout.

## More information

- Bench `first_frame` (`crates/flui-engine/benches/first_frame.rs`, `FLUI_BENCH_BUILD_MS` 0),
  Windows 11, an RTX 3070 Ti on Direct3D 12, five cold processes each, 2026-12-19. The first
  capture, which waits for the first set: 18.0 to 29.3 s with 36 pipelines in it, 5.8 to 6.2 s
  with 24 (§3). The device request (0.30 to 0.53 s before, 0.34 to 0.44 s after) and the second
  capture (under 1 ms) did not move. Which of the twelve pipelines that left the first set took
  the time is not split out. No other backend and no phone has been timed.
- Direct3D's compiler over the engine's shaders (`D3DCompile` over the HLSL `wgpu-hal` 31.0.1 writes, a
  Core i9-13900K, 2026-12-23): the 21 shaders of the first set take 2.07 s on one thread, 0.58 s on four,
  0.34 s on eight and 0.29 s on twelve, the longest 0.23 s by itself. All 70 fragment stages take 9.6 s
  on one thread and 2.9 s on four.
- Measured on lavapipe (Mesa's software Vulkan, 4 cores, 2026-12-08), each pipeline created once
  on a fresh device with dual-source blending, one sample, before §2 and §3: a format's first set,
  then 33 pipelines, took 0.34 s, with the image cache's downsampler 34. What the set left to
  first use, before the path shadow's three pipelines (ADR-0428) joined it, was 111 pipelines in 97
  list entries and 2.4 s: the thirteen filtered image composites take 1.27 s (about 100 ms each)
  and the filtered image isolation 0.16 s, the longest single entry; the 36 gradients take 0.53
  s, the 12 pipelines of a 3D scene 0.07 s as one entry, and the other 49 pipelines 0.35 s. No
  hardware driver has had its memory for the key space read (`docs/gaps.md`).
- Not measured: the per-fragment cost of the folded pipeline's switch, and the driver memory a
  format's key space holds after the fold ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).
- The stored pipeline cache is refused past 64 MiB (`MAX_ENVELOPE_BYTES`,
  `crates/flui-engine/src/pipelines/store.rs`), which its source holds to be far above a driver's
  cache for the engine's pipelines. A save over it is skipped with a warning and the earlier
  value kept; the size of a hardware driver's data for the whole key space is not measured.
- Revisit when the key space stops being closed and small: a blend mode or a shader variant per
  material would multiply the list, and option 4's recorded keys then order or replace the
  list's tail.
