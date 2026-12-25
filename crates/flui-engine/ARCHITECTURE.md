# flui-engine Architecture

`flui-engine` turns a [`flui_layer::Scene`] into wgpu draw calls on one device and one queue,
for every window and offscreen target of a process. Everything above it (the widget tree, the
display list, `Layer`) is data; this crate lowers that data, owns the GPU resources it needs and
presents the result. wgpu is the engine, not a backend behind one: no other rasteriser is planned,
nothing here exists to make one pluggable,
and the crate re-exports the `wgpu` it links (`flui_engine::wgpu`).

[`flui_layer::Scene`]: ../flui-layer/src/scene.rs

## Principles

The repository's rules are in [AGENTS.md](../../AGENTS.md); these are the engine's own.

1. **Every piece of state has one owner and one type.** A lost device's rebuild state is one
   `DeviceRebuilds` enum (`executor/device_health.rs`), and everything a context keeps for a slot
   is one `SlotRecord` (`gpu_context/slots.rs`), so a detach is one removal and a stale id reaches
   nothing.
2. **Every concept has one path.** A frame's items and an opacity layer's items replay through
   one loop (`replay/items.rs`); the painter's open segment is sealed only by
   `RecordTarget::seal`; a frame,
   a tick and a lent scene ask the backend through one `draw` (`executor/draw.rs`); each trigger
   that gives memory back has one reclaim call.
3. **Data flows down without forwarding.** `Scene` → `layers::walk` → `LayerDispatcher` →
   `FramePainter` → Command IR → `GpuReplay` → wgpu, each stage handing the next a narrow
   borrow bundle (`RecordBorrows`, `RecordTarget`, `ReplayContext`, `RenderTarget`,
   `FrameTarget`) rather than a long argument list. A trait marks a seam a test double or a
   second implementation stands behind (`RasterBackend`, `FrameSteps`, and `SurfaceAcquireBackend`
   and `SceneVisitor`, whose other implementations are test doubles); `SideRecording`,
   implemented only by `Scene3dRecording`, is the encode worker's job type.
4. **The executor owns time, not frames.** Rebuild backoff, track ticks and the idle release
   read the executor's `MonotonicClock`; caches age by the memory ledger's `DrawTick`, which a
   turn that draws advances once (ADR-0461 §2). An idle executor gives its transient pools back (`executor/idle.rs`),
   and pressure and idle reach the backend through `RasterBackend::reclaim` and
   `reclaim_transient`.
5. **An error says what happened, and one place decides what follows.**
   `executor::verdict::status_of` names every variant of `Error` with no wildcard arm and turns
   it into a frame status and a surface loss; a slot's `FaultStreak` raises the status of a
   draw the GPU refused (`Error::Gpu`) by its place in the run of such draws, which only a
   presented draw or a rebuilt device restarts, and the executor's `FaultRebuilds` stops the run
   asking for a device rebuild past `FAULT_REBUILDS` without a presented draw, holding
   `Error::GpuFaultPersists` once (ADR-0460 §2). A
   variant's text (`reason`, `resource`, `message`) is for the reader; no production code
   matches on it.
6. **Threads follow [ADR-0323].** Owner-thread state is `Rc`, `Cell` and `RefCell` (the owner's
   slot table in `executor/sender.rs`, `HeadlessRenderer`'s `RefCell<Capture>`); `GpuContext` and
   `HeadlessRenderer` are `Send` and `!Sync` by assertion. State two threads share sits behind
   `CrossThreadMutex`es held only to swap values (`executor/shared.rs`, `executor/inbox.rs`)
   and the submit gate of `device/domain.rs`, held across `queue.submit` to order submissions;
   the device's error window (`device/frame_errors.rs`), which wgpu's handler writes from the
   thread that raised the error, is one too (ADR-0323 §2's `handle`). Code the engine does
   not own runs under `flui_foundation::panic` (`FirstPanic`, `catch`); a site that
   catches by hand carries `#[expect(clippy::disallowed_methods, reason = "ADR-0287: …")]`.
7. **Everything below `Scene` is internal.** An entry point is named at the crate root
   (`GpuContext`, `HeadlessRenderer`, `RasterExecutor`, `SurfaceFactory`, `Error`), a protocol
   type in `device`, `executor` or `surface`, and a test seam in `testing`, behind the feature of
   that name. `FramePainter`, the Command IR and the pipelines are crate-private.
8. **An idle frame allocates nothing and repeats no work.** A frame with no damage does not
   present (`PresentOutcome::NoDamage`, `damage::tests::plan_frame_table`); an unchanged chunk
   replays its kept recording; warm recording, a retained repaint and a track tick allocate
   nothing (`warm_rect_gradient_text_record_allocates_nothing`,
   `warm_retained_boundary_repaint_and_scene3d_record_allocate_nothing`,
   `a_track_tick_allocates_nothing`).
9. **This document states invariants, not history.** Measurements live in benches, perf
   baselines and tests, history in git, open work in [`docs/gaps.md`](../../docs/gaps.md) and
   platform status in
   [`crates/flui-native/platform-parity.toml`](../flui-native/platform-parity.toml).

[ADR-0323]: ../../docs/adr/ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md

## Module map

`src/` groups its top-level modules into 16 ordered rows
([ADR-0458](../../docs/adr/ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)):
every module imports strictly downward to lower-numbered rows, pinned with zero exceptions by
`top_level_modules_import_downward` (`crates/flui-engine/tests/module_hierarchy.rs`). Modules on
the same row do not import each other.

| Row | Modules | What lives there |
|---|---|---|
| 0 | `error`, `pixel_space`, `pulse`, `shaders` | Error taxonomy (`Error`, `BackendFailure`), root and attachment pixel spaces, the signs of life a thread gives an owner that waits for it. `shaders`: WGSL shader sources (`ShaderText`) and `PipelineKey` / geometry constants |
| 1 | `device` | Adapter and device negotiation (`GpuCapabilities`, `GpuBackend`, `BackendRefusal`, `DeviceRecipe`), `DeviceDomain`, `RenderTarget`, `FrameEncoder`, `PhaseClock`, `DebugGroups`, `EncodeWorker`, `GpuTimestamps`, `OutputEncoding`, `Samples`, `PipelineDevice`, `PipelineTable`, `Shaders` and the kept bytecode (`Bytecode`; ADR-0513, ADR-0519), readback helpers, slot/request ids |
| 2 | `resources` | `GpuResources`, `MemoryLedger`, texture/buffer/uniform pools, image `TextureCache`, KTX2 uploads, external textures and imported surfaces, glyph atlas, `SampleAttachments` |
| 3 | `record` | Command IR (`DrawItem`, `DrawSegment`, `StageId`), `DrawBatcher`, `GpuStateStack` and `Ctm`, clip chains, `RecordingCache`, `PathCache`, `LayerCompositor`, backdrop and blur/shadow stage geometry, `IsolatedSurface` / `SpatialOp` |
| 4 | `pipelines` | Built-in render/compute pipeline variants, the one creation seam, what is kept of them between runs (`PipelineStore`), fragment programs and the table of the registered ones (`ProgramTable`), external YUV pipelines |
| 5 | `graph` | `RenderGraph` (ADR-0414) and `FrameGraph` (`graph/frame.rs`, ADR-0429) |
| 6 | `filters` | Blur, morphology, resample, colour matrices, `LutCache`, destination-reading blends, fragment-program filter passes |
| 7 | `replay` | `GpuReplay` (Command IR to wgpu encoding), `ReplayResources` (owning `FrameGraph`, `LutCache`, `Scene3dResources` and `SceneImageHolder`), `PipelineSet`, `PipelineLibrary`, the list of what a warm-up builds (`DeferredPipeline`, ADR-0513), `RenderTargetPass`, filter/layer/backdrop/path-shadow replay, 3D scene replay (`replay/scene3d/`, ADR-0432, ADR-0434, ADR-0435, ADR-0473) |
| 8 | `painter` | `FramePainter` (owning `GpuResources` and `ReplayResources` side by side), `WalkScratch`, `OverlayMarks` and overlay pass descriptors, backdrop/projective/3D/mesh-surface recording |
| 9 | `layers` | Iterative scene traversal (`layers/walk.rs`), `LayerDispatcher` per-variant lowering of `Layer`, `DrawCommand` routing |
| 10 | `frame`, `blit` | `frame`: `DamageTracker`, `FramePlan`, `RetainedTarget`, `FrameProtocol`, `PresentOutcome`, `PresentDamage`, `PainterReports`. `blit`: `SurfaceBlitter` presentation copy, colour transform and post-composition debug overlays (ADR-0459 §4) |
| 11 | `surface` | `SurfaceFactory`, `PendingSurface`, `WindowSlot`, `SurfaceState`, `FontReset`, `SurfaceLease`, `FrameLatency`, acquire-and-present protocol, scripted acquire helpers (`testing` feature) |
| 12 | `executor` | `RasterExecutor` (ADR-0305 §3-§8): closed commands, per-slot inboxes and settlements, inline step and raster thread, `RasterBackend`, motion-track ticks (ADR-0439) |
| 13 | `gpu_context` | `GpuContext` (shared device, painter and blitter across every slot), the queue and the threads of the pipeline warm-up (`PipelineWarmup`, ADR-0513 §4), `SlotTable`, `OffscreenSlot`, `DeviceProbe`, kept 3D scene images per slot (ADR-0473) |
| 14 | `headless` | `HeadlessRenderer` and retained offscreen capture |
| 15 | `testing`, `tests` | The `testing` feature kit (`ScriptedSlots`, `noop_surface_factory`, `FramePainter` bench helpers) and internal GPU readback suites |

`wgsl_bindgen` generates the filter shaders' uniform wrappers into `OUT_DIR` from `build.rs`;
each `<filter>/generated.rs` is the `include!` shim plus `const` layout assertions that fail the
build when the generated struct drifts from the hand-written one.

One text of each shader serves every backend, so each is written for the narrowest one, GLES 3.0
and WebGL2: no query of a texture's level count (the instance or the uniform carries it) and uniform
blocks of whole 16-byte rows (`every_shader_text_is_accepted_by_gles_3_0_and_webgl2`). A pass over
several targets gives them all one blend state and write mask for the same reason, which
`PipelineRequest::create` asserts in a debug build on every backend. The
weighted texts are apart: only a device with dual-source blending builds them.

Every application links the text of every shader, so what several shaders share is linked once: a
`ShaderText` of several files names them, and `Shader::wgsl` joins them where a device compiles the
module (`a_piece_of_a_shader_is_linked_once`).

## The frame path

```text
Scene (flui-layer)                the retained version (Scene::new makes one of a
    │                             hand-built tree)
    ▼
WindowSlot::present               plans the frame from its damage (skip, direct, or
    │                             into the retained target), acquires the surface
    │                             texture, clears, walks the scene per pass
    ▼
LayerDispatcher::enter_layer      one exhaustive match over Layer on enter and one
    │          and ::exit_layer   on exit; walk::record_scene records BackdropFilter,
    │                             ShaderMask, Follower and MeshSurface itself
    ▼
LayerDispatcher                   routes each DrawCommand { transform, op } to the
    │                             painter and owns the clip and opacity discipline
    ▼
FramePainter (record)             DrawBatcher writes the Command IR:
    │                             DrawSegment + draw_order: Vec<DrawItem>
    ▼
GpuReplay::submit (replay)        ordered Command IR → render passes; DeviceDomain
    │                             owns each queue submission
    ▼
present                           the pre-present hook runs only for a frame that
                                  will present, before it does
```

- **A frame is synchronous.** A slot's frame runs on the executor's one mutator; `async` appears
  only at acquisition (`GpuContext::bootstrap`, `DeviceProbe::probe`, a device rebuild,
  `HeadlessRenderer::try_new`), because wgpu's adapter and device requests are, and where
  what an earlier run kept is read (`GpuContext::load_pipeline_cache`).
- **The walk is iterative.** Window slots and `HeadlessRenderer` share the explicit-stack
  traversal of `layers/walk.rs` over a `SceneVisitor` (`enter` answers `Descend` or
  `SkipSubtree`, `exit` cleans up), since a stack overflow aborts the process
  (`a_deep_chain_survives_a_small_stack`).
- **The walk reads the retained version in place** (ADR-0304 §9), in the order
  `SceneVersion::flatten` would build (`a_version_walks_as_its_flattened_tree`). A pass of a
  partial frame steps over a slot, a chunk or an effect with its scope that its rect cannot reach
  (`SubtreeCull::missed`), so a
  boundary of many chunks replays only those under the damage
  (`a_partial_walk_enters_only_the_boundaries_its_damage_reaches`,
  `a_partial_walk_replays_only_the_chunks_its_damage_reaches`,
  `a_partial_frame_of_a_version_draws_as_its_flattened_tree`), and a full frame skips one that
  cannot reach its surface (`a_full_frame_does_not_enter_a_node_outside_the_window`). A
  hand-built tree reaches the
  walk as `SceneVersion::from_tree`, so there is one walk and one damage closure.
- **One recorder, two exhaustive matches.** `LayerDispatcher` is the only recorder between walk
  and painter, with no trait object or generic between them. `enter_layer` and `exit_layer`
  (`layers/dispatcher/layer_scope.rs`) match `Layer` with no `_` arm, so a new variant fails to
  compile at both; `routing::dispatch_command` matches `DrawOp` the same way.
- **A display list is one state scope.** `dispatch_commands` is the only way a command reaches
  the painter; each list opens and closes a scope, so its clips and CTM do not leak into a
  sibling picture. A run of commands under one transform entry installs its CTM once, matched by
  value or by
  the entry's address while the list is borrowed (ADR-0306 §5). A command matrix is cached apart
  from the ambient layer CTM and does not save or restore clips; a clip lives until its own scope
  closes (`command_transform_changes_preserve_captured_clips`,
  `display_list_and_save_layer_scopes_own_their_clips`). A command `SaveLayer` owns a state scope
  and compositor state, and `RestoreLayer` closes both. A list records inside a `ChunkScope`
  (ADR-0463 §1), which holds a floor below which the list's restores do nothing and closes what
  the list left open where it ends, so an unbalanced list cannot move or swallow a sibling
  (`an_unbalanced_list_is_closed_by_its_scope`,
  `a_list_with_extra_restores_keeps_the_walks_save_and_layer`).
- **A list's own fault leaves the list out.** A layer-local error (`record::fault::error_scope`,
  one total match) raised inside a `ChunkScope` goes to the budget's fault slot, never its
  latch; the scope's `finish` rewinds the segment, the draw order, the compositor, the state
  stack and the walk's scopes to its entry, and the frame counts it in
  `RasterCounters::chunks_left_out` (`a_list_that_faults_is_left_out_and_its_sibling_draws_at_its_position`).
  An effect whose input is refused is not entered. Limits, closing errors and panics stay the
  frame's.
- **One stack of walk scopes.** The clips, transforms and followers the walk opens are one
  `WalkScope` stack stored in the painter and cleared at each frame's start; a pop names the
  scope it closes, and a pop without its push is warned of and changes nothing
  (`a_pop_without_a_push_leaves_the_save_depth_unchanged`).
- **The painter coordinates; the batcher records.** `FramePainter` holds `GpuStateStack`,
  `LayerCompositor`, `GpuResources`, `ReplayResources`, `PipelineLibrary`, the open `DrawSegment`,
  `draw_order`, the `SegmentPool` and `GpuReplay`. Its draws split `self`
  (`FramePainter::recording`) and hand `DrawBatcher` disjoint borrows, never `&mut FramePainter`.
- **Transforms enter as `glam` once.** `FramePainter::transform`, called by
  `LayerDispatcher::with_transform`, converts `Matrix4` to `glam::Mat4`; `Matrix4` appears in
  neither `pipelines/` nor `replay/`, and in `record/batches/` only the image recorder names it.
- **A caller-owned frame.** `FramePainter` reaches benches and the warm-path allocation test only
  through `testing`. Such a caller checks `begin_frame`, may flush with `render_to_view` several
  times, and calls `finish_frame` once after its last submission or discarded encoder. The frame
  owns the device domain's submission scope until then, a nested begin is refused, and child
  painters reset inside their owner's scope. Admission checks the 64-submission backlog of prior
  work before the scope opens; a recoverable failure publishes retry debt to the runtime
  ([ADR-0101](../../docs/adr/ADR-0101-transient-render-failure-retains-frame-demand.md)), and an
  impossible footprint stays terminal.

## Ownership and threads

The engine runs on the render thread. Up to eight threads build a window's pipelines ahead of its frames and
end when none is left (ADR-0513 §4), one asks for a lost device's replacement
(ADR-0305 §8), and the encode worker records 3D scenes (ADR-0432).

| Site | Type | Ownership |
|---|---|---|
| `GpuContext::domain` | `Arc<DeviceDomain>` over wgpu's `Device` and `Queue` | Shared with the painter, the blit and the warm-up's threads |
| `GpuContext::painter` | `Option<Box<FramePainter>>` | Owned; every slot records and replays with it, one at a time |
| `GpuContext::slots` | `SlotTable` of `SlotRecord`s, indexed by the owner's `SlotId` | Owned. A record holds the slot's target, kept external textures, frame GPU timer and unread counters, reached only under the id's generation. A detach takes the record out, drops its target first and runs every later step when one unwinds, resuming the first panic at the end (`a_detach_that_unwinds_has_released_the_slots_surface`) |
| `GpuContext::_one_mutator` | `PhantomData<Cell<()>>` | Makes `GpuContext: !Sync` by declaration, asserted beside `GpuContext: Send` |
| `WindowSlot::lease` | `SurfaceLease<HeldSurface>` | Owned; keeps the target alive while the surface exists and drops the surface first. A released lease never gets a surface back: a restored one arrives in its own lease from the owner's `SurfaceFactory` |
| `WindowSlot::layers` | `Option<LayeredChains>` | Owned; the surface a window composed of layers shows until the first present through the one in the lease, and the unconfigured one made on the window itself (ADR-0500) |
| `GlyphAtlas::_one_mutator` | `PhantomData<Cell<()>>` | Makes the glyph atlas `!Sync` by declaration; `TextAtlas` is pinned `Send` and not `Sync` beside it, and `TextureAtlas` likewise (it is `!Sync` through its `IdMint`), so one thread uses each atlas at a time (ADR-0091 §4) |
| `TexturePool` | an `Arc` of a `CrossThreadMutex` of the idle textures and the bytes lent | Owned by the painter and shared with the `PooledTexture`s it lent: each puts its texture back as it drops, on an error and an unwind too. The lock is held for bookkeeping alone, by the thread that draws; textures are created and destroyed outside it, those the memory pass evicts excepted |
| `GpuContext::requested` | `Option<DeviceWorker<…>>` over an `mpsc::Receiver` | The worker hands its device, or its panic, over once and is not joined, so a hung driver holds no owner; dropping the request leaves the worker to drop a device nobody takes |
| `GpuContext::warmup` | `Option<PipelineWarmup>` over an `Arc` of its queue (`CrossThreadMutex`, `CrossThreadCondvar`) | The context orders what a slot's frames can ask for, at its attach and with each frame, and the threads take one entry at a time and ask a `PipelineSet` of their own for it, which leaves the pipeline in the device's table: nothing is handed over. The queue's lock is held for a look at the lists, never while a pipeline is built. A dropped warm-up empties the queue and joins its threads, so no build outlives the device and none starts for a context that has gone. A panic in a build costs that entry. Where the system refused every thread, and on wasm32, `GpuContext::step_warmup` takes entries of the same queue on the caller's thread, in budgeted calls (ADR-0456 §4) |
| `GpuContext::programs` | `ProgramTable`: an `Arc` over a `CrossThreadMutex` of the list, at most `MAX_REGISTERED_PROGRAMS`, and what the device built of it, with an atomic version | One table for the context, the painter's sets and the warm-up's threads. A pipeline is found by the target's format and the program's key; a set keeps the handles it found and drops them when the version moved. A key the list no longer asks for goes at once, the rest stay through a trim; a rebuilt device starts with the same list and nothing built (ADR-0513 §5) |
| `GpuContext::pipeline_store` | `Option<PipelineStore>` | What is kept between runs: the driver's cache on Vulkan, the bytecode of the shaders on Direct3D 12 (ADR-0519), nothing elsewhere. Every pipeline is created with it by `PipelineDevice`, the one caller of wgpu's method (ADR-0456 §5). The warm-up saves it after the likely pipelines, after each 64 and when nothing is left. A rebuilt device keeps the bytecode as it is, and has its driver's cache reseeded from the last valid payload when the adapter key matches, starting cold only on an adapter change or corruption invalidation. `Storage::publish` writes on the store's threads, so no save waits on disk on the frame path |
| `DeviceDomain::pipeline_table` | `PipelineTable`: shaders by source text, bind group layouts by entries, pipeline layouts by groups, each made with the first pipeline over it, and pipelines by state, each an `Interned` table behind a `CrossThreadMutex` | Shared by the warm-up's threads, the painters' pipeline sets and the presentation blit, so each object is made once a device, whoever asks first (ADR-0513 §1). A lock is held for a lookup, never while something is built: a thread waits for the one object it asked for (`BuiltOnce`). What the device refused is not kept. A set keeps the handles it found, so a warm frame takes no lock; an application's program is outside, in `GpuContext::programs` or the painter's bounded cache |
| `RasterExecutor` shared state | a mutex per `SlotInbox`; in `SharedState` a mutex for the device record and one for the held failure, a `Doorbell` (two mutexes and a condvar), atomics, and the bounded `crossbeam_channel` lifecycle queue (`LIFECYCLE_CAPACITY`) | The mutexes are held only to swap values and nothing that can run user code runs under them; the executor only `try_recv`s the queue |

- **Seven production `unsafe` sites under `deny(unsafe_code)`, each with its own `expect`.**
  `pipelines::store::create_cache` builds the driver's pipeline cache only from the store's
  envelope, which names the adapter's `pipeline_cache_key` and carries an `FxHasher` digest, so a
  torn or foreign value never reaches wgpu (`GpuContext::load_pipeline_cache` passes the contract
  on as an `unsafe fn`); `device::bytecode` (Windows) calls the system's shader compiler
  (`bytecode::fxc`) and hands wgpu what it answered, in this run or, from the same envelope, in an
  earlier one (`Stages::modules`, ADR-0519); `surface::layers::surface_on` (Windows) makes a surface from the
  composition handle a `LayerSurface` owns, which the surface is dropped before (ADR-0500);
  `surface::swap_chain::dxgi_frame_statistics` (Windows) reads DXGI
  statistics through `Surface::as_hal`, and `surface::swap_chain::dxgi_room` duplicates the swap
  chain's waitable object there for the host (ADR-0495); neither destroys anything;
  `resources::external_textures::import`
  imports a producer's memory through wgpu's hal (ADR-0444). There is no manual `Send` or `Sync`
  impl. `deny`, not `forbid`, because `wgsl_bindgen`'s wrappers declare an unused
  `unsafe fn from_raw`.
- **A headless renderer is its own context.** A re-entrant `&self` call on one
  `HeadlessRenderer` fails at once with `FrameAlreadyActive`, distinct from GPU backpressure, and
  two renderers own independent contexts (`twin_renderers_tear_down_without_blocking`).
- **The crate is flat**: no `wgpu` module and no feature that selects a backend. `RasterBackend`
  is a GPU-free test seam for the application frame loop, not a plugin point: `GpuContext`
  implements it, `ScriptedSlots` drives the
  executor and flui-app's raster host without a GPU, and its `Box<dyn RasterBackend>` impl is the
  one `dyn` on the frame path, called once per slot operation.

## The raster executor and its slots

### Frames

- **One draw for every request.** A frame, a tick of a tracked scene and a scene lent to
  `RasterExecutor::render_immediate` go through `draw` in `executor/draw.rs`, which contains the
  call, leaves the slot owing a full repaint unless the draw was shown, and counts a draw that
  panicked as a painter reset (ADR-0305 §7). A frame rejected on a stale generation or hidden
  owes one too; a superseded frame's region folds into the frame that replaced it
  (`latest_frame_wins_and_superseded_damage_folds_into_the_survivor`), and the debt is cleared
  only when a frame or tick is presented.
- **One sequence for every slot frame.** Every frame the context draws (a window's frame and
  tick, a scene lent to a window, an offscreen slot's frame and tick, a headless capture) runs
  `GpuContext::draw_slot`: a lost device, a slot not attached and a draw the slot does not take
  are refused before any work; the ledger refuses before any texture write; the uploads and the
  setup of the painter and the blitter run under an error window of their own (`prepare_frame`);
  the draw begins on the memory ledger (`begin_draw`) under the same containment as the
  painter's checkout; the slot draws through its `FrameProtocol::run`, whose cleanup finishes the
  painter's frame on every exit; the draw closes its memory once (`close_draw_memory`), which a
  frame that ended before its content leaves to it; and each exit leaves the context alike for
  every kind of draw: a frame that unwound drops its kept recordings in that cleanup, and the
  next report counts them, and a painter let go hands on a ledger that charges none of its
  holders
  (`every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path`,
  `a_slot_with_nothing_to_draw_into_answers_before_any_work`). An offscreen slot's plan is always
  `FramePlan::Direct`; its damage owed across frames, a failed frame's `Full(DamageOff)`
  included, is paid only by a frame that commits
  (`an_offscreen_slot_owes_a_failed_frames_damage_off_until_a_frame_commits`); its frame serves
  the ordinary fonts as a window's does
  (`an_offscreen_frame_after_a_lent_scene_draws_with_the_ordinary_fonts`). A capture owes its
  whole target, samples tracks at rest, is not timed and may replay kept recordings
  (`a_capture_replays_kept_recordings_samples_tracks_at_rest_and_is_untimed`).
- **The raster side owes what its tracker holds.** A slot's `DamageTracker` holds the
  rectangles and the full repaint (`Option<FullReason>`) its next frame must draw; planning a
  frame reads it. A frame takes the debt out as an `OwedDamage` and pays it only once the frame
  is shown; dropped unpaid (a fault, a refusal, an unwind, a surface that took no present) it
  gives the debt back as a full repaint with its reason, and a mark made while the frame ran
  stays owed to the next one (`a_mark_made_while_a_frame_runs_is_owed_to_the_next_frame`,
  `an_uncommitted_frame_gives_its_debt_back_in_full`; ADR-0460 §3).
- **A frame learns of the GPU errors its own work raised.** `DeviceDomain` installs the device's
  uncaptured-error handler, `device::frame_errors::FrameErrors`, and every frame's submission
  scope opens its window: the first error wgpu raises on the frame's thread while it is open is
  kept, and the frame reads it after its last submit and before it commits
  (`a_refused_call_fails_the_frame_only_on_the_frames_thread`). A frame with a fault
  commits nothing, drops its retained target, presents nothing, lets the painter and
  the slot's external textures go (and, out of memory, reclaims as under `Critical` pressure),
  and returns `Error::Gpu`; an unwound frame's fault, and one read before its cleanup panicked,
  is kept for the executor (`RasterBackend::take_unwound_fault`). A slot's uploads and painter
  setup run under a window of their own (`GpuContext::prepare_frame`,
  `an_upload_the_device_refuses_fails_its_frame_on_each_path`,
  `a_painter_setup_the_device_refuses_fails_the_window_frame`; ADR-0460 §1). A device has one
  domain: a second one made on it takes the handler, and the first refuses its frames with
  `Error::GpuErrorHandlerReplaced`. Metal's command-buffer execution errors and browser WebGPU's
  reach no frame (`FaultReach::Unobserved`).
- **A failed frame leaves no painter state.** The content step (`FrameSteps::content`) returns a
  `Result`; on error the painter's end-of-frame maintenance runs before the error propagates. A
  panic in the backend settles `FrameStatus::Retry` and leaves the slot owing a full repaint;
  with a GPU fault captured before it, the fault decides the status and the panic stays the
  slot's held failure.
- **A zero-sized resize mints nothing.** A `SlotChange::Size` with a side of zero answers
  `SendOutcome::Unconfigured`, and the caller keeps its last `SurfaceGeneration`: a window
  minimised to zero is a pause.
- **The raster seam's outcome enums are closed.** `PresentOutcome`, `SendOutcome` and
  `FrameStatus` carry `#[expect(clippy::exhaustive_enums, reason = "…")]` instead of
  `#[non_exhaustive]` (ADR-0068 §2): the executor and flui-app's raster host match them, and a
  new variant must
  stop compiling there rather than fall into a default that drops owed work.
- **A frame's report.** The painter every slot shares keeps one `PainterReports` per context.
  `SlotReport::of` decides what a slot's frame reports, for every frame `GpuContext::draw_slot`
  runs and the crate's retained capture alike: a committed frame whose counters the executor delivers
  (`PresentOutcome::delivers_counters`) reports the difference since the last report and moves
  the baseline; a skipped frame reports zero and leaves it
  (`a_skipped_frame_leaves_the_painters_work_to_the_next_report`); a failed or unwound frame, an
  unshown re-present and a lent scene report nothing. A painter an unwound frame tears down hands
  its counts over first, and a rebuild starts the record again. A re-present after a suboptimal
  present is a second pass of the same frame (`FrameProtocol::begin_frame`).
- **GPU time.** Where the device has `TIMESTAMP_QUERY`, a slot's `GpuTimestamps` lends each
  frame's encoder an entry of a ring of three, and every render pass the encoder begins stamps its
  begin and its end. The frame's time runs from the earliest begin to the latest end, and is absent
  when a stamp it rests on is missing (ADR-0516; `every_pass_of_a_timed_frame_carries_a_pair`,
  `a_frames_time_is_the_span_of_its_stamps`). The stamps are resolved in a command
  buffer after the frame's and copied in another of the same submission, read back at
  the slot's next frame and handed over by `RasterSender::drain_gpu_times` (ADR-0388,
  ADR-0459 §1; `a_slot_frame_is_timed_on_the_gpu_under_its_epoch`,
  `a_frames_resolve_and_copy_follow_its_work_in_buffers_of_their_own`). An entry is free,
  encoded or submitted, and only an admitted submission makes it submitted: a frame that never
  submits returns it (`frames_that_never_submit_give_their_entries_back`,
  `a_submission_the_domain_refuses_returns_its_entry`). A pass begun by
  `FrameEncoder::begin_named_pass` is a pass scope: while the `testing` kit (`arm_pass_scopes`) or a
  Tracy viewer arms them, a readback delivers the times of the frame's named passes,
  only under the arm it was encoded in
  (`a_readback_of_an_earlier_arm_delivers_no_pass_scopes`).
- **Phases.** `GpuContext::draw_slot` makes a `PhaseClock` for each draw, the frame's steps add
  to it (`plan`, `record`, `lower`, `replay`, `blit`, `overlay`, `submit`, `present`), and the delivered
  counters take it as `RasterCounters::phases`, where a step a frame did not run is `NotRun`
  (ADR-0459 §2; `a_window_frame_reports_the_phases_it_ran`,
  `a_lent_frames_phases_do_not_reach_the_next_report`). Each step
  is an `info` span on `flui.raster` inside a `frame` span naming the slot.
- **Debug overlays.** When a slot's `DebugOverlays` (`DAMAGE`, `RECORDED`, `LAYER_BOUNDS`) is
  non-empty, `FramePainter` collects the recorded chunk footprints and composited offscreen layer
  bounds during the walk, and `SurfaceBlitter::encode_debug_overlay` draws the active marks in one
  isolated untallied pass (`FrameEncoder::encode_isolated_untallied_pass` and
  `FrameEncoder::push_trailing_untallied`) after `GpuTimestamps::close_frame`
  into the presented or read-back image in its `OutputEncoding`, never into `RetainedTarget`
  (ADR-0459 §4; `debug_overlays_leave_frame_damage_gpu_work_retained_target_and_pass_scopes_unchanged`,
  `overlay_draws_on_an_hdr_and_a_non_working_format_target`). Any failure in the overlay pass logs
  `debug_overlay_dropped` on `flui.gpu` and drops only the overlay
  (`an_overlay_that_fails_to_draw_drops_the_overlay_not_the_frame`), and `DamageTracker` holds the
  rectangles drawn onto the surface as owed until a shown present covers them
  (`owed_overlay_rectangles_persist_across_not_shown_and_expand_past_region_max`).
- **GPU work is counted at one seam.** Every render pass, bind, draw, copy and clip mask is
  tallied into `GpuWork` through `FrameEncoder` and `CountedPass`; `begin_render_pass` and
  `copy_texture_to_texture` are disallowed methods (`clippy.toml`), and the timestamp ring's resolve
  and post-composition debug overlays go through `FrameEncoder::untallied` and
  `FrameEncoder::encode_isolated_untallied_pass`. A pass that resolves a four-sample attachment ends with
  its scissor over the whole attachment (`CountedPass`'s `Drop`): wgpu's GLES backend resolves
  with a blit under the pass's last scissor, so a pass whose last draw was clipped would
  resolve only the clip (`a_resolving_pass_ends_with_its_scissor_over_the_attachment`).
- **Debug groups.** A capture in RenderDoc, PIX or Xcode shows a frame as a tree: `FLUI Frame`,
  inside it a group per replayed item named for its pass kind (`FLUI Segment`, `FLUI Layer
  <blend>`, `FLUI Filter`, `FLUI Backdrop`, `FLUI Advanced Blend <blend>`, `FLUI Path Shadow`,
  `FLUI Shader Fill`, `FLUI 3D Scene`), nested as layers nest, with `FLUI Clip
  Mask`, `FLUI Mipmaps`, `FLUI Present` and the encode worker's `FLUI 3D Scene Passes` around their
  passes. Groups open only through `FrameEncoder::with_debug_group` and `open_group`/`close_group`,
  which close on every exit; a split closes them in the finished buffer and opens them again in
  the next, and `finish` closes any a caught panic left open
  (`a_replay_that_fails_inside_its_groups_leaves_none_open`,
  `a_split_closes_open_groups_and_reopens_them_in_the_next_buffer`). wgpu 31 copies each group's
  name and emits it on every backend whether or not a tool is attached, so groups are encoded
  only with `debug_assertions` or the `debug-groups` feature (`frame::debug_group::ENABLED`); a
  release build without the feature encodes none.

### Ticks of a moving scene

[ADR-0439 §3](../../docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md),
[ADR-0530](../../docs/adr/ADR-0530-a-tick-redraws-where-its-tracks-stood-and-where-they-stand.md):
`RasterBackend::render` takes the time a scene's tracks are sampled at, which the painter holds
for the frame (`FramePainter::sample_tracks_at`); `open_transform_layer` lowers
`TransformLayer::sample` and an opacity layer `composite_at` at it. A reader that names no time (the
headless renderer, a lent scene) samples at `TrackTime::REST`.

A frame with a cadence and a track is drawn at its own time in an owner's own turn, and in a raster
thread's at the tick `TrackCadence::tick_drawn_at` names for the executor's clock: the frame's own time
until the refresh it is seen at. While a track moves, the slot keeps the frame (`executor/tracks.rs`,
`TrackedScene`) and draws it again with no damage of the owner's, writing no settlement:
`RasterExecutor::step`, a raster thread's turn, at each newer tick, and `step_with(Ticks::InFrame)`, an
owner's own turn, at the time of a frame of the window's that drew no scene. The kept frame is dropped
when the last track settles, when the owner's next frame is taken, and when the ticks are cut: a tick
cannot be drawn, or the slot is hidden, configured again or lets its painter go. The owner is told of a
cut (`RasterSender::take_tracks_cut`), and its next frame draws the same tracks.

`FrameProtocol` holds the time the tracks stand at in the image its owed damage is counted from, and
`include_tracks` adds what they changed since (`SceneVersion::track_damage`) before every plan. No other
part of the engine knows that time. Tests:
`tests/tracks.rs`, `a_track_tick_allocates_nothing`,
`a_tracked_layer_is_drawn_at_its_tracks_value_at_the_sampled_time`,
`a_tick_over_the_retained_image_draws_what_a_full_frame_does`.

### Device loss and rebuild

The executor keeps one `DeviceRebuilds` (`Healthy`, `Rebuilding`, `GivenUp`) and publishes the
`DeviceHealth` it derives; rebuilds back off on the executor's clock up to `REBUILD_CAP` and are
given up after `REBUILD_ATTEMPTS_AT_CAP` failures at the cap
([ADR-0267](../../docs/adr/ADR-0267-a-lost-gpu-device-is-rebuilt-on-a-backoff-and-given-up.md)).
While the device is lost every frame settles `FrameStatus::DeviceLost`. A rebuild uploads each
slot's external textures again on the new device (`SlotRecord::leave_device` keeps their images
and drops the slot's kept 3D scene images, `a_new_device_drops_the_kept_images`), replaces the pipeline store with a cold cache and restarts the painter's reports.

### Memory ledger

One `resources::memory::MemoryLedger`, a plain value of `GpuResources`, counts every byte the
engine keeps
([ADR-0461](../../docs/adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)).
Each holder the painter owns (the layer texture, buffer and uniform pools, the image cache, the
glyph atlas, the recording and path caches, the colour LUTs, the 3D caches, the early-Z
attachments) keeps a running count of its bytes by class, changed where it makes or drops an
entry, and reports it when the ledger measures; what it drops retires until the last submission
completes. One holder the painter does not own: each window slot keeps its still 3D scenes'
images (`SceneImageCache`, ADR-0473), and the GPU context lends every slot's cache to the
painter's `SceneImageHolder` for each draw and memory pass and takes them back on every exit
(`gpu_context/scene_images.rs`). With no painter, after a frame that faulted or unwound, the
ledger the torn painter left reads the slots' caches in place (`UnlentCaches`), so
`GpuContext::memory` counts them and a `Critical` give-back releases them
(`a_torn_painter_leaves_the_kept_images_counted_and_reclaimable`). Each window's single retained target and the offscreen slots' targets are `Charge`
tokens, handed back through the ledger, retired until the submission that may read their object
completes, never released on drop. The classes are pinned (lent to the open frame), cache,
transient and retained, and the budget bounds all four: the larger of the floor of the device's
kind (`BudgetFloor`: 128, 256 or 512 MiB) and twelve images
of each shown window, or `GpuContext::set_memory_budget`. Eviction takes only cache and
transient; a draw that cannot fit without its own entries runs over and reports
`EngineMemory::overrun`, and past the hard limit (four budgets, counted from 256 MiB on every kind of
device) a frame's foreground attachments are refused with
`PreparedResourceLimit`.

- **One clock.** `DrawTick` advances once per executor turn that draws
  (`RasterBackend::begin_turn`), per frame otherwise; entries record the tick of their last use,
  and ages are in ticks: 120 for idle layer textures, the uniform ring, cached paths and kept 3D
  scene images (`an_idle_image_ages_out_and_one_in_use_stays`), 60 for the 3D scenes'
  attachments (`the_slots_one_turn_draws_share_one_draw_tick`). In a turn the memory
  pass runs once, at `RasterBackend::end_turn`, after every window drew
  (`a_turns_memory_pass_runs_once_every_slot_has_drawn`, `an_executor_turn_runs_the_memory_pass`);
  a window frame that ends with no damage still closes its frame's memory
  (`a_window_whose_frames_end_with_no_damage_still_ages_its_entries`).
- **One order.** `memory::evict_to` evicts transient before cache, the oldest tick first, never
  what the current tick used, nor what a holder spares from a frame's budget (`MemoryHolder::spares`:
  a glyph tile read in the last 120 draws), which a host's notice takes all the same
  (`memory::evict_under_pressure`), across every holder; it runs in `FramePainter::memory_pass` and at
  each chunk boundary (`FramePainter::hold_budget`,
  `the_chunk_hold_evicts_earlier_draws_across_holders_and_keeps_the_frames_paths`).
- **What follows an eviction.** An eviction tells no other holder: a kept recording over an
  evicted image or a glyph tile that went misses at its next splice by the generation it holds
  (ADR-0461 §3, ADR-0511 §4), and
  the others stay (`an_image_animated_over_a_full_budget_keeps_the_other_recordings`). The
  replay's image bind groups whose placement went are dropped in the same pass
  (`FramePainter::follow_eviction`,
  `an_evicted_images_bind_group_does_not_keep_its_texture_alive`).
- **A torn painter.** A painter a panic or a refused frame lets go hands on
  `MemoryLedger::survivor`, which the context sweeps until the next painter takes it
  (`a_failed_or_unwound_frame_leaves_only_what_is_still_held`).
- **Reports.** `RasterCounters::memory` carries a frame's `EngineMemory`, a skipped frame's
  included; `GpuContext::memory()` and `HeadlessRenderer::memory()` read the ledger between
  frames (`critical_is_read_from_the_ledger_not_from_the_next_frames_counters`).

### Idle and memory release

Three triggers release memory between frames, each on the executor's mutator, each an eviction
of the ledger with a target:

| Trigger | Call | What goes |
|---------|------|-----------|
| A memory-pressure notice, coalesced to the strongest level and applied before the next frame (ADR-0305) | `RasterBackend::reclaim(level)` | `Moderate`: the transient class, and the cache class down to half the budget, oldest first, what the last draw used kept. `Critical`: the transient and cache classes whole, the glyph atlas, the pipelines of fragment programs nobody registered, batch and segment scratch, clip masks, and the blit's bind groups and pipelines. The painter's built-in pipelines, the pipelines of registered programs (ADR-0456 §1), the external textures and a shown window's single retained target stay (ADR-0464 §1); a hidden window released its retained image when it was hidden |
| No slot is shown | `FramePainter::release_transient`, from `GpuContext::set_visibility` and `detach` | The transient class: pooled buffers and uniform rings, idle layer targets, the idle multisample attachments, early-Z and 3D attachments, the frame graph's and replay's transients, batch and segment scratch |
| No slot drew for `IDLE_RECLAIM_AFTER` on the executor's clock | `RasterBackend::reclaim_transient`, once per idle stretch (`executor/idle.rs`) | The same transient class; each shown window keeps its single retained image (ADR-0464 §1) |

- **The transient release keeps what a frame would rebuild**: recordings, the glyph atlas, the
  pipelines, the image textures and the clip masks, so the next frame refills the pools and records
  nothing again (`an_idle_reclaim_empties_the_transient_pools_and_the_next_frame_replays`). The idle trigger is
  not a `Moderate` reclaim, which may evict images and so make the recordings over them record
  again, making a caret blink after an idle stretch record and upload what the scene draws.
- **A draw is one that reached the painter** (`Drawn::painted`): shown, panicked, or refused with
  its surface kept. A frame of a hidden slot or one the surface turned away is none
  (`a_draw_counts_toward_the_idle_release_only_when_it_reached_the_painter`).
- **The release is owed once.** `RasterExecutor` holds `Idle::Since` the last draw or
  `Released`. A turn at or past the deadline marks the release taken and then asks for it, so a
  release that panics is not asked again; an executor starts released and a released one reads
  no clock. `RasterExecutor::idle_release_at` answers the deadline: a raster thread waits for it
  with its rebuild and next tick, and an inline owner folds it into its turn deadline
  (`AppRuntime::turn_deadline`, `RasterHost::release_idle` in flui-app) without asking a window
  for a frame. Tests:
  `a_slot_that_draws_nothing_for_the_idle_time_gives_the_transient_pools_back_once`,
  `a_tick_drawn_holds_the_idle_release_off`,
  `a_raster_thread_gives_its_transient_pools_back_once_its_slots_stand_idle`,
  `an_inline_executors_idle_release_is_the_owners_turns_and_no_frames`,
  `the_owners_turn_at_the_idle_release_gives_the_pools_back`.
- **Tick-aged pools.** A pooled texture idle for `IDLE_EVICTION_DRAWS` draws, and a cached path
  unused as long, are evicted. The offscreen texture pool keeps the most recently returned
  allocations and evicts the oldest when full, so a resized working set replaces the old
  dimensions (`offscreen_pool_reuses_a_resized_working_set`); returning an allocation never
  touches a texture a submitted command references. A clip mask goes back to it at the end of the
  ninth draw in a row without a use (`replay::clip_mask::kept`, ADR-0499 §6).
- **The image texture cache evicts by age, under the budget.** The ledger's order drops the
  textures the oldest draws used first; a texture the current draw used is never dropped, an
  atlas entry gives its slot back to its page, and a page goes with its last entry.

- **One recency list.** The path cache, the recording cache and its candidates each order their
  entries in a `resources::recency::RecencyList`: a use, an eviction and a removal by place are
  O(1). A glyph page has at most 64 tiles, each with its stamp, and needs none. A free buffer of
  the buffer pool needs none either: a bucket's buffers are taken from the front, so the last free
  one is the least recently used
  (`eviction_takes_the_least_recently_used_free_buffer_first`).

## Recording and replay

### The record/replay boundary

Two IRs sit in a producer/consumer chain
([ADR-0006](../../docs/adr/ADR-0006-c-ir-record-replay-seam.md)):

| Level | Types | Written by | Read by |
|---|---|---|---|
| Scene IR | `flui_painting::DisplayList`, `DrawCommand { transform, op: DrawOp }` | the widget tree's `Canvas` | `LayerDispatcher` |
| Command IR | `record::command_ir::{DrawSegment, DrawItem}` | `DrawBatcher` (`record/batches/`) | `GpuReplay::submit` (`replay/`) |

- **Order is the compositing order.** Recording appends typed `DrawRun` ranges in painter order,
  and items replay in recorded order through one loop (`replay/items.rs`). `RecordTarget::seal`
  consumes the mutable segment into a `SealedSegment`, and once the frame is recorded
  `SegmentPool::join_runs` joins each run with the last of its kind where one of the two meets no run
  drawn between them (`record/run_order.rs`, ADR-0488), whatever clips their draws carry and
  whichever pass draws them (ADR-0510). In a run of paths the copies of one shape are then
  brought together where a copy meets nothing drawn since the last one, so that rows of the same
  icons are a draw an icon (`record/run_order/copies.rs`). A join waits for the end of the recording because a list
  that faults cuts a sealed segment back to the runs it held where the list began. Nested filters,
  opacity and advanced shapes carry the same read-only boundary. Gradient tables and viewport
  uniforms are immutable per encoded flush, and buffer-pool slots stay distinct until the frame's
  encoders are submitted or discarded.
- **Adjacent geometry shares a pass.** Tessellated and instanced runs replay in the sealed order in
  one pass on one attachment; texture runs and portable destination-reading coverage end a pass. A fill by
  an image shader or a fragment program is a run too, drawn in a pass of one sample beside the others
  (`FillPass`, [ADR-0524](../../docs/adr/ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md);
  `fills_between_boxes_share_a_pass_read_the_clip_in_place_and_keep_their_groups`).
  A tessellated run invalidates the quad state cache, so the next quad restores its inputs,
  pipeline, bindings and scissor (`tess_merge_preserves_order_and_clip_boundaries`). Adjacent
  tessellated geometry merges only when pipeline, scissor, resolved clip and contiguous index
  ranges match; a draw between two paths that the second one meets keeps them apart.
- **One recording budget per frame.** `RecordingBudget` bounds arena capacity and live elements.
  The segment owns it: `RecordTarget::seal` hands it to the successor from
  `SegmentPool::successor`, and an isolated segment hands its charges and first failure back to
  the parent on every exit (`DrawSegment::record_sibling`, `try_record_sibling`). Admission
  precedes growth, and the first failure of the frame's own stays latched until the next frame;
  a fault of the list or effect being recorded goes to its scope's slot instead and leaves that
  list or layer out (ADR-0463 §2). It excludes
  allocator slack, `DrawItem` metadata, Lyon output and caches. `DeviceDomain` separately admits
  prepared GPU payloads and keeps submission charges until completion; neither is a process or
  VRAM limit.
- **A frame owns one ordered submission.** `FrameProtocol` records clears, content and
  presentation into one frame-owned encoder and submits once; clears precede replay's destination
  reads. Prepared charges and external leases transfer together, `RetainedTarget` clears `valid`
  immediately before submission and restores it only after the error-scope verdict holds no fault
  (ADR-0464 §1, §2), and frame-local pools reset only after the encoder is submitted or discarded.
  A cleanup guard runs painter maintenance once on success, error or unwind
  (`retained_frame_submits_once_and_recovers_without_changing_committed_pixels`,
  `a_retained_frame_makes_one_submission_whatever_its_content`).
- **Replay restores attachment state** on success and refusal, and the frame boundary resets it
  after a contained unwind.

### The recording cache

`RecordingCache` (`record/cache.rs`, ADR-0304 §9) keeps the recording of a chunk so an unchanged
chunk replays it instead of recording again.

- **Admission.** A chunk is captured on the second frame that draws it under one key: a chunk
  drawn once, a first frame and content that changes each frame are never copied
  (`a_chunk_drawn_once_is_not_captured`). Until then its key is a candidate
  (`record/cache/admission.rs`), at most `CANDIDATES`, in a `RecencyList` found through a
  `TalliedMap`. A full table displaces the least recently drawn candidate when that one was drawn
  on an earlier frame, and a frame's end ages out up to `AGED_PER_FRAME` candidates
  (`the_candidate_table_stays_bounded`, `stable_keys_are_admitted_under_churn`).
- **What is kept.** A chunk that stayed one fragment of the open segment: no external texture,
  no draw item, layer or clip of its own, every glyph placed, recorded under a finite affine
  transform whose translation is below `TRANSLATION_LIMIT` (2²³).
- **The key.** `RecordingKey` holds the chunk's `ContentVersion`, `RasterKey` (the linear part
  and the fraction of the translation), `AmbientKey` (the target size, and whether text is recorded with stripes) and the painter's
  `ResourceEpoch`. The scissor, SDF clip, clip chain and opacity the chunk enters under are not
  in it (ADR-0306 §2). The whole pixels of the translation are the recording's `PixelOrigin`: a
  chunk moved by whole device pixels hits, and the splice shifts every device position it holds
  (`record/pixel_shift.rs`, one exhaustive destructure per instance type). A translation on a
  dyadic grid keeps its fraction's bits at every magnitude below 2²³; another fraction may record
  again as the translation crosses a power of two.
- **Text in a recording** is placed from the `PixelFrame`'s whole pixels plus the rest frame's
  fraction (`ShapedRun::placed_glyphs`), the bits the key holds, so a replay places the glyphs a
  fresh recording would. A captured chunk culls no glyph (`GlyphCull::None`).
- **The splice** gives the recording the entry's clip chain, scissor and SDF clip, drops glyphs
  wholly outside the entry scissor by the recording rule (`batches::outside_scissor`), rebases
  arena offsets, runs the merge rules at its seams, skips the glyph pass when the scissor holds
  the recording's `GridExtent`, gives each run the box of what it draws, moved and cut with it, so
  sealing measures only the runs with a draw recorded in the frame and those of a recording moved
  2^20 pixels from the origin (ADR-0488), and charges the frame's `RecordingBudget`. One recording
  serves a chunk scrolled under a fixed clip
  (`scroll_one_row_under_fixed_clip`) and one drawn under two clips
  (`a_chunk_under_two_clips_draws_each_from_one_recording`).
- **Invalidation.** A recording holds the generation of each image it placed (ADR-0461 §3) and of
  each tile its glyphs lie on (ADR-0511 §4). A hit checks each and marks it used
  (`GlyphAtlas::retain`, `TextureCache::retain`). An image evicted or placed again, or a tile that
  went or moved on its page, is a miss, and the recording is made again
  (`a_recording_over_an_image_placed_again_records_again_and_draws_it`,
  `a_recording_is_kept_until_its_tile_goes_or_moves`). So is a recording with a stroke that took a
  depth step, or none, by how the clip cut pixels (ADR-0481 §1), where the clip it is entered
  under cuts them otherwise (`a_stroke_is_recorded_again_where_its_clip_begins_to_cut_pixels`).
  Such a chunk drawn under both kinds of clip in one frame is recorded each time the kind changes.
  The epoch is one per font source: a plugin loaded again drops the recordings of its own, and a
  raster panic (ADR-0304 §10) drops every one. The target format is not an input: no recording
  names a pipeline. An admitted capture that is refused starts its key over.
- **Eviction.** The memory ledger's order evicts entries least recently rastered first, and
  entries past `PER_CONTENT` per chunk go at once, from a `RecencyList` indexed by content version, lineage, chunk
  slot and node,
  each a `TalliedMap` that counts every entry they touch in a test build; an eviction touches only
  what it evicts (`a_cache_over_its_budget_looks_only_at_what_each_frame_evicts`,
  `an_eviction_looks_only_at_the_recordings_it_evicts`). An entry is charged its recording's
  capacity, its list node and one place in each index; an emptied cache lets all of that room
  go (`a_cache_emptied_lets_its_room_go`). A repainted chunk evicts the version it replaced on
  admission, a chunk slot removed from its node evicts on the node's sync, and a node gone from
  the scene evicts through `RecordingCache::evict_retired_nodes`.
- **Lineages.** A content version compares equal only within its lineage. Once no target draws a
  lineage (`DrawnLineages`), its entries drop that frame through the lineage index
  (`a_lineage_no_target_draws_drops_its_recordings`,
  `a_slot_that_draws_another_owners_version_drops_the_first_owners_recordings`,
  `a_renderer_frame_of_another_owners_version_drops_the_first_owners_recordings`). A context's
  slots, a headless renderer's offscreen slots included, note their lineage in the context.
- **A `Full(DamageOff)` frame does not read the cache.**

### External textures

- **The Scene IR names logical `TextureId`s.** Lowering an external draw captures an immutable
  lease of the allocation (view, validated interpretation, weak device-domain owner); replacing
  or unregistering the id cannot redirect a recorded draw, and producer writes to the same
  allocation stay visible. Command IR carries cloneable leases but no `PooledTexture`; managed
  submission transfers the leases and their charges to GPU completion, and `finish_frame` is not
  evidence of completion.
- **Registration** admits one-layer 2D, single-sample, bindable `Rgba8Unorm` or `Bgra8Unorm`
  allocations, viewing mip zero. A duplicate or incompatible replacement returns a typed error
  before view creation and keeps the old entry. Raw imports are trusted: wgpu exposes no
  provenance or destroyed-state query.
- **Each slot keeps its own textures**, since each presentation mints its own `TextureId`s,
  uploaded only when the slot draws and lent to the painter for its frame. A frame that wrote and
  submitted nothing flushes the writes, because `write_texture` holds staging memory until a
  submission.
- **A producer's surface** ([ADR-0444]) is imported as textures of the slot's device
  (`resources/external_textures/import.rs`), and the allocation holds its `SurfaceAccess`,
  declared after the planes so the textures drop first. The producer's `ended` callback runs when
  the last lease drops: after every submission that sampled the surface, or at once for a surface
  replaced or refused before a frame drew it. A slot that imports writes nothing to the queue
  (`KeptTextures::prepare` answers `false`). A two-plane Y'CbCr surface draws through one
  pipeline (`pipelines/external_yuv.rs`, `shaders/texture_yuv.wgsl`), an entry of the
  warm-up list, converting its matrix, primaries (`Bt601`, `Bt709`, `Bt2020`) and transfer
  function (`Sdr`, `Pq`, `Hlg`) into the extended-range sRGB working space for the frame's
  headroom (`p010_bt2020_pq_and_hlg_planes_render_to_hdr_and_sdr_targets`).
- **Shader-mask captures** borrow their parent's registry only while lowering the child subtree
  (`surface_selection_and_layer_compositing_read_back_as_specified`). Imported allocation bytes
  are outside the prepared-resource quotas.

[ADR-0444]: ../../docs/adr/ADR-0444-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md

## Rounding to the device grid

[ADR-0425 §1, §3, §4](../../docs/adr/ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md):
`GpuStateStack` holds one `Ctm` (`record/ctm.rs`), the drawing matrix and its grid, whose fields
only `Ctm::concat` writes. The grid is `Direct` while the rest frame (the composed transform with
every moving matrix left out) is a translation plus a positive axis-aligned scale, and `Off` once
a matrix at rest rotates, skews, reflects or projects. A moving translation keeps the rest frame
and is carried in whole device pixels; a moving matrix that is not a translation turns the grid
`Off`. A command's transform keeps and reinstalls the whole `Ctm` it replaced.

The purpose of a rectangle decides how a device float becomes a whole pixel:

- **A content edge fits** through `GpuStateStack::fit_edges`: on a `Direct` grid a coordinate
  lands on the nearest boundary, ties toward +∞, a coordinate within `TIE_REACH` below a half
  counted as the half, so two expressions of one edge land alike. It yields a `Fitted`, which only
  it, `fit_ring` and `fit_hairline` construct and which the axis-aligned carriers take
  (`RectInstance::rect`, `RectInstance::rounded_rect_corners`). A carrier that draws between
  pixels takes the `NotSnapped` that sent it there: off the grid, an axis thinner than a pixel by
  more than `THIN_SLACK`, or a shape with no axis-parallel edge. One that serves both takes the
  `Result` (`ImageQuad::try_new`, `ring_path`). `Paint::anti_alias` selects
  only the aliased flag.
- **A ring fits both edges** through `fit_ring`; a side whose two edges land on one boundary
  takes one pixel inward. `fit_hairline` gives an axis-parallel hairline the row or column that
  holds its centre line.
- **A clip is one rectangle.** A rectangle clip's scissor is its fitted rectangle and its link
  holds `Fitted::local`, so mask and scissor cut at one edge. A rounded or superellipse clip fits
  its bounds and keeps its radii. Off the grid an upright hard clip is the pixels whose centre it
  holds (`held_pixels`), and every other rectangle is cut by its coverage inside a scissor that
  covers its device bounding box.
- **Bounds cover** through `GpuStateStack::fit_cover` (floor of the minimum, ceiling of the
  maximum) or, with no stack, `geometry::cover`: the damage scissor, backdrop and advanced-blend
  copies and filter offscreens. None may lose a partly covered pixel
  (`modes_that_cannot_absorb_coverage_feather_their_partially_covered_edge`).

| Pipeline | On the grid | Between pixels |
|---|---|---|
| Rectangle fill and its blended four-vertex route | `fit_edges` | off `Direct`, thinner than a pixel |
| Rounded rectangle and superellipse fill | `fit_edges` on the bounds; radii clamped to the fitted size | the corner curves |
| Gradient, image-shader and fragment-program fill of a rectangle or rounded rectangle | `fit_edges` on the box; the shader's points and a program's `uv` stay as recorded (`a_programs_box_is_fitted_to_the_grid_and_its_uv_is_not`) | a mesh |
| Image, image region, texture | `fit_edges` on the destination | an atlas sprite |
| Repeated image, nine-slice | `fit_edges` on each tile or slice | a tile or slice thinner than a pixel |
| Ring (`DrawOp::DRRect`) and stroke of a rectangle or rounded rectangle | `fit_ring` | the corner curves; a dash, a bevel, a stroke as wide as its rectangle |
| Axis-parallel line with a width, butt or square caps | `fit_edges`, a rectangle instance | an oblique line, round caps |
| Axis-parallel hairline, butt or square caps | `fit_hairline` | an oblique line, round caps |
| Hard rectangle clip | `fit_edges` for scissor and link | off `Direct`: the scissor is the pixels whose centre it holds; turned: a slot, or a mask |
| Anti-aliased rectangle clip | `fit_edges` for scissor and link | off `Direct`, thinner than a pixel: a slot, or a mask, inside a scissor that covers it |
| Bounds of a backdrop filter | `fit_edges`, as the panel's tint over it | turned: a slot, or a mask |
| Rounded and superellipse clip | `fit_edges` on the bounds, `fit_cover` for the scissor | the corner curves |
| Path clip bounds | `fit_cover` | the path |

A path made as one shape is routed before this table is read ([Shapes and paths](#shapes-and-paths)):
its plain fill and its clip take the row of the shape they become, and a shape whose draw fits
nothing (an oval) stands as recorded in both.

A recording keys a chunk by the grid's variant and, under `Direct`, the rest frame's scale and
fraction (`RasterKey::from_ctm`), so a carried translation replays through the whole-pixel
splice. Tests: `a_grid_follows_the_rest_frame`, `two_expressions_of_one_edge_fit_alike`
(`record/ctm.rs`), `every_axis_aligned_pipeline_lands_on_pixel_edges`,
`a_moving_translation_keeps_every_device_size`, `a_ring_and_an_inset_box_share_their_edge`
(`record/batches/pixel_edges.rs`), `a_hard_rect_clip_keeps_the_pixels_whose_centres_are_inside`
(`record/state_stack.rs`), and `src/tests/grid_seam_readback.rs`.

## Clips

- **A clip is an immutable expression.** Its geometry captures the validated `f64` affine
  transform at record time and keeps ordered `Intersect` and `Difference` operations. A singular
  `Intersect` is empty and a singular `Difference` leaves membership intact. Non-finite geometry,
  negative extents or radii and unsupported transforms return typed errors, never a clamped shape
  (`clip_failures_and_singular_membership_recover`).
- **The form of a chain says what cuts by it** (`ClipForm`,
  [ADR-0489](../../docs/adr/ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)),
  told link by link as it is recorded: a scissor where every link is an upright rectangle that
  leaves whole pixels, a slot of the clip table for one other shape among them, and a mask for the
  rest. A run of draws in either pass (`replay/flush/run_clip.rs`) and the composite of a group
  (`GpuReplay::composite_group_texture`) ask the same chain, and a run that cannot read its form
  reads the mask: a run that isolates its coverage, but for the fills of images and programs, which fold
  the slot into it (`a_chain_is_cut_by_what_its_draws_carry`,
  `a_draw_of_any_kind_is_cut_at_the_contour_of_a_rounded_clip`,
  `a_rounded_clip_cuts_a_shadow_as_its_mask_does`, `a_fill_is_cut_by_a_slot_as_by_a_mask`).
- **A clip costs its edge.** A run of draws or a group that its slot holds whole (`ClipSlot::holds`) is cut by
  its scissor alone, so it takes the passes of one under no clip. In a run the clip cuts, each draw that has a
  box of its own is asked by itself (`has_a_box_a_draw`), and a pixel in the middle of the shape
  (`ClipSlot::middle`) reads nothing of it (`a_draw_its_clip_holds_takes_the_work_of_one_under_no_clip`,
  `a_draw_its_clip_holds_looks_as_one_that_asks_for_the_clip`,
  `the_middle_of_a_shape_holds_whole_pixels_and_most_of_it`).
- **A scissor that cuts nothing is no state of its own.** Once a segment's runs are joined, neighbours of a kind take one
  scissor where each keeps the pixels its own left it (`DrawSegment::share_scissors`,
  [ADR-0510](../../docs/adr/ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md) §5), so pictures in
  a circle each are one call (`draws_that_fill_a_clip_each_take_one_call`,
  `draws_that_share_a_scissor_look_as_under_their_own`).
- **Hard clips of one transform that share a side share no pixel and leave none out,** at any angle,
  wherever they stand, and where a scissor holds one of them and a slot the other (`held_pixels`,
  `hard_sides`, `hard_clips_side_by_side_draw_each_pixel_once`,
  `a_hard_rounded_clip_beside_a_hard_rectangle_draws_each_pixel_once`,
  `a_hard_corner_leaves_out_the_centres_on_its_open_sides`).
- **A chain is bounded, and so is what its masks cost.** A chain holds `MAX_CLIP_DEPTH` links and a
  path `MAX_PATH_COMMANDS` commands. The masks of a frame may take 2²⁶ units of work, one for an
  edge looked at (`GpuResources::clip_work_left`), and the mask that would pass that is refused on
  the way: its curves as they are laid out
  (`a_path_clip_past_the_work_of_a_frame_is_refused_and_the_next_draws`), its tiles as they are cut
  (`the_work_of_a_mask_follows_its_contours`).
- **A mask is tiles cut on the CPU along its contours**
  ([ADR-0499](../../docs/adr/ADR-0499-a-clip-mask-is-tiles-cut-on-the-cpu-along-its-contours.md)).
  `record/clip_contour.rs` lays the links of a chain out as closed contours of straight edges, in
  mask pixels and `f64`, a curve to within 1/128 of a pixel. `replay/clip_mask/tiles.rs` halves
  the mask until each cell is out of a link, in all of them, or 4×4 pixels on a contour, and hands
  a half only the edges near it. In a tile on a contour each row of 32 samples is a word that an
  edge parts at one place. Every link is asked on one 8×8 grid a pixel, a hard one at the pixel's
  centre, so a pixel holds the share of its samples the whole chain lets through
  (`a_pixel_of_a_mask_holds_the_share_of_its_samples_that_pass`,
  `a_sample_on_an_edge_counts_for_one_side_of_it`). The GPU draws the tiles as instanced quads
  that carry their coverage, with one pipeline and no bind group
  (`a_mask_read_back_holds_the_coverage_of_its_tiles`). No size is refused for how it is stored
  (`a_path_clip_of_any_size_cuts_its_frame`).
- **A clip to a path made as one shape is the clip of that shape** (`PathShape`, under
  [Shapes and paths](#shapes-and-paths)), whichever widget or command brought the path. A
  rectangle, and a rounded rectangle or superellipse the direct fill draws, leave what the clip
  of that shape leaves, bounds fitted to the grid. An oval leaves a rounded link at its bounds
  as recorded, where its fill
  stands. A draw carries the clip in its slot where the slot is the shape, and no size or
  thinness of a shape keeps it from being read
  (`a_path_made_as_one_shape_records_the_clip_of_its_shape`,
  `a_path_made_as_a_shape_clips_as_it_at_any_size`,
  `a_path_made_as_one_shape_clips_the_pixels_its_contour_covers`,
  `several_circle_and_oval_path_clips_in_a_frame_cut_at_their_contours`).
- **Any other path clip** is its own contours under its fill rule, open ones closed; its bounding
  box only limits work (`a_path_clip_lets_through_what_lies_inside_the_box_but_outside_the_shape`
  asserts the exterior keeps the backdrop; `an_empty_clip_path_clips_everything`).
- **Superellipse clips** follow the n=4 curve with independent elliptical radii
  (`the_squircle_sdf_agrees_with_the_cpu_path_across_the_whole_boundary`,
  `nested_exact_clip_geometry_and_coverage`).
- **`Difference` is the exact complement** within the inherited clip
  (`every_canvas_clip_shape_refuses_difference_rather_than_inverting` asserts kept exterior and
  removed interior for every shape).
- **A mask covers only its readers.** It resolves over the clip's bounds cut to the footprint of
  the draws that read it, clamped as replay clamps them (`MaskFootprint`, `mask_crop`); a
  footprint no draw reaches fails closed to the empty mask, and a cached mask answers only crops
  it contains (`a_partial_frame_resolves_clip_coverage_only_inside_its_damage`). Preparation keeps
  bindings within one submission encoder.
- **A slot gives a pixel the area its shape covers of it** (`clipShapeCoverage`), what a mask counts
  by samples: one comparison for a pixel level with no corner, the nearest side's exact part of one
  on a side, and in a corner the part the nearest tangent leaves less the sliver up to the curve
  (`a_slot_gives_a_pixel_the_area_a_side_leaves_of_it`,
  `a_slot_is_near_the_area_of_its_shape_at_a_corner`,
  `a_rounded_clip_thinner_than_a_pixel_leaves_its_area`). It holds each side by its own coordinate
  in pixels, summed in `f64` (`ClipSlot`), so neither the size of a shape nor its distance from the
  origin costs a side its precision (`a_rounded_clip_far_from_the_origin_cuts_where_it_stands`,
  `a_rounded_clip_of_any_size_cuts_where_its_corners_are`); a corner is held to the `f32` of its
  radius, 3 levels of 255 at 10^5 pixels. A corner far longer than wide, a square corner whose sides
  lean and opposite corners past each other both ways have no slot (`ClipSlot::placed`) and take a
  mask, which leaves nothing beside a clip squeezed to a line
  (`a_rounded_clip_squeezed_to_a_line_leaves_nothing_beside_it`). Rectangles, circles and glyphs that
  no slot cuts take the pipeline whose shader holds none, in either pass, but for a small stretch of
  them between draws with a slot (`replay/flush/clip_stretch.rs`,
  `a_large_unclipped_fill_beside_a_clipped_one_takes_the_pipeline_without_a_clip`).
- **A clip that contains its draws needs no mask.** Under a chain only a mask holds, none is
  drawn where its tiles cover every pixel the draws write (`contains_its_draws`,
  `a_clip_that_contains_its_draws_resolves_no_mask`). That verdict is kept with the clip's masks
  (`CropBinding::Contained`), so a later segment under the same clip is not lowered again
  (`a_contained_clip_is_lowered_once_across_segment_barriers`,
  `integral_hard_rect_clip_needs_no_mask_texture`,
  `shared_clip_snapshot_survives_segment_barriers_with_one_mask_budget`).
- **One value is the clip a draw carries.** `ClipSlot` is the entry of a segment's clip table
  and the uniform of a path batch, in the layout the shader's `ClipShape` has. It is made from the
  shape and its mapping in one place (`ClipSlot::rrect`, `ClipSlot::rsuperellipse`), which answers
  for every rounded rectangle and superellipse it is near, and for a rectangle no scissor holds
  (`ClipForm::slot_of`). The state stack holds that answer and
  `ClipForm` asks for it. A draw under any other chain has no slot
  (`GpuStateStack::active_clip`): it reads the chain's mask, or nothing where the clip contains it
  (`a_rounded_clip_installs_the_slot_of_its_shape`,
  `a_draw_a_rounded_clip_contains_keeps_every_pixel`,
  `a_rounded_clip_without_area_leaves_nothing_of_its_draw`).
- **A scaled attachment resamples geometry** in its own sample domain instead of resizing a
  root-resolution mask.
- **Every pipeline of the engine's own compiles under optimised FXC**, which a release build on
  Direct3D 12 uses; a debug build asks for no optimisation, so it never shows a pipeline only the
  optimiser refuses (`a_release_build_makes_every_pipeline_on_direct3d_12`, on Windows, builds
  the whole key space and the presentation without the DEBUG flag; the debug overlay, which a
  refusal only leaves out, is not among them). The shared clip helpers initialise their results,
  use one return path and take derivatives before their terminal discard
  (`optimized_fxc_tessellated_clip_readback`, a row of
  `surface_selection_and_layer_compositing_read_back_as_specified`), and a texture's shader discards
  nothing of its own on their answer: a second discard there is an internal error of the compiler.

Readback families: `clip_layers_read_back_as_the_clip_contract_specifies`,
`grouped_clip_prefix_and_destructive_coverage`.

## Paints, gradients and images

### Coverage and blending

- **Clip coverage mixes the complete operator result with the destination**
  ([ADR-0103](../../docs/adr/ADR-0103-portable-independent-primitive-coverage.md),
  [ADR-0057](../../docs/adr/ADR-0057-coverage-correct-blending-is-capability-gated.md)). Coverage
  is independent of source alpha, and transparent source texels inside a group stay meaningful.
  The portable destination-read path provides the mix without dual-source blending, which stays
  an optimisation. Fractional `Plus` always takes the portable path. Scratch textures crop to
  conservative bounds and the scissor, keeping the attachment's 2×2 derivative grid, and each
  logical primitive composites before the next overlapping one.
- **An analytic shape covers its area at any size.** The SDF edge (`sdfToAlpha`) is one device
  pixel wide, so a shape thinner than that would tend to half coverage. A rectangle, rounded
  rectangle or oval with an axis under a device pixel is drawn one pixel across on that axis and
  its coverage scaled by its true area over the drawn one (`subpixelShape`); a shape under two
  pixels on both axes blends toward its area spread evenly over its device bounding box, each
  side at least a pixel (`point_coverage`), so a dot sums to its area at every phase. Between one
  and two pixels the field's smoothstep edge still aliases with the phase, a tenth of a pixel per
  row an edge crosses, so such a shape sums within a third of its area. A band under a pixel is
  drawn one pixel wide about its centre line and scaled by its width (`bandCoverage`); each side
  so drawn reaches a pixel either way, so `bands.rs` (`band_sides_stay_apart`) keeps an instance
  only where the box is at least `2 + width` device pixels across, and sends a narrower one to the
  tiles of its contour, which cover the area at any width (ADR-0520). Readbacks against the exact
  area in each pixel are in `tests/thin_shape_coverage.rs`
  (`a_rectangle_thinner_than_a_pixel_covers_its_area`, `a_band_thinner_than_a_pixel_covers_its_area`,
  `a_band_whose_sides_meet_covers_its_area`,
  `a_circle_or_oval_thinner_than_a_pixel_covers_its_area`,
  `a_shape_one_to_two_pixels_across_covers_its_area`,
  `a_shaded_fill_thinner_than_a_pixel_covers_its_area`); the route:
  `a_thin_band_is_an_instance_only_where_its_sides_stay_two_pixels_apart`; the early-Z shaders:
  `a_thin_circle_beside_a_square_takes_the_compact_circle_shader`,
  `a_thin_rounded_box_at_the_origin_draws_alike_in_the_compact_rounded_shader`.
- **A box pays for its edge alone.** One instance of a rounded box, of a frame or of a box that a
  gradient fills is drawn as two parts (`replay/quad.rs`, `shaders/include/box_parts.wgsl`): the
  ring its edge lies in, from 1.5 device pixels outside the contour to 1.5 inside it, and the
  middle, an octagon whose every pixel the box covers whole. A pixel of the ring finds its distance
  to the contour; one of the middle takes the colour and the clip's coverage; the middle of a frame
  has no area. The vertex stage places both from the instance, so a run stays one draw of the same
  instances, of 20 vertices each in place of four. The octagon cuts each corner by the chord of its
  arc. A box with elliptical corners, and one that the scissor of the pass that tests depth cuts,
  has the largest rectangle inside its arcs as its middle. A box whose middle would be less than 8
  device pixels across or 1024 in area, 512 for a frame, is drawn whole
  (`a_small_or_narrow_box_is_drawn_whole`). The parts show the pixels of the box drawn
  whole (`a_box_in_two_parts_has_the_pixels_of_one_drawn_whole`), and no pixel is shaded twice
  (`a_box_shades_each_pixel_once_and_the_edge_of_few`).
- **One classification of blend modes.** Every routing predicate (`coverage_must_not_fold`,
  `needs_portable`, `PipelineKey::for_tiles`) matches `BlendMode::coverage_class` from
  `flui-painting` exhaustively
  (`coverage_class_names_the_destination_factor_blend_state_for_uses`). Readbacks:
  `coverage_blend_reads_back_as_specified`, `featureless_direct_aa_refusal_recovers`,
  `limited_mrt_coverage_refusal_recovers`, `invalid_texture_target_recovers`.
- **A solid shader owns its RGBA.** `Shader::Solid` on a rectangle, rounded rectangle or circle
  ignores `Paint::color`, alpha included, and draws as two equal gradient stops
  (`painter_solid_shaders_use_effective_colors_for_compositing`).
- **Vertex colours and clip coverage own the source alpha.** Supplied mesh colours replace
  `Paint::color`; the fragment premultiplies interpolated straight RGBA; every untextured `SrcOver`
  mesh blends, since coverage can make an opaque colour translucent
  (`painter_vertices_use_effective_colors_for_compositing`). A mesh's indices are `u32`; a strip
  or a fan is expanded to a triangle list at recording, its length checked against the recording
  budget first, and an index past the vertex count is a
  `GeometryError::VertexIndexOutOfRange` fault that leaves the mesh's list out of the frame
  (ADR-0463 §2). A mesh painted with a shader, an image, a gradient, a colour or a program, is a
  shader fill (`ShaderFillGeometry::TexturedMesh`): the shader is read per fragment at the vertices'
  texture coordinates and combined with their colour by the `VertexBlendMode`
  (`vertex_blend_mode_combines_colours_with_the_shader`,
  `a_paint_combines_with_the_vertex_colours_by_the_mode`).
- **Parent opacity is a group composite**, never baked into mesh or shader colour.

### Gradients

- **One lowering.** A gradient is `Paint::shader` on a fill or stroke; `DrawBatcher::dispatch_shader`
  carries the paint's blend mode, `anti_alias`, the transform and the four corner radii, and scales
  each gradient stop's alpha by `Paint::color`'s alpha (`a_gradient_paint_draws_at_its_paint_alpha`;
  `Shader::Solid` keeps its own RGBA). A gradient's stops are a `ColorRamp`, in order and one or more
  by its type; `gradient_rule` (valid radial circles and sweep angles) passes before any route draws it
  ([ADR-0066](../../docs/adr/ADR-0066-display-list-command-representation.md);
  `gradient_rrect_keeps_per_corner_radii`). A shader on a closed form the rounded box cannot express
  (stroked shapes, ovals, arcs, `draw_drrect` rings, `draw_line`) is one on a path. A gradient under
  `SrcOver` there colours the path's tiles
  ([ADR-0522](../../docs/adr/ADR-0522-a-path-in-a-gradient-is-an-instance-that-names-the-gradients-header.md)):
  the instance names a `GradientHeader` among the segment's stops, as a glyph's does
  (`TileInk`, `record/batches/paths.rs`; `gradient_tiles_readback.rs`). Any other, an image and a path the
  tiles refuse are tessellated in local space and draw one instance over the mesh
  (`DrawBatcher::draw_shaded_path`, `GradientRun::mesh`). The `path_*` and `shape_*` rows
  of `gradients_read_back_as_specified` read each.
- **The blend mode chooses the pipeline.** `GradientPipelines` caches one pipeline per
  `(GradientKind, BlendKey, Samples)`, the shape's `PipelineVariants` one per
  `(BlendKey, Samples)`, and `TextureCompositePipelines` one per `BlendKey`, route and pass. On a
  device with `DUAL_SOURCE_BLENDING` the modes of one `SourceFactor` share
  `BlendKey::Weighted`, whose fragment stage gives the weight of what is under the draw by the draw's mode: a
  gradient's from bits 8 to 12 of its instance flags (`weighted_mode_flags`), an image's from bits 11 to 15 of its read
  (`TexelRead::blended`), a shape's from the high bits of
  its batch's clip uniform ([ADR-0527](../../docs/adr/ADR-0527-a-blend-mode-is-a-factor-of-the-source-and-a-weight-of-what-is-under-it.md)).
  Two sources cost a pixel up to three times what one does, so `SrcOver`, `SrcAtop`, `Plus` and `Screen` have a
  pipeline each of one source, `BlendKey::Fixed`, as each mode has on another device. A `GradientRun` carries the
  mode beside the scissor, and the fragment emits premultiplied colour.
- **A draw takes passes of its own only for itself.** A shape under a mode `BlendSources::draws_in_place` names
  is a draw of the open segment; one under another mode is a segment of its own, mixed with a copy of what is
  under it. The draws of a run are alike in how their edges reach the blender (`EdgeBlend`), so a run is mixed
  apart whole or not at all (`run_needs_portable`), and two draws that may be are never merged into one
  (`is_mixed_alone`): together they would be mixed once where both lie.
- **A pixel mixes two points of a gradient**
  ([ADR-0525](../../docs/adr/ADR-0525-a-gradients-colours-are-even-points-a-pixel-mixes-two-of.md)).
  `Ramps::pack` (`record/ramps.rs`) lays a ramp out as straight sRGB at even steps in the table of stops, a
  texel each: the fewest whose mixes are within a quarter of an 8-bit step of the ramp at the middle
  and the quarters between them, 257 at most (`points_follow_their_ramp`). The encoding in the gradient's flags, 3 for points, tells the
  fragment to mix two of them (`mixGradientPoints`). A hard edge, a stop off every even step, a draw of
  fewer than 32 pixels a step (`a_gradient_takes_points_for_the_pixels_it_covers`) and one past half of
  the recording's budget (`points_fill_no_more_than_half_of_a_recording`) keep their stops, which the fragment
  searches and decodes. Points of the ramps drawn lately are kept by their content: 256 KiB and the
  ramp that filled each of two generations.
- **A gradient blends as its ramp says.** Where it keeps its stops, a stop is stored in two texels: as `ColorRamp::encoded`
  gives it, its components in the ramp's colour space, multiplied by the alpha where the ramp is
  premultiplied, and then its place with its colour in straight sRGB. The fragment mixes two stops
  and `decodeGradientColor` (`stops.wgsl`) turns the mix into straight sRGB, by the space in bits 2
  and 3 of the gradient's flags and the alpha in bit 4 (`StopEncoding`, `pack_gradient_flags`). An Oklab mix is
  clipped to sRGB joined with the range of the two stops, as `ColorRamp::color_at` clips it
  (`a_gradient_leaves_srgb_no_further_than_its_colors`); the mix of the other two spaces lies between
  its stops. A box, a glyph and a mask read the same ramp the same way, by points and by stops
  (`a_gradient_blends_as_its_ramp_says`).
- **Stops are bounded.** Stops live in an `Rgba32Float` texture (GLES 3.0 and WebGL2 have no
  fragment storage buffers), searched by a bounded binary search (`stops.wgsl`). A draw takes at
  most `MAX_GRADIENT_STOPS`; more is `PreparedResourceLimit`, never truncation, and a segment
  seals before its stop table exceeds `GRADIENT_STOPS_PER_SEGMENT` (`GRADIENT_STOP_TABLE_ROWS` =
  2048 rows, the WebGL2 floor).
- **A gradient dithers** ([ADR-0470](../../docs/adr/ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  §4, ADR-0525 §4). `ditherGradientColor` (`stops.wgsl`) adds interleaved gradient noise of at most
  `±0.5/255` to the straight encoded colour at the fragment's pixel, whatever the target's
  format; it keeps each channel's sign and does not clamp, and the stops decode with a mirrored
  sRGB transfer, so an extended stop keeps its range. Nothing else dithers, the blit included
  (`a_dithered_ramp_tracks_the_exact_ramp`).
- **Numeric range.** An instance keeps local extents and an affine matrix, its origin
  transformed in `f64`; a linear gradient carries `t = a*x + b*y + c` computed in `f64`; a sweep
  reduces its phase modulo τ in `f64` and keeps its signed parameter, which the tile mode clamps,
  repeats, mirrors or leaves out, unwrapping across the +X seam
  (`sector_sweep_gradients_with_nonzero_start_clamp_and_decal_correctly`,
  `sweeps_past_the_seam_backward_and_past_a_full_turn_read_back_their_parameter`,
  `large_sweep_phase_preserves_pixels`, `distant_linear_projection_preserves_pixels`). Packed
  values that overflow or a sweep span that collapses are refused.
- **A radial gradient interpolates two circles**
  ([ADR-0116](../../docs/adr/ADR-0116-two-circle-radial-gradients.md)), through one validated
  admission for ordinary and advanced recording.
- **A mask shader** admits solid colours and any linear, radial or sweep gradient that meets
  `gradient_rule` within `MAX_GRADIENT_STOPS`; anything else is `UnsupportedMaskShader`.

### Shapes and paths

- **A path made as one shape is drawn and clipped as that shape.** `PathShape::of`
  (`record/path_shape.rs`) answers the shape a path was constructed as and still is, from the
  path's hint, and its two readers are `FramePainter::draw_path`, for an antialiased `SrcOver`
  fill without a shader, and `FramePainter::clip_path_operation`. A rectangle becomes the
  rectangle's draw, an oval the oval's, a rounded rectangle the direct circular or elliptical SDF
  instance, and a rounded superellipse with circular corners no wider than half its shorter side
  the direct superellipse SDF instance: one draw in the frame's single-sample content pass,
  without tessellation. A `Material` fills its surface and clips its child by the path of its
  shape, so a screen of them is one single-sample pass without a mask
  (`a_plain_fill_of_a_path_made_as_one_shape_is_the_draw_of_its_shape`,
  `a_screen_of_material_cards_reads_no_clip_mask`,
  `a_screen_of_rectangular_materials_is_one_pass`, `a_screen_of_pill_materials_is_one_pass`).
  The path fits the radii it is made with to its sides, and again where a move rounds a side
  below them (`flui_painting`'s `ShapeHint`), so the engine asks nothing of them and a pill given
  as a radius of 9999 is a direct instance. One answer serves both readers, so the fill and the
  clip of a path end at one edge: on the grid for the three shapes whose draw fits it, as
  recorded for an oval
  (`a_path_made_as_one_shape_is_clipped_where_its_fill_ends`,
  `a_material_clips_where_its_fill_ends_off_the_grid`, `a_moved_pill_clips_where_its_fill_ends`).
  A rounded superellipse with an elliptical or wider corner is no shape to either reader. Any
  other paint of such a path (a stroke, an aliased fill, another blend, a shader) reads its curves
  (`any_other_paint_of_a_path_made_as_one_shape_reads_its_curves`).
- **The direct SDF route** draws rounded rectangles and superellipse path fills under
  antialiased `SrcOver` without a shader. A rounded rectangle's corners, fitted by
  `RRect::normalized` with a corner zero on one axis squared before the fit, take `RectInstance` when all
  are circular and at most half the shorter side, and `EllipticalRectInstance` otherwise, whose
  four corners are ellipse quarters under any affine
  (`elliptical_corners_are_ellipse_quarters_under_any_affine`). `draw_rrect` takes every finite
  rounded rectangle this way, and `draw_path` every path made as one and a superellipse path
  whose corners are circular and at most half the shorter side (`is_direct_circular_box`). A
  solid `SrcOver` stroke of a rectangle or a rounded one, or `draw_drrect` ring, is one instance too: a
  concentric band on circular corners a `RectInstance` (`bands.rs`), any other stroke on corners
  all rounded or under a round join, and any other ring whose inner shape nests in the outer one,
  an `EllipticalRectInstance`, whose field is the Euclidean distance on both sides of the contour
  (`elliptical_rings.rs`, ADR-0427 §1; `elliptical_stroke_readback.rs`). Another solid fill is tiles of its
  contour and another solid stroke tiles of its outline (below); other paints keep tessellation
  (`rounded_rect_route_quality`,
  `a_path_of_radii_past_its_sides_draws_the_fitted_shape`).
- **A solid fill of a path is tiles of its contour, covered by area at one sample**
  ([ADR-0512](../../docs/adr/ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)).
  `DrawBatcher::draw_path` gives an anti-aliased fill in a colour or a gradient, in a mode `PipelineKey::for_tiles` has
  a key for to `PathTiler` (`record/path_tiles.rs`), unless its paint sets `Paint::shares_edges`.
  The fill is cut once for its fill rule, its scale of two and its commands from the start of its
  first contour (`ShapeFrom`, `record/path_cache.rs`): a tile of four units lists the pieces of
  the contour within its reach and the winding of the reach's corner, and the fragment stage of
  `shaders/path_tiles.wgsl` adds up the area of the pixel's box. The tiles lie in pages the memory
  ledger admits (`record/path_tiles/pages.rs`, `record/gpu_pages.rs`), a draw is a 40-byte `ResidentMeshDraw`, the run
  is a `DrawRun::PathTiles` that opens no four-sample pass, and batches of one entry that follow
  each other under one scissor and one clip are one draw. A fill with no area, past a grid's
  bounds or a sheet's, or under a transform that leans its axes past 30 degrees is drawn from
  triangles (`path_tiles_readback.rs`; `a_shape_has_one_set_of_tiles_wherever_it_starts`).
- **A solid stroke is the tiles of its outline**
  ([ADR-0520](../../docs/adr/ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md)).
  `StrokeOutliner` (`record/path_tiles/stroke.rs`) cuts the dashes and makes the outline in tile space, from the start of the path's first
  contour. The outline (`path_tiles/stroke/expand.rs`) winds the same way round every part of the
  stroke, by the crossings of the contour's normals where it turns tighter than half the width, and is
  filled by the non-zero rule: a crossing, a join and overlapping caps cover once with no depth step,
  and a circle stroked wider than itself has no hole. A stroke keeps its true width below a pixel. A ring no instance draws is a path whose hole
  runs against its box (`rings.rs`). A stroked circle, oval or arc, and a dashed,
  bevelled or blended stroke of a rectangle, is `DrawBatcher::draw_path` of the shape's path. A
  stroke with an image, aliased, one that shares its edges or blends in another mode is still `lyon`'s, with
  ADR-0454 §5 and ADR-0481 (`stroke_tiles_readback.rs`, `single_coverage_stroke_readback.rs`).
- **The fills and strokes of a frame are tiles while their pieces cost less than a four-sample pass**
  ([ADR-0515](../../docs/adr/ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md)).
  `DrawBatcher::settle_fills` (`record/batches/frame_fills.rs`) adds up the pieces of the recorded
  frame's tiles before its runs are joined, and past a piece for each twenty pixels of the
  passes the fills would open (`EdgePolicy::price`) makes each run of tiles a run of the triangles their
  cache entries hold beside them (`PathCache::cut_tile_mesh`). Triangles cut by an earlier frame lie on
  the GPU in pages many shapes share (`record/path_cache/mesh_pages.rs`, ADR-0466), so such a frame
  uploads 40 bytes a copy. A recording kept between frames holds
  the tiles, and each frame decides. One stroke that may be thinner than half a pixel keeps its frame
  tiles, since four samples would lose it (`frame_fills_readback.rs`).
- **A pass with a tessellated edge draws at four samples.** `RenderTarget::begin_pass`
  (`replay/sample_pass.rs`) opens a pass at `Samples::Four` when its runs hold a tessellated
  batch or a gradient over a mesh (`DrawSegment::run_draws_tessellated_edges`), on an attachment
  of `SampleAttachments` (`resources/sample_attachments.rs`: shared by size and format, a holder
  of the memory ledger, pinned while the open frame holds an entry and transient after, aged out
  after `IDLE_EVICTION_DRAWS` draws) that clears, resolves into the target's image and is
  discarded; a pass that loads is seeded from a copy of the image. A format without four samples
  and resolve, a view-only target asked to load or an attachment the ledger's hard limit refuses
  draws the pass at `One` and counts `GpuWork::sample_downgrades`; the ledger's refusal of a
  seed scratch the pool creates refuses the frame, as for every admitted resource
  (ADR-0461 §3). Every other pass draws at `One`, and a pipeline is found by its
  `PipelineKey` and the pass's `Samples` (ADR-0454; `every_run_kind_draws_in_a_four_sample_pass`,
  `path_coverage_readback.rs`).
- **A four-sample pass covers its edges, not its target, where that costs less**
  ([ADR-0482](../../docs/adr/ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md)).
  `EdgeRects::plan` (`replay/edge_rects.rs`) finds up to four rects that hold a pass's
  tessellated edges and prices them against the target, by the adapter's type. The runs then draw
  once at one sample over the target, without those edges, and again in a rect-sized
  `PartialFourSample` for each rect, seeded with what the target held before the pass. An adapter
  that keeps transient attachments in tile memory, or does not say, draws the whole target
  (`edge_rects_readback.rs`, `benches/edge_rects.rs`).
- **Reflected and scaled bounds stay local.** The baked rectangle route needs a positive
  axis-aligned scale; rounded rectangles bake only translation; the affine route rebases the
  origin in `f64` (`reflected_shapes_and_scaled_radii_match_baked`). Lengths use `hypot`
  (`tiny_finite_circle_scale_remains_visible`).
- **A path's shadow no analytic instance fits** is a `DrawItem::PathShadow`
  ([ADR-0428](../../docs/adr/ADR-0428-a-paths-drop-shadow-is-its-silhouette-blurred-by-a-render-graph-chain.md)):
  a silhouette blurred over a tile padded by three sigma and a pixel, at a coarser texel past
  `MAX_SIGMA_TEXELS`, composited under the recorded clip; its pipelines are one warm-up
  entry (`DeferredPipeline::PathShadow`;
  `a_star_shadow_matches_a_gaussian_convolution_in_every_quadrant`,
  `a_rectangle_spelled_as_lines_shadows_like_the_analytic_rectangle`).
- **Warm cached paths** stream recoloured, transformed vertices into the arena through one
  iterator for the normal and advanced routes
  (`warm_path_recording_has_no_per_draw_vertex_allocation`,
  `cached_paths_reconstruct_colour_and_transform`).
- **A full path cache keeps a scene larger than itself.** An insert at the entry count takes the
  least recently used entry's place only when neither this draw nor the one before it used that
  entry. Otherwise every entry is in use: the path draws from its own tessellation and is not kept,
  so a scene of more paths than the cache holds hits on all it holds instead of on none
  (`a_scene_larger_than_the_cache_keeps_hitting_on_what_it_holds`,
  `a_new_scene_takes_the_entries_the_old_one_left`). Draws of several windows each advance the
  tick, so windows that overflow the cache only together still evict each other's paths.
- **Dashes follow contours.** `DashCut::cut` splits curves at the dash's ends, so the outline of a
  dash, or lyon in one call, follows the curve itself at the stroke's tolerance: a closed contour
  includes its closing edge,
  each contour restarts the pattern at `phase`, a zero-length dash draws a dot under a round or
  square cap, a zero-length gap keeps the subpath continuous, and a dash spanning or meeting a
  closed contour's start is joined, not capped (`dashed_closed_contour_has_its_closing_edge`,
  `dashed_contours_do_not_bridge`, `dashed_curves_and_phase_follow_contour_length`,
  `uninterrupted_closed_dash_uses_miter_join`, `exact_perimeter_closed_dash_uses_miter_join`,
  `wrapped_closed_dash_uses_miter_join`, `closed_dash_gap_keeps_seam_open`). A non-finite segment
  length, or a step that cannot advance the `f64` offset, refuses the whole stroke
  (`invalid_dashed_contour_recovers`,
  `dashed_intervals_that_cannot_advance_refuse_the_whole_stroke`); an invalid pattern, a stroke
  past `MAX_DASH_SEGMENTS` (4096) dashes or a walk past `MAX_DASH_INTERVAL_TRANSITIONS` (16384)
  intervals draws solid and increments `RasterCounters::dashed_strokes_drawn_solid`.

### Images

- **Sampling** ([ADR-0457](../../docs/adr/ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md),
  [ADR-0501](../../docs/adr/ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)).
  An image of `RGBA8` texels is premultiplied as it is uploaded, and the sampler interpolates it, as it
  does any image whose texels are all opaque; translucent half floats, and blocks the device samples of
  which one holds a translucent texel, are walked texel by texel, each premultiplied before it is weighed
  (`Ktx2Image::is_opaque`, `TexelAlpha`,
  `CachedTexture::route`,
  `the_sampler_reads_premultiplied_and_opaque_images_and_the_walk_any_other`). Both routes read the
  same picture (`the_sampler_and_the_walk_read_the_same_picture`). A shader that takes the texels as
  they are given (a fragment program, a 3D material) loads the image under a key of its own
  (`TextureKey::as_given`).
- **An image shader** ([ADR-0501](../../docs/adr/ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
  §6) loads the draw's entry outside the atlas (`TextureKey::standalone`), so the sampler's address modes
  repeat and mirror it (`samplers::Tiling`) and one texel is interpolated with the next across a tile's
  edge at every level. A decal's edge is the share of a bilinear read that falls inside the image, and a
  straight texel is read at its centre, where the sampler tiles it alone, and weighed by the shader
  (`an_image_shader_reads_its_tiled_plane`). Its footprint is worked out per pixel, since a textured mesh
  has a map per triangle.
- **What a draw reads of its image** is worked out once on the host, since the map from pixels to
  texels is affine (`record::texel_read::TexelRead`): the nearest texel of level zero for
  `FilterQuality::None`, four for `Low`, and for `Medium` and `High`, over a texture that has levels
  (a generated mip chain or a `KTX2` image's own), one level or two at up to four points along the
  longer axis of a pixel's footprint, stopping at the last level that holds enough texels averaged
  from the draw's source rectangle alone (`TexelWindow::halved`,
  `a_minified_crop_takes_nothing_from_its_neighbours`). Where the draw magnifies along both axes,
  `High` reads the 4x4 Mitchell-Netravali cubic (`B = C = 1/3`, `cubic.wgsl`, shared with the
  resample pass) of level zero in the same fragment, and the sum is clamped alpha first, then rgb
  (`bicubic_high_quality_matches_mitchell_weights_and_clamps_premul`), to the furthest colour it
  weighed where that is an extended one (`the_cubic_keeps_a_highlight`). A colour filter reads the
  interpolated sample, as a filter layer does (`a_filtered_image_is_what_the_filter_layer_over_it_draws`).
  Every image, composited layer, offscreen read and 3D card binds `samplers::LINEAR`; none filters
  anisotropically by itself.
- **Small images share pages.** An `RGBA8` image of at most 256 texels a side is packed into an atlas
  page: of one level where the draw reads it at `None` or `Low`, and of five at `Medium` and `High`,
  whose levels the CPU averages as it packs the image (`resources::atlas::PageLevels`, ADR-0501 §7,
  `different_small_images_share_a_call_at_every_quality`). There each level of an image is whole texels
  of the page, and the texels past its edge repeat it. A page past the fourth of its kind is not made:
  the image has a texture of its own. A larger image drawn at `Medium` or `High` lies in whole cells of
  its own texture for the same reason (`TextureKey::drawn`, ADR-0501 §2,
  `a_sprite_of_a_sheet_of_any_side_keeps_its_borders`).
- **Colour encoding.** The contract is extended-range sRGB encoding blended in encoded space: an
  image wider than sRGB is an `Rgba16Float` texture of its own, outside the RGBA8 atlas
  (ADR-0470 §3, `a_wide_image_keeps_its_range_on_a_float_target`). Its mip chain has a downsample
  pipeline of its own, as straight bytes and one-channel gain maps have; the warm-up builds the
  first two after the likely pipelines, and the wide one only for an adapter that renders and
  filters `Rgba16Float` (`a_wide_image_with_a_mip_chain_keeps_its_range`). sRGB views,
  linear-light and HDR inputs are refused. A CPU frame of an external texture is RGBA8: an
  `Rgba16Float` frame is refused with `UnsupportedFormat`
  (`a_float_frame_is_refused_and_keeps_the_previous_image`).
- **An image past the texture side is held as the levels of its chain that fit** (ADR-0457 §3,
  `resources/texture_cache/reduced.rs`). A decoded one is averaged down as it is uploaded, a
  `KTX2` one brings its levels, and every reader samples such a texture as it samples an image
  that fits (`every_reader_of_one_texture_draws_an_image_past_the_side`,
  `a_card_shows_an_image_past_the_texture_side`). An image draw of a decoded SDR image that shows
  more than the first of them holds takes tiles where the frame has memory for them (`resources/texture_cache/tiles.rs`,
  `draws_tiles`): one cache entry of parts of the image, each with a two-texel apron of its
  neighbours' texels (`TileGrid`); every image draw route cuts each quad at the fractions of its
  source a tile holds and binds each tile by its `TextureKey`, the isolated coverage path included
  (`oversized_image_tiles_without_seams`, `every_image_route_draws_a_tiled_image_as_the_whole`).
  A `KTX2` image none of whose levels fits is refused: an image shader, a textured mesh or a 3D
  material of it draws nothing, and the frame writes an event for it once it is finished
  (`image_shader_image_not_loaded`, `material_image_not_loaded`): a subscriber is user code, and
  none runs while a pass is recorded.
- **An image's range** (ADR-0477 §2). Every shader that samples an `Image` (the 2D draws, with their
  image-filter and isolation variants, the image shader, 3D PBR materials' `base_color_tex` and
  `CardScene3d` projective cards) applies its range through `shaders/include/image_sample.wgsl`, to the
  interpolated sample (ADR-0501 §4, `a_gain_applies_to_the_interpolated_sample`), on every sampling path:
  nearest, bilinear, minified, cubic and hardware
  (`scene3d_materials_and_projective_cards_weight_gain_maps_and_scale_hdr`).
  The shader's texture group binds the image's gain map at binding 3 and its
  range's parameters at binding 4, a 6x1 `Rgba32Float` texture; in 2D shaders the frame's headroom
  rides in the viewport uniform and reaches the fragment stage as a flat varying, since a device may
  bind two uniform buffers a stage (`a_ranged_image_draws_on_a_device_with_two_fragment_uniforms`),
  while 3D scenes and projective cards carry it in their scene and card uniforms. A
  window frame sets the headroom its blit maps to (`FramePainter::sample_images_for`), every other
  frame takes the painter at `1`, a bind group made at one headroom is keyed by it, and a slot's
  `SceneImageCache` keys ranged 3D scenes on headroom and drops its kept images when the window's
  headroom changes (`a_change_of_headroom_drops_kept_scene3d_images`). A gain map
  is weighted by the headroom and applied per channel to the straight colour; an HDR image on a
  window without headroom is scaled by its brightest channel. An image with a range is never
  atlas-packed, its map builds a mip chain alongside a mipmapped base texture, and its map and
  parameters are charged to its texture entry (`an_image_range_is_charged_to_its_texture_entry`).
- **Decoded image filters** keep the allocation and `f32` parameters in `CachedImageDraw`, read the
  interpolated sample with its alpha divided out, before the tint, and batch only when
  texture, scissor, blend, route and filter agree. `color_filter.wgsl` owns the arithmetic layer effects
  share. A filtered pipeline needs four bind groups, admitted
  before creation, so a three-group device refuses it with `PreparedResourceLimit` and still draws
  an unfiltered image next frame.
- **Image regions** ([ADR-0115](../../docs/adr/ADR-0115-image-source-affine-paint-boundary.md))
  map all four corners through a finite affine matrix; an image operation under a mode the device does
  not draw in place (`BlendSources::draws_in_place`) records `SrcOver` and applies its operator once to the group. Every
  read clamps to the texels of the
  draw's source sub-rectangle, at each level to the ones averaged from them alone (instance
  locations 7 and 8; mapped into each tile of an oversized image, so interior tile seams read their
  apron). Under a fractional clip the modes of `needs_portable` take the portable compositor.
- **Repeated images crop natural tiles.** The last tile crops its UVs. A non-finite, reversed,
  overflowing or non-advancing edge omits the whole draw, not the frame; a repeat drawn in place
  appends inline behind a `CachedImageCheckpoint` and restores it on a stall, and any other
  repeat publishes one `AdvancedShape`. A recording quota failure stays the sticky frame error;
  the recording budget bounds tile work.
- **KTX2 uploads** pick their format through `ktx2_native_format`
  ([ADR-0431](../../docs/adr/ADR-0431-image-loads-wait-for-their-slots-by-viewport-level-and-ktx2-decodes-as-an-encoded-image.md)).
  On a device without it the texture cache decodes each level for the upload and drops it once
  written, and a level that does not decode stores a refusal under the image's key, which answers
  every draw from every slot of the context; the cache keeps the `MAX_REFUSALS` most recently
  drawn, and a `Critical` reclaim drops them
  ([ADR-0474](../../docs/adr/ADR-0474-an-image-holds-pixels-or-ktx2-blocks-and-a-ktx2-image-decodes-only-for-an-upload-that-needs-it.md));
  `RasterCounters::ktx2_levels_decoded` and `ktx2_images_refused` count both. A newly uploaded
  texture is marked used for its upload frame, and `TextureKey` separates the entries with levels
  from those without.

Readback families: `painter_images_and_offscreen_results_read_back_as_specified`,
`gradients_read_back_as_specified`, `layer_effects_capture_as_specified`.

## Text

[ADR-0067](../../docs/adr/ADR-0067-engine-owned-glyph-atlas.md): the engine owns the glyph atlas,
and a glyph run is a primitive family of the segment.

- **No shaper.** A paragraph arrives as the `ShapedParagraph` its recorder measured (ADR-0416 §4).
  The engine names no shaping crate, text context or font collection (`the_engine_does_not_shape`).
  The packer of a tile stays behind `resources/glyph_atlas.rs` as `lyon` stays behind
  `record/tessellator.rs`.
- **Recording.** `DrawBatcher::draw_paragraph` registers each run's face
  (`FontRegistry::prepare_run`; a run without a face is warned and skipped), looks each placed
  glyph up in the atlas, rasterises it on first use, and pushes a `GlyphInstance` under the
  scissor, clip expression and opacity every instance gets. `DrawRun::Glyph` keeps its place
  among the other families (`glyph_colour_lands_as_recorded`).
- **A gradient fills glyphs where they stand**
  ([ADR-0509](../../docs/adr/ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md)
  §5, `record/batches/text/fill.rs`). The quad of such a glyph is a `GlyphInstance` whose colour lanes
  hold its place in the box of the text and the index of a header, which stands among the segment's
  gradient stops after the ones it names. A paragraph with a gradient in it is one
  `DrawRun::GradientGlyph`, its plain runs included, drawn in the order and the pass of the others through
  a pipeline of its own that reads the atlas and the stops in one bind group (`gradient_text_reads_back`).
  In the order of the runs it is a glyph run like a plain one, and the two join, so a list with prices in
  gradients among its labels is one draw. A segment with such a run takes no early depth pass, as one with
  a radial gradient takes none.
- **Stripes**
  ([ADR-0528](../../docs/adr/ADR-0528-text-takes-the-stripes-of-its-display-where-its-place-is-opaque.md),
  `record/frame_text.rs`, `record/opaque_place.rs`). For a window whose display has stripes a glyph on the
  grid is a mask of three coverages with the grayscale one in the middle. Once the frame is recorded and
  before `join_runs`, `StripedText::settle` walks each target in painting order and gives stripes to a glyph
  whose place is opaque and shown pixel for pixel; any other draws the middle coverage. A segment with
  stripes draws all its glyphs by the striped twins of their pipelines, which blend by two sources, so a run
  stays one draw. A device without them draws grays (`text_takes_stripes_where_its_place_is_opaque`,
  `each_glyph_shader_draws_the_stripes`).
- **Two routes**
  ([ADR-0430](../../docs/adr/ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md),
  `record/batches/text/route.rs`). Under a `Direct` grid with equal scales, a run of at most
  `MASK_MAX_DEVICE_SIZE` pixels per em draws hinted masks on the grid. Every other run draws
  canonical MSDF slots at `MSDF_CANONICAL_SIZE`, each quad carrying the CTM's linear part, so a
  zoom or spin asks for the same keys every frame
  (`a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place`,
  `each_run_takes_the_route_its_transform_and_size_give_it`). A field glyph whose quad misses the
  scissor records no instance (`a_field_glyph_outside_the_scissor_records_no_instance`).
- **A resting colour glyph draws at its device size**
  ([ADR-0471](../../docs/adr/ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  §2). On a field-route run under a grid with agreeing scales (at rest, or moving by a
  translation the grid carries), the recorder places the run as the grid would and asks the face
  (`FontRegistry::is_color_glyph`) before any key: a colour glyph up to `COLOR_MAX_DEVICE_SIZE`
  (256 px) is rasterised at its device size on the colour page, a larger one is its 256 px image
  scaled about its pen, and one whose image there is wider than the colour-glyph canvas draws
  (its `COLR` paint, or its `SVG ` glyph, whose passes may shrink that side) is the largest size
  that fits, magnified, never its outline as a mask. A run's colour reaches the key of a glyph
  whose `COLR` paint or `SVG ` glyph reads the foreground (`FontRegistry::color_glyph_foreground`). It is culled before it is
  rasterised by the box `FontRasterizer::color_image` says the image lies in. One the atlas
  cannot place draws its 48 px field image and, once that is recorded, is counted in
  `RasterCounters::color_glyphs_unplaced` (`a_resting_colour_glyph_draws_at_its_device_size`,
  `an_oversized_colour_glyph_draws_the_largest_image_that_fits`,
  `a_resting_colour_glyph_is_culled_by_the_box_its_image_lies_in`,
  `an_unplaced_colour_glyph_draws_its_field_image`,
  `a_colour_glyph_neither_image_of_which_is_placed_is_not_counted`). An `SVG ` glyph the subset
  interpreter refuses draws its outline, and the refusal its rasterizer counted is reported once
  in `RasterCounters::svg_glyphs_drawn_as_fallback`, the count of a rasterizer a font reset
  drops carried by the painter (ADR-0476 §4,
  `a_refused_svg_glyph_draws_its_outline_and_is_reported_once`,
  `an_svg_refusal_count_outlives_the_rasterizer_a_font_reset_drops`).
- **Coverage is corrected for the blend in sRGB encoding** (ADR-0471 §1). The atlas uploads
  Skia's correcting table (`resources/glyph_coverage.rs`, `CoverageTable`) as an `R8Unorm` 256 by
  8 texture at binding 3 of its bind group; `glyph_coverage` (`shaders/include/glyph_coverage.wgsl`)
  picks the row from the clamped luma of the instance's encoded colour and corrects a mask's and
  a distance field's coverage in every glyph pipeline
  (`text_ink_gap_between_light_and_dark_narrows`, `both_glyph_pipelines_apply_one_correction`,
  `a_gradient_of_one_colour_is_corrected_as_the_colour_is`,
  `coverage_table_matches_skia_at_sampled_points`). A colour glyph's texels and a shadow's
  silhouette, whose `GlyphPage` (`record/instancing.rs`) marks its coverage uncorrected, are not
  corrected (`a_text_shadow_silhouette_is_not_corrected`,
  `a_text_shadow_over_an_opaque_rectangle_is_the_instanced_shadow`).
- **Text shadows** (`DrawOp::ParagraphShadow`, ADR-0309 §3) draw with `GlyphInk::Silhouette`,
  so a colour glyph casts its coverage. A blurred shadow opens an image-filter layer around its
  glyphs (`FramePainter::draw_paragraph_shadow`), its device sigma clamped to
  `MAX_TEXT_SHADOW_DEVICE_SIGMA`; a style value never becomes a recording error
  (`text_shadows_read_back`).
- **The atlas** (ADR-0413) is `GlyphAtlas<R: GlyphRasterizer>`; the painter's `TextAtlas` owns a
  `FontRasterizer` a font source whose registry holds every face drawn through it, so a key stays
  valid while its source keeps its faces and rasterisation shares no font state with a UI runtime.
- **A font source owns its namespace.** Blob ids are local to the image that shapes a scene, so
  ordinary scenes and those a plugin lends each have a rasterizer, a table of glyphs and an epoch of
  recordings of their own, over the same pages (ADR-0511 §6). A switch between them keeps both
  (`each_font_source_has_its_own_glyphs`, `each_font_source_keeps_its_recordings`); a plugin loaded
  again drops what its source had, since a new face may take an old blob id. A window whose last
  frame drew from another source, or from an earlier load, repaints in full
  (`ordinary_to_plugin_repaints_with_the_new_font`,
  `a_reloaded_plugin_repaints_with_the_new_font`, `plugin_to_ordinary_repaints_with_the_new_font`).
  The plugin source copies admitted fonts into owned bytes (`FontRasterizer::with_owned_fonts`). A
  replaced painter starts from the current source
  (`plugin_fonts_survive_format_replacement`, `plugin_fonts_survive_domain_replacement`,
  `ordinary_fonts_retain_sources_after_replacement`).
- **Bounded glyph placement.** Bearings widen to `i64` before forming a quad
  (`extreme_glyph_bearings_do_not_overflow_before_clipping`). A bitmap past the device's texture
  limit is refused and evicts nothing (`rasterized_glyphs_land_and_equal_keys_share_a_slot`,
  `a_device_oversized_glyph_is_asked_for_again`).
- **A glyph page is made of tiles** ([ADR-0511](../../docs/adr/ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)).
  A tile is a square of 512 texels, or a block of them for a large glyph; it fills once, behind a
  skyline, and goes whole. A new glyph takes the open tile, else a free cell, else a page of twice
  the cells, else, at the device's limit, the cells read longest ago; with none it is dropped for the
  frame (`at_the_page_limit_a_frame_takes_older_tiles_and_drops_only_what_its_own_leave_no_room_for`).
  The end of a frame cleans a page at its limit: the tiles the draw read least go where their glyphs
  packed anew take fewer cells, for the glyphs the frame dropped and to keep an eighth of the cells for
  the next one; for the eighth alone, no tile that a recent draw read whole or a quarter of a cell of
  (`a_page_with_room_between_its_glyphs_is_packed_anew_for_dropped_ones`,
  `text_at_rest_on_a_full_page_is_not_packed_anew`,
  `windows_that_draw_in_turn_keep_their_glyphs_on_a_full_page`,
  `text_larger_than_the_page_leaves_the_same_glyphs_out`). Below the
  limit nothing is evicted, so windows sharing the atlas keep their glyphs and kept recordings across
  each other's frames (`two_windows_whose_glyphs_overflow_a_page_together_grow_it_once_and_rasterize_each_glyph_once`,
  `the_recordings_each_window_keeps_survive_the_other_windows_misses_below_the_page_limit`).
- **A page's records change first and its texture follows.** `GlyphAtlas::send` runs before a frame's
  passes are encoded and after a shrink: a page of another size gets a new texture with its tiles
  copied over on the GPU, in a submission of its own, and then the texels new since the last call
  (`a_page_that_grows_moves_no_glyph_and_sends_no_texel_again`,
  `the_texture_holds_each_glyph_where_its_slot_is`). No pass may be encoded against
  `GlyphAtlas::bindings` taken before it.
- **The pages are in the ledger's cache class** (ADR-0511 §5). Their age is the draw tick of the tiles
  that would have to go to make a page smaller, so a page shrinks under the ceiling and, for tiles no
  draw read in `UNREAD_DRAWS`, without one (`a_page_nobody_reads_gives_its_memory_back`). The atlas
  frame, which advances once per frame of any slot, is a separate clock that holds a tile only while
  the frame that read it is open
  (`a_window_frame_that_presents_twice_closes_an_atlas_frame_per_pass`).

## Layers, effects and compositing

- **A layer composites its whole region with its recorded mode**
  ([ADR-0099](../../docs/adr/ADR-0099-save-layer-region-and-blend.md)). The region is the
  layer's bounds mapped through the transform at `save_layer`, cut by the clip in force; an
  unbounded layer's region is the clip. A mode whose `keeps_destination_under_transparent_source()`
  is false changes every pixel of the region, so an empty `Clear` layer still composites. Under a
  rotation or skew the composite runs over the bounding box with the local bounds as a hard clip.
  Composite quads are not anti-aliased: a pixel is in when its centre is. A composite writes the
  transparent texels too, and only the clip lookup discards (`fold_clip` in
  `shaders/texture_instanced.wgsl`). A
  transform with depth terms is flattened, and one with a perspective row draws its subtree
  through a projective image-filter group
  ([ADR-0437](../../docs/adr/ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)).
  Tests: `a_layer_composites_its_whole_region_with_its_mode`,
  `an_effect_layer_composites_its_whole_region_with_its_mode`,
  `a_removed_translated_src_save_layer_leaves_nothing_behind`,
  `a_removed_destination_affecting_layer_leaves_nothing_behind`,
  `a_change_beside_a_viewport_compositing_layer_matches_a_full_frame`.
- **A layer that changes nothing splices.** A layer `layers::compositor::composites` reads as
  inert (opacity 1, `SrcOver`, not isolated, no tint, filter or clip, no inherited coverage) splices its
  children into the parent under the scissor in force, so a partial frame makes no offscreen a
  full frame does not (`a_backdrop_filter_in_a_clipped_layer_reads_only_inside_the_clip`). Any
  other layer leaves its children unscissored and cuts its composite.
- **Group composites keep their recorded operator.** Save layers and ordered backdrop items
  composite through the shared group path with their mode and captured clip expression. Inherited
  clip membership belongs to the group composite once; a clip prefix does not attenuate both the
  children and the composite (`grouped_clip_prefix_and_destructive_coverage`).
- **A shader mask is an isolated group** in the containing painter's IR: no second painter,
  atlas, pipeline set or submission owner. Its mode combines shader and child inside the group,
  and the result composites `SrcOver` (ADR-0099 §4), so a `Clear` mask leaves the parent's
  backdrop (`layer_effects_capture_as_specified`). A mask's and a backdrop filter's composite
  carries the scissor and clip expression in force when queued.
- **Effects record once** into one ordered stream that window and headless capture share,
  followers included. Unsupported shader or filter input is a typed error, never different
  pixels; singular bounds have empty output. Nesting is admitted before replay (depth 64), and
  cumulative effect sampling per frame against 10⁹ taps (`GpuResources::admit_effect_work`).
- **Clip offscreens and nested filters keep order.** `Clip::AntiAliasWithSaveLayer` opens an
  offscreen bounded by its own scissor, and coverage applies once to the finished group. A filter
  keeps every ordered item; each blur axis reads `BlurAxis::reach` pixels of support
  and morphology `ceil(radius)` up to `MAX_MORPHOLOGY_RADIUS` (512), the one limit
  `MorphPlan`, `support_radius` and the damage closure read, and the input domain is the
  desired output plus the accumulated support of enclosing filters, so distant geometry cannot
  enlarge it. A `Repeat` or `Mirror` blur tiles its whole input, whichever pass of a chain it
  is: where its demand leaves that input along an axis, the frame holds the part a wrapped
  (`Repeat`) or reflected (`Mirror`) tap reads, while the frame stays within twice the demand
  along that axis. Past that a period is cut at the frame's edge and tiles what the frame holds,
  so a strip of any length still draws
  (`a_periodic_blur_tiles_the_whole_period_of_its_input`,
  `a_repeat_blur_over_a_long_strip_still_draws`). A `Clamp` blur that is a chain's first step reads
  a frame of its own, the part of its input nearest to what shows
  (`a_clamped_blur_fills_the_viewport_however_far_its_content_is`); one after another step, or before
  one that colours transparency, shares its frame
  ([gaps](../../docs/gaps.md#a-clamped-blur-after-another-step-ends-a-viewport-away)). Flat and nested inputs
  share one signed root-to-attachment mapping; the pixel spaces are types (`pixel_space.rs`:
  `RootRect`, `AttachmentOrigin`, `TexelRect`, which only `RootRect::in_attachment` derives,
  taken by `CountedPass::set_scissor`). Tests: `foreground_filter_viewport_crop_contract`,
  `foreground_filter_chains_match_independent_nested_layers`,
  `image_filters_keep_nested_opacity_and_both_siblings`,
  `a_clip_inside_an_image_filter_layer_keeps_its_content_and_its_siblings`,
  `foreground_filter_invalid_parameters_refuse_and_recover`,
  `foreground_filter_prepared_quota_refusal_keeps_next_frame_deliverable`,
  `a_morphology_of_radius_600_draws_what_the_plan_says`.
- **A morphology costs the logarithm of its radius** (`record::morph_plan`). The extreme of a window is the
  extreme of the windows that cover it, so each pass takes at most eleven samples a window of the pass before
  it apart: one pass an axis up to a radius of 5, two up to 60 and three up to the greatest, where 62 samples
  a texel stand for the 2050 of one pass over each axis' window (`a_plan_costs_the_logarithm_of_its_radius`,
  `a_morphology_is_the_extreme_of_its_window`).
- **A filter's content ends at the clips inside it.** The pixels a draw, a group or a nested filter may change
  are cut by the clips it is under before they join the bounds a filter is drawn over, so a program, which
  writes all of them, writes none past such a clip (`a_program_filter_draws_inside_the_clips_under_it`). A
  backdrop's box holds what it reads and is not cut. A program's `uv` spans the shapes whole
  (`unclipped_geometric_bounds`), as a tiled blur's period does.
- **One route draws every blur** (ADR-0506). `flui_painting::paint::BlurAxis` halves an axis while
  that leaves a sigma of 1.5 texels or more, so the Gaussian between the halvings and the
  doublings reads at most `BlurAxis::MAX_RADIUS` (10) texels each side of a pixel, for every tile
  mode and ratio of the axes. `filters::blur::Kernel` weighs it on the CPU to the variance the
  levels leave. `record::blur_plan::BlurPlan` plans the passes from the last to the first, each
  writing the texels the next one reads, counted from the root's origin: a blur costs what it
  shows, and a texel covers the same pixels in every frame. The first pass alone addresses the
  tile mode. `filters::blur::apply_blur` draws the plan, and the frame graph sizes its targets and
  weighs its fetches by the same one (`graph::frame::{pass_target_sizes, chain_cost}`).
- **A backdrop filter reads before its children.** Desired output, required input and write clip
  are distinct: a blur reads its kernel halo from the containing target, outside the attachment
  the source is transparent, and the output is written under the inherited clip. Inside a layer
  whose composite a clip cuts, the read is bounded by the whole pixels those clips show
  (`LayerCompositor::composite_clip_bounds`), widened by an image filter between them
  (`a_backdrop_filter_under_an_image_filter_draws_what_the_filter_spreads_into_the_clip`,
  `a_backdrop_filter_filters_the_pixel_a_clip_edge_shows_in_part`). A backdrop runs any image
  filter chain a layer runs, over one copy of what it reads
  ([ADR-0468](../../docs/adr/ADR-0468-a-backdrop-filter-runs-any-image-filter-chain-planned-against-the-live-attachment.md);
  `a_backdrop_chain_equals_the_layer_chain`, `a_backdrop_chain_records_one_copy`,
  `a_backdrop_chain_matches_its_f64_oracle`). `record::filter_chain::lower` lowers the chain
  for both paths: a filter's lengths map to the device through the transform above its layer, and a
  transform step maps the lengths of the steps after it
  (`a_blur_after_a_magnifier_blurs_by_the_magnified_sigma`,
  `transform_steps_compose_lengths_in_their_order`). A kernel the device axes do not hold under that
  map is drawn by the one on them that bounds it (`ImageFilter::device_sigma` and `device_radius` of
  `flui-painting`, ADR-0447 §5; `quarter_turn_backdrops_match_baked_axes`,
  `a_kernel_is_drawn_by_its_lengths_under_the_map_above_it`); the layer is said once, when it is first
  drawn so (`BoundedKernels`, `a_kernel_that_is_not_exact_is_reported_once_for_its_layer`), and a length past the
  greatest a pass draws as that one (`a_length_past_what_a_pass_draws_is_the_greatest_it_draws`).
  A chain of kernels that reads more of its content than any texture holds, as one under a zoom does, is
  drawn from as much of it as one holds: on a layer around what the viewport shows (`painter::filter_demand`,
  `a_subtrees_blur_past_what_a_texture_holds_is_drawn`), on a backdrop the middle of what the chain shows
  (`a_filled_frame_is_cut_before_a_blur_and_refused_before_a_transform`). What a transform step alone
  reads past it is refused (`a_shrink_of_more_than_a_texture_is_refused`).
  On both paths a chain past 16 steps or 8 nested compositions is refused, a layer's as a recording
  error and a backdrop's as `Error::UnsupportedBackdropFilter`, as is a backdrop target outside
  RGBA8, BGRA8 and Rgba16Float. A chain whose transform steps take the map of the lengths after them
  past the finite range is a geometry error. Each leaves its layer out of the frame (ADR-0463 §2)
  (`a_backdrop_compose_past_the_step_limit_is_refused_before_planning`).
  `backdrop::Geometry::plan` (`painter/backdrop/plan.rs`) walks the chain backwards from the
  output, cuts the read to the viewport and the live backing, and sizes each step's frame, at
  lowering and at replay (`backdrop_resize_attachment_coordinates`,
  `moving_steps_draw_on_the_backdrop_as_on_the_layer`); a step that colours transparency draws
  even where no step before it reads the attachment
  (`a_flooding_step_draws_all_that_is_asked_of_it`), and reads that leave the frame range
  are a typed refusal
  (`a_backdrop_chain_whose_reads_sum_past_the_frame_range_is_refused`). Only the last step's
  blur ends at reduced resolution (`a_backdrop_chain_reduces_only_its_last_blur`). A layer
  filter and a backdrop charge the frame by one model, `graph::frame::chain_cost`.
- **`ImageFilter::Transform`** lowers on image-filter and backdrop-filter layers through
  `apply_resample` (nearest, bilinear or Mitchell-Netravali bicubic over an invertible affine
  map); a singular or overflowing map is a typed geometry error
  (`magnified_backdrop_doubles_the_stripes_it_covers`).
- **The render graph** ([ADR-0429](../../docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)):
  `FrameGraph` (owned by `replay::ReplayResources` on `FramePainter` beside `GpuResources`,
  ADR-0458) lowers a frame's image filters, path shadows, layer offscreens and their filter
  chains, advanced-shape foregrounds and backdrop reads onto one `RenderGraph` before replay and
  hands replay each pass's target by `StageId`. Clip masks and an advanced blend's
  backdrop copy take pool textures.
- **Goldens.** The `golden` target holds one frame of each render domain against
  `tests/goldens/`, drawn on the adapter `goldens.toml` names (ADR-0400 §6,
  [testing](../../docs/testing.md#engine-goldens)).

## Damage and the retained target

- **Damage is the scene's patch footprint** (ADR-0304 §5, §7): `flui_layer::DamageRegion` is
  `Unchanged`, a `Region` of up to `Region::MAX` disjoint rects, or `Full` with its `FullReason`,
  matched with no wildcard.
- **A region is drawn rect by rect or under its box**, whichever `frame/region_cost.rs` predicts
  cheaper from culled walks (`CHUNK_COST`, `PIXEL_COST`, `PASS_COST`;
  `a_region_is_redrawn_the_way_predicted_cheaper`,
  `a_region_redrawn_under_its_bounding_box_matches_a_full_frame`). Each pass clears its own rect under
  its own scissor and walks the scene culled by it; no pixel outside the rects is written and
  every chunk meeting a written pixel draws there once, in paint order
  (`region_frames_match_a_full_frame`).
- **Damage closes over backdrop readers rect by rect**
  (`FrameProtocol::include_backdrop_dependencies`), at most `Region::MAX` rounds before a full
  repaint. A reader in the gap between rects is left as drawn
  (`a_backdrop_reader_in_the_gap_between_a_regions_rects_is_left_alone`,
  `a_backdrop_effect_in_the_gap_between_a_regions_rects_is_left_alone`); a backdrop group lies in
  one rect and captures at its first writing member
  ([ADR-0230](../../docs/adr/ADR-0230-backdrop-groups.md);
  `a_backdrop_group_takes_one_rect_of_a_region_frame`,
  `a_backdrop_group_outside_the_damage_still_captures_at_its_first_member`). Backdrop snapshots are
  keyed by pass, so no pass reads a capture another pass took before it cleared its rect. A
  destination-reading shape across a rect is redrawn whole (ADR-0304 §6,
  `a_destination_reading_shape_across_a_region_pass_is_redrawn_whole`).
- **A partial frame never renders into the swapchain**
  ([ADR-0087 §4](../../docs/adr/ADR-0087-raster-contract-and-cpu-backend.md)): wgpu exposes no
  image age, so `damage::plan_frame` sends it into `RetainedTarget`, blitted whole to the surface.
  A full frame renders directly and invalidates the target; the next partial frame renders in
  full into it. A surface without `COPY_SRC`, and one whose output encoding is not the identity
  (wide gamut, HDR), always goes through the target (`Configured::needs_intermediate` in
  `surface/slot.rs`; `a_window_that_offers_copy_src_draws_a_full_frame_straight_into_its_texture`).
- **A retained frame draws in place inside its one submission**
  ([ADR-0464](../../docs/adr/ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md),
  superseding [ADR-0100](../../docs/adr/ADR-0100-prepared-gpu-work-and-retained-frame-commit.md)'s
  candidate copy). `RetainedTarget` holds one image per slot: a partial frame repaints its damage
  rects in place (opening a 64 px-rounded four-sample attachment over the damage rect, or over the
  rects in it that hold edges, and copying only those back
  when a pass holds tessellated edges, ADR-0454 §3, ADR-0482), clears `valid` immediately before submission,
  and restores `valid` only on a clean error-scope verdict (ADR-0460 §1); a pre-submission failure
  writes nothing and leaves the image intact, a fault clears `valid` and forces a full retry, and
  an invalidated source returns `MissingRetainedSource`. Every configuration of the surface (a
  resize, a reconfigure, a restore) invalidates the content; a release and a device rebuild drop
  the target (`WindowSlot::release`, `WindowSlot::rebuild`), while a hidden window keeps its
  retained image valid until critical memory pressure so live window snapshots answer without
  drawing a frame (`an_invalid_target_promotes_to_full`,
  `a_faulted_retained_frame_clears_valid_and_recovers_with_a_full_frame`,
  `a_hidden_window_answers_its_snapshot`).
- **A window snapshot copies the retained working image without drawing a frame**
  ([ADR-0472](../../docs/adr/ADR-0472-a-window-snapshot-is-a-ticketed-copy-of-its-retained-image-answered-once-on-the-owners-thread.md)):
  `RasterSender::snapshot` routes a ticketed `SnapshotTicket` copy over the slot's bounded
  lifecycle queue, never the coalescing frame inbox. The executor submits a standalone
  texture-to-buffer copy into a per-request staging buffer capped at `MAX_SNAPSHOT_BYTES` (64 MiB),
  maps it via non-blocking `map_async` whose callback rings the executor doorbell, unpacks mapped
  rows in bulk (`copy_from_slice` per row), and writes the answer into the slot's separate
  four-place snapshot record beside the frame settlement ring. A map not complete within
  `SNAPSHOT_MAP_DEADLINE` (2 s) answers `TimedOut` and drops its staging buffer without pooling.
  A slot without a valid retained image answers `NoImage`; the owner retries once after a frame
  stamped with `SceneSnapshot::keep_image`.
- **A present names what the frame redrew.** `FrameProtocol::run` answers the plan's rects in
  device pixels, clamped to the surface, or none for a full frame
  (`frame::present_damage::PresentDamage`), and the window slot hands them to
  `Queue::present_with_damage`. They are measured against the last present, not against what
  the acquired swapchain image held: every frame writes its whole swapchain image, so the image's
  age plays no part, and the damage tracker resets only when a frame presents
  (`a_window_frame_presents_the_damage_its_plan_redrew`).
- **Presentation copies when it can.** The blit copies bytes when the surface supports
  `COPY_DST` and matches format and extent, and otherwise draws through the shader blit
  (`retained_presentation_preserves_bytes_and_fallbacks`).
- **Every clear of a frame writes the scene's background**
  ([ADR-0469](../../docs/adr/ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md)
  §2): `frame::clear::ClearColor` is the version's `SceneBackground` as the target shows it,
  `(0, 0, 0, 0)` for a transparent background on a premultiplied surface or an offscreen texture
  and the fallback colour on any other surface. The full clear, the offscreen and headless
  clears and a window's present blit read it; a render or a test or bench blit with no scene's
  version clears to `ClearColor::default`, white. A partial frame clears each damage rect with
  one triangle over the attachment under the rect's scissor, blending off, so a transparent
  background needs no dual-source blending. The clear runs just before the first pass that loads
  the rect, in a one-sample pass of its own (`ReplayContext::clear_waiting_rect`), or is the load
  of the rect's four-sample attachment when that pass comes first (ADR-0454 §3, ADR-0464 §4). The
  region's rects are disjoint, so no clear reaches what another rect drew, and a backdrop or a
  destination-reading blend inside a cleared rect reads the background (`damage::begin_partial`,
  `replay::background_clear`; `a_frame_counts_the_gpu_work_it_encodes`,
  `transparent_background_clears_alpha_zero_on_full_and_partial_frames`,
  `a_mid_tone_background_clears_a_partial_frame_as_the_full_frame_does`,
  `a_destination_reading_first_draw_sees_the_damage_cleared`,
  `opaque_background_and_headless_default`).
- **A window slot chooses its surface's alpha mode at attach** (ADR-0469 §3): `PreMultiplied`
  for a window whose material is available now (`SlotConfig::may_show_material`, which the app
  runner sets from `capabilities.material().is_available()`) on a surface offering it, else
  `Opaque` when offered, else `Auto`, never `Inherit` or `PostMultiplied`
  (`alpha_mode_is_chosen_at_attach`). A transparent background on any other mode clears to its
  fallback and logs `background_downgraded` once per attached surface, reset when the surface is
  released (`downgraded_transparent_clears_to_fallback_once`,
  `a_window_clears_its_frames_to_the_background_its_surface_can_show`).
- **Damage rounds outward** by a pixel for anti-aliasing (`DamageRect::try_covering`).
- **A lent scene repaints in full.** `RasterExecutor::render_immediate` renders a scene no
  producer accounted for, invalidates the target and makes the next frame full, since the owner
  plans damage against the version the raster side acknowledged (`RasterBase`).

Tests: `src/tests/damage_readback.rs` through the crate-private `RetainedCapture`, which runs the
renderer's own `FrameProtocol`; `damage::tests::plan_frame_table`.

## Surfaces and colour

- **A window's surface owns its target**
  ([ADR-0063](../../docs/adr/ADR-0063-the-renderer-owns-its-surface-target.md), ADR-0305 §2).
  `GpuContext::bootstrap` and `SurfaceFactory::create` take an owned `Arc<dyn SurfaceTarget>`,
  and `SurfaceLease` drops the surface before the target (`surface_factory_rejects_borrowed_window`,
  `drop_order_is_surface_before_target`). The factory refuses a target on another display before
  wgpu sees it. A slot attaches unconfigured and its first size configures it.
- **A window composed of layers never shows an empty swap chain** (`surface::layers`,
  [ADR-0500](../../docs/adr/ADR-0500-a-window-shows-a-swap-chain-once-it-holds-a-frame.md)). Where
  the target answers `SurfaceTarget::layers`, a DX12 window on the Win32 host, every configure the
  slot asks for makes a surface on a layer the window does not show, and the window goes to it after
  its first present, once the GPU finished it. The one before lives until then
  (`a_resized_window_shows_its_last_frame_until_one_of_the_new_size_is_presented`). Only an acquisition
  that finds the surface outdated, lost, suboptimal or invalid configures in place, answers wgpu's DX12
  backend does not give of a configured surface. A swap chain made while the size keeps changing has room
  (`Configured::chain_on_resize`), so `Configured::extent`, the size of the frame, may be smaller than
  the chain; the blit then runs the frame's last column and row on into the rest.
- **The swap mode and the pacing pick the present mode** (`surface::pacing::SwapChoice`,
  [ADR-0462](../../docs/adr/ADR-0462-an-application-chooses-a-swap-mode-and-the-engine-resolves-it-against-the-surface-and-reports-what-it-got.md),
  [ADR-0356](../../docs/adr/ADR-0356-a-surface-its-compositor-paces-presents-without-waiting-on-the-compositor.md)):
  where the display paces, the first mode of the application's `SwapMode` row the surface offers
  (`Paced` `[Fifo]`, `Adaptive` `[FifoRelaxed, Fifo]`, `Newest` `[Mailbox, Fifo]`, `Tearing`
  `[Immediate, Mailbox, Fifo]`); where the compositor does, `[Mailbox, Immediate, Fifo]` whatever
  was asked. Who paces is read once from `SurfaceTarget::frame_pacing`. The slot owns the
  choice: a configure in a mode other than `Fifo` runs inside a validation error scope, and an
  error that names the present mode (wgpu's `UnsupportedPresentMode`) drops that mode for the
  slot's life, so every configuration after (a resize, a latency change, a restore, a rebuilt
  device) resolves without it; that refusal is no frame fault. Any other configure error (a lost,
  outdated or invalid surface) keeps the mode and configures once more outside the scope, so it
  takes the path a `Fifo` configure's does, and a present is never scoped. The slot commits a
  configuration and its choice only once the surface took them, so an unwinding configure leaves
  the slot naming what the surface holds. Each presented frame's `FrameOutcome::grant` names the
  grant.
- **Acquisition escalates.** `Outdated`, `Lost` and `Validation` reconfigure and ask once more,
  and the second answer is the frame's. `surface::present::acquire_surface_texture_with` decides
  what that answer is: a texture with what its surface is owed once it is presented
  (`Acquired::Texture`, `AfterPresent`), an occluded window, or the frame's error, which is
  `Timeout` or, after the reconfigure, `SurfaceLost` for a surface still outdated,
  `SurfaceValidation`, and `SurfaceReplacementNeeded` for one still lost. No step of the seam's
  backend returns a failure: `wgpu::Surface::configure` returns nothing and hands a configuration
  it refuses to the device's error handler, which logs it, so the seam counts a refused configure
  as made. A texture acquired `Suboptimal` is owed one configure per episode: `AfterPresent`
  borrows the episode its acquisition read (`SuboptimalEpisode`), and its `settle` configures the
  surface right after the present (`acquisition_reconfigures_once_and_reports_what_stays_wrong`).
  `WindowSlot::present` asks only a surface the slot holds configured. It drops a surface that
  needs replacing, so the owner makes a new one and sends it in a `Restore` (the executor makes
  surfaces only on a window's layers, ADR-0305 §2, §8), keeps every other, and answers an occluded
  window `NotShown`,
  never `NoDamage`
  ([ADR-0068](../../docs/adr/ADR-0068-frame-disposition-replaces-the-presented-bit.md) §1;
  `a_window_frame_without_a_texture_answers_its_acquisition`). With a texture it plans again,
  since the acquisition may have configured the surface
  (`a_window_frame_whose_acquisition_configured_its_surface_paints_in_full`), and after a
  configure `settle` made it runs a second pass of the same frame over the same scene, in full,
  whose answer is the frame's: a second present, or what that pass's acquisition came to, the
  repaint staying owed (`a_suboptimal_window_frame_presents_configures_and_presents_once_more`,
  `a_second_pass_without_a_texture_answers_for_its_frame`). The episode is a field of the slot's
  configuration, so a configuration derived again from the surface's capabilities starts a new one
  and a released surface leaves none. The slot's frame tests run on wgpu's no-op backend, whose
  surface hands out no texture and whose adapter refuses every surface configure. A scripted
  acquisition (`testing::AcquireScript`) hands the slot an offscreen texture of its
  configuration's size, format and usage in place of the surface's; a test that reads what wgpu
  refused (`testing::RefusedCalls`) counts by the refused configures the ones the slot made, and
  fails on any other refused call. What only a surface's own texture reaches is a
  [gap](../../docs/gaps.md#no-engine-test-presents-to-a-surface).
- **Backends are additive.** The `vulkan`, `metal`, `dx12`, `webgpu` and `gles` features pass
  through to wgpu and are unified per target by `Cargo.toml`, whose per-target entries must stay
  non-optional or every `Instance::new` panics. `device::backend::Family::order` tries each in
  turn on an instance of its own (ADR-0244 §1): Vulkan then GLES 3.0, WebGPU then WebGL2 (with
  `webgl2`, [ADR-0404](../../docs/adr/ADR-0404-the-webs-webgl2-fallback-is-a-feature-an-application-names.md)),
  Direct3D 12 then WARP, Metal alone. `Error::NoSupportedGpu` names each one tried with the
  step that refused it (`BackendRefusal`: no adapter, no surface for the window, device refused)
  and wgpu's words beside it, and `WGPU_BACKEND` narrows the order. The device chosen reports
  itself (`GpuDevice::report`, `GpuContext::device_report`): the backend of the adapter that
  answered (hardware Direct3D 12 answered by WARP reports WARP), its adapter, whether that
  adapter is software (WARP, or a driver on the CPU such as lavapipe and llvmpipe) and each limit
  the adapter lowered from what `device::adapter::negotiated_limits` asks for. The context reads
  it from its adapter, so after a rebuild it names the adapter the rebuild got, and answers none
  while its device is lost. The executor reads `RasterBackend::device_report` each time the
  device's health moves or another device is installed, into the record its
  `DeviceReportReader` reads from any thread; `AppHandle::device_report` is that reader. The
  `gpu_device_installed` log runs once an install is committed. `lib.rs` refuses wasm32 with
  atomics under `fragile-send-sync-non-atomic-wasm`.
- **Colour is negotiated, then converted at presentation**
  ([ADR-0256](../../docs/adr/ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md)).
  2D shaders blend in extended-range sRGB-encoded space. `SurfaceColor` negotiates `Hdr`, then
  `WideGamut`, then `Srgb8` against the adapter's formats and colour spaces (`surface/color.rs`);
  `WideGamut` takes a 10-bit, then an FP16, `DisplayP3` pair before an 8-bit one, and a PQ signal
  places SDR white at the display's reported white, 203 nits without one (ADR-0470 §5,
  `wide_gamut_prefers_a_deeper_p3_pair`, `pq_white_follows_the_display`);
  an 8-bit sRGB surface renders directly (`OutputEncoding::Identity`), and a wide-gamut or HDR
  one renders into a working target converted in the blit (`present_transform.wgsl`,
  `OutputEncoding::Transform`). The display's range and headroom come from the platform's
  `DisplayColor`, and wgpu's `DisplayHdrInfo` only without one
  (`the_platform_colour_decides_the_display_state_over_the_surface_report`); a headroom no more
  than white, or not finite, is SDR
  (`hdr_on_a_display_without_headroom_falls_to_wide_gamut_then_srgb`). A slot keeps the newest
  report and every later configuration resolves it (`WindowSlot::set_display_color`,
  `a_windows_colour_and_latency_reach_the_backend_once_a_turn`). Incompatible capabilities return
  the nonretryable `UnsupportedSurfaceColorConfiguration` before a configuration commits.
- **The `testing` feature** gates the readback suites and bench scaffolding, off by default and
  outside the public API. With `FLUI_REQUIRE_GPU=1` a missing adapter fails a suite instead of
  skipping it; `WGPU_BACKEND` pins the backend every test instance reads.

## Open items

Open engine work is listed in [`docs/gaps.md`](../../docs/gaps.md).
