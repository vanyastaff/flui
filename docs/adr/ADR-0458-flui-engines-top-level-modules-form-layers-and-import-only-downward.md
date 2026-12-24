# ADR-0458: flui-engine's top-level modules form layers and import only downward

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-16
- **Supersedes:** [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  §1 for the owner of `FrameGraph` only: `replay::ReplayResources`, owned by `FramePainter` beside
  `GpuResources`, replaces `GpuResources` (§3 M12)
- **Related:** [ADR-0006](ADR-0006-c-ir-record-replay-seam.md) (the record/replay seam this order
  makes a module boundary), [ADR-0217](ADR-0217-interaction-module-layers-and-pointer-assembly.md)
  (the same rule for `flui-interaction`'s modules), [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  and [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  (which rung holds a rule about one crate's sources), [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (§5, one creation seam for pipelines), [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (whose `FrameGraph` moves from `GpuResources` to `replay::ReplayResources` under §3 M12)
- **Revised:** 2026-12-24: the warm-up is `gpu_context`'s, above `blit` (§1, §3 M8); `shaders` is
  on row 0, below `device`, whose `ShaderModules` finds a compiled module by its `ShaderText` (§1)
- **Sources:** `google/skia@7888148c779c`, `flutter/flutter@3.50.3`, `linebender/vello@237b71a3e096`,
  `bevyengine/bevy@v0.17.0`, cited inline

## Context and problem statement

AGENTS.md ("Rules a reader holds") states that a crate's top-level modules import in one
direction. No program holds that rule for `flui-engine`, and its 20 top-level modules do not
follow it. The facts below come from a `syn` walk of every source file outside test code at
`70ca2dced6`, under the rules of §2 (grouped `use crate::{…}` imports, `super::` paths, macro
bodies, crate-root re-exports and inherent impls included):

| Fact | Evidence |
|---|---|
| 155 of the 380 possible directed edges between the 20 modules exist, and 38 pairs of modules name each other | the walk's edge list |
| Under the order of §1, 44 module pairs point upward or across a row, through 131 distinct items; §3 names the move that removes each pair | the same list against §1 |
| 8 inherent impls sit outside the module that defines their type: `impl GpuReplay` in `layers/offscreen.rs:41`, `layers/image_filter.rs:36`, `painter/backdrop.rs:553`, `scene3d.rs:132`, `scene3d/{ahead,cards,pbr}.rs`, and `impl GpuContext` in `device/probe.rs:82` | the walk's impl list |
| Modules on or below `frame`'s row name it 111 times, and 106 of those name GPU encoding primitives (`FrameEncoder`, `CountedPass`, `RenderTarget`, the encode worker) that share a module with the damage protocol | `frame/encoder.rs`, `frame.rs:22,56`, `frame/encode_worker.rs:83` |
| `PipelineSet` holds one typed field per pass, so `pipelines` names the pipeline types `filters`, `replay` and `scene3d` define, while those passes build through `pipelines` | `pipelines/set.rs:99-105`, `filters/pass.rs:146-156` |
| The Command IR names data that other modules define: `graph::frame::StageId`, `scene3d::SpatialOp`, `replay::clip_mask::{MaskNode, MaskEdge}`, `filters::image_source::ImageSourceFilter`, `filters::resample::{ResampleFilter, Homography}`, `layers::compositor::LayerCompositor` | `record/command_ir.rs:246,1013,1089`, `record/clip_chain.rs:4`, `record/batches.rs:224` |
| The frame lowering computes stage geometry with functions that replay also calls, defined in `painter`, `replay`, `layers` and `filters`, and asserts that the two agree | `graph/frame.rs:26-32,251,313-316,686` |
| `GpuResources` owns replay's state across frames: `FrameGraph`, `LutCache`, `Scene3dResources`, `SceneImageHolder` | `resources.rs:113-123` |
| `FramePainter` holds record state and replay state in one struct (24 fields) | `painter.rs` |

The cause is one shape: modules are grouped by feature (filters, scene3d, frame), and a feature
module holds the data the recording names, the state its pass keeps and the GPU code that runs
it. Such a module sits below the recording and above it at once. The question: in what order do
the engine's modules depend on each other, and what holds that order?

## Decision drivers

- **A reader opens one file without the conversation.** Which modules a file may name follows
  from where the file sits.
- **One owner per piece of state and per kind of thing** (ARCHITECTURE.md principles 1 and 2):
  GPU encoding, pipeline creation, IR data and frame protocol each have one home, and an order of
  operations has one function that holds it.
- **Rules are types** (ADR-0303): the compiler first, then a lint, then a test of the owning
  crate; ADR-0371 removed only the `xtask` rung.
- **A feature added later costs one place per concern**: a new filter or pass adds its IR data
  to the recording and its GPU code to its pass, and edits no lower module.
- **The moves must not stall other engine work:** several engine branches are open at once.

## Considered options

1. Keep feature modules and document the graph as it is.
2. Write the order down and let readers hold it, as ADR-0371 does for rules no lower rung states.
3. Horizontal layers in one crate, held by a test of `flui-engine` with an exception list keyed by
   item that only shrinks; lower rows are generic seams, and a pass's typed state lives with the
   pass.
4. One crate per row (`flui-engine-device`, `-record`, `-replay`, …), the compiler holding the
   order.
5. Feature modules kept, each split into a data half below the recording and a GPU half above
   it.
6. Option 3 with `pipelines` keeping every typed pipeline object (Impeller's `ContentContext`).

## Decision

Chosen option: 3. Every upward pair has a move (§3), so the order is reachable; a test holds it
on every pull request; and it is the prerequisite of option 4, which can be weighed once the
order holds (§ Pros and cons).

### §1. The order

Lowest first. A module imports only modules on a lower row; modules on one row do not import
each other. The crate root (`lib.rs`) sits above every row.

| Row | Modules | What lives there |
|---|---|---|
| 0 | `error`, `pixel_space`, `pulse`, `shaders` | the error type and `BackendFailure`, pixel spaces, the signs of life a thread gives an owner that waits for it (ADR-0305 §9), WGSL sources (`ShaderText`) and the shader variant keys (`PipelineKey`, `CoverageShaderSources`) |
| 1 | `device` | the device, queue, domain, adapter and backend choice, instance policy, GPU timers, phase clock (`Phase`, `PhaseClock`, `ContentPhases`), `ClearColor`, `Samples` (and `StrokeDepth` when added), device health and requests, and the encoding primitives (`FrameEncoder`, `CountedPass`, `DebugGroups`, `RenderTarget`, `EncodeWorker`, readback) |
| 2 | `resources` | pools, the image texture cache and atlas, mipmaps, KTX2, external textures, the glyph atlas, memory admission |
| 3 | `record` | the Command IR and every datum it names (stage ids, spatial ops, clip-chain masks, filter descriptors, the layer compositor), the state stack, batches, tessellation, the recording and path caches, and the stage geometry the lowering and replay share |
| 4 | `pipelines` | the kept driver cache (`PipelineStore`, `PIPELINE_CACHE`), program registration (`ProgramDraws`, `ProgramTable`), and the variant, run, effect, texture and fragment-program builders over `record`'s vertex formats |
| 5 | `graph` | the frame graph and the lowering of a recording onto it |
| 6 | `filters` | the filter passes and their pipeline types (`PassSet` included) |
| 7 | `replay` | `GpuReplay` with every method it has, `ReplayContext`, `PipelineSet`, `PipelineLibrary`, the warm-up list, the replay passes, 3D replay with its resources and pipelines, and `ReplayResources`, the replay state kept across frames |
| 8 | `painter` | `FramePainter` and its recording API, 3D recording included |
| 9 | `layers` | the scene walk, the dispatcher, the entry that runs a display list through a painter |
| 10 | `frame`, `blit` | the damage protocol, the retained target, the frame plan, `PresentOutcome`; the presentation blit and the output colour transform |
| 11 | `surface` | window slots, acquire and present, `FontReset` |
| 12 | `executor` | the raster protocol over a `RasterBackend` |
| 13 | `gpu_context` | the context every slot shares, its bootstrap, the warm-up's queue and threads (ADR-0513 §4) and the device probe |
| 14 | `headless` | a context with offscreen slots |
| 15 | `testing` | the test kit |

`scene3d` leaves the list: its IR is `record`'s, its replay is `replay`'s and its recording API is
`painter`'s (§3, M9 and M11).

### §2. What an import is

An edge from module A to module B is any of:

- a path in A's code that resolves to B: `crate::B`, a `self::` or `super::` path walked from the
  file's module path (inline `mod` blocks included), a group or glob of a `use`, a path inside a
  macro's tokens (`crate :: B`), or a crate-root name, resolved through the root's `pub use` to the
  module it re-exports;
- an inherent `impl` in A of a type B defines.

Code is a test's when every `cfg` above it can hold only under `test` (`cfg(test)`,
`cfg(all(test, …))`), and a file is a test's when the `mod` item that reaches it is. Any other
`cfg` (`feature = "testing"`, `any(test, …)`, a target) is production code and is read.

A `pub use` in a public module (`device`, `executor`, `surface`) forms a public path and is not
an edge of that module. A path that reaches an item through such a re-export (or through any
`use` alias) is an edge to the module that defines the item, which the test resolves by following
the re-export: `crate::device::GpuInit` in `resources` is an edge to `gpu_context`. The public
paths of the crate stay as they are, `device::DeviceProbe` and `device::GpuInit` included, though
both hold a context and surfaces and so live on row 13.

### §3. The moves

Each move is its own change and removes the pairs it names. "To row N" places the item in the
module of that row the table of §1 names for it.

| Move | What moves | Pairs it removes |
|---|---|---|
| M1 | `frame::encoder` with `frame::debug_group` (`DebugGroups`, `GroupDepth`, which the encoder holds), `frame::phases` (`Phase`, `PhaseClock`, `ContentPhases`), `frame::clear::ClearColor`, `frame::RenderTarget` (its pass opener, the `impl` block of `frame::sample_pass` with `begin_pass` and `PassGpu`, names `PipelineSet` and `GpuResources` and goes to `replay` with M11, since an inherent impl may sit in any module of the crate), `frame::encode_worker` and `headless::{readback_rgba, readback_texels, map_for_read}` to `device`; `GpuWork` and `RasterCounters` named at `flui_foundation`, not through `frame`'s re-export | blit, device, filters, layers, replay, resources, scene3d → frame; gpu_context, resources → headless |
| M2 | `frame::protocol::FontSource` to `painter` (with M1's `ContentPhases` and `ClearColor`) | painter → frame |
| M3 | `DeviceRequestId`, `DeviceWaker`, `DeviceHealth`, `DeviceRetryStats`, `DeviceSnapshot`, `GpuFrameTime` from `executor` to `device` | device → executor |
| M4 | the probe procedure and `DeviceProbe` to `gpu_context` beside `GpuContext::bootstrap`; `DeviceRecipe` to `device`; `surface::factory::instance_descriptor` and `surface::present::dx12_options` to `device` | device → surface, device → gpu_context |
| M5 | the domain holds submitted external textures through a keep-alive type of its own that `resources`' lease converts into | device → resources |
| M6 | `BackendFailure` to `error`; `impl From<DomainError> for Error` to `device` | error → device |
| M7 | `PipelineKey` and `CoverageShaderSources` to `shaders`; `Samples` (and `StrokeDepth` when added) and `PipelineDevice` to `device`; `YuvConversionKey` to `resources` | shaders → pipelines, record → pipelines, resources → pipelines |
| M8 | `PipelineSet`, `PipelineLibrary`, the warm-up list (`pipelines/deferred.rs`) and the pass calls of `pipelines/effects.rs` to `replay`; `PipelineWarmup` to `gpu_context`, since what presents a frame (`blit`) is in its queue; `pipelines/filters.rs` (`PassSet`) to `filters`; `Scene3dPipelines` to `replay`; the device-limit checks of `PortableCoveragePipeline` and `clip_mask` to `pipelines`; filter pipeline types stay in `filters` | pipelines → filters, replay, scene3d |
| M9 | `StageId`, `SpatialOp` with `SpatialPayload` and `IsolatedSurface`, `MaskNode`, `MaskEdge`, `filters::image_source`, the descriptor half of `filters::resample` (`ResampleFilter`, `Homography`, `mapped_bounds`), `MAX_RECYCLED_SEGMENTS`, and `layers::compositor` to `record` | record → graph, scene3d, replay, filters, painter, layers; graph → scene3d |
| M10 | the stage geometry the lowering and replay share to `record`, one copy: `backdrop::Plan`, `backdrop::Geometry`, `ShadowTile`, `tight_attachment_bounds` as a function over the op, `pass_target_sizes` with `blur_target_sizes_with_terminal`, `chain_cost` with `blur_sampling_work_with_terminal` | graph → painter, replay, filters |
| M11 | every `impl GpuReplay` block and the `impl RenderTarget` block of `frame::sample_pass` to `replay`, with `backdrop_backing`; the rest of `scene3d` (`Scene3dResources`, `kept` with `SceneImageHolder<Id>` generic over its slot key as `record::cache::DrawnLineages<Id>` is, cards, PBR, the scenes ahead) to `replay`, and `scene3d/record.rs` to `painter` | replay → layers, painter, scene3d; scene3d → executor, replay, painter |
| M12 | `FrameGraph`, `Scene3dResources`, `SceneImageHolder` and `LutCache` from `GpuResources` to `replay::ReplayResources`, an instance `FramePainter` owns beside its `GpuResources`; `lower_frame` moves with the graph; `admit_foreground_filter` stays in `resources` and takes the sizes it charges, not IR passes | resources → graph, scene3d, filters, record |
| M13 | `FramePainter::record_isolated_2d_surface` (`painter.rs:1112-1164`) to `layers` | painter → layers |
| M14 | `surface::color` (`OutputEncoding`, `OutputParams`, `OutputTransform`) to `blit` | blit → surface |
| M15 | `PresentOutcome` to `frame`, `FontReset` to `surface` | frame → executor, surface → executor |
| M16 | `RasterExecutor`'s default type parameter to the crate root: `executor::RasterExecutor<B>` has none, and `lib.rs` exports `type RasterExecutor<B = GpuContext>` | executor → gpu_context |

M12 keeps one function for the order a reclaim needs: the graph's bindings, the replay's clip
masks and the 3D textures held live go back to the layer pool before the memory ledger's
eviction runs over the pools
([ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
§4), so the pool's idle textures can go with them. The pools, the LUT cache and the 3D caches are
holders of that ledger, which ages and evicts them; the replay's resources keep no pass or level
of their own: their `reclaim` returns the frame's textures and drops every binding and scratch
capacity, whenever the ledger's release asks. Every reader of these fields is
replay code once M11 lands, so the state sits on replay's row and not on `FramePainter`'s.

After these moves `record` cannot name `graph`, `replay`, `painter` or `layers`, so the seam of
ADR-0006 is a module boundary. How `FramePainter`'s own fields divide between its recording and
its replay is the record/replay direction's decision, made under this order.

### §4. The exception list

The test of §Confirmation carries one entry per (from, to, item) that still crosses the order,
each naming the move of §3 that removes it. A crossing with no entry fails the test, and so does
an entry that no crossing uses, so the list only shrinks and a move deletes its entries. A new
use of an item that already has an entry passes until its move lands; the move relocates the item,
so every use moves with it. The change that removes the last entry deletes the list.

### Consequences

- Good, because each module's row says what it may name, and a new crossing fails a test on the
  branch that adds it.
- Good, because GPU encoding, pipeline creation, IR data, frame protocol and replay state each get
  one home, and the reclaim order one function.
- Good, because a new pass edits `record` for its IR and its own module for its GPU code; no
  lower row names it.
- Good, because the record/replay seam is held by the module order.
- Bad, because the moves touch most engine files; each lands on its own between the open engine
  branches.
- Bad, because a feature spans modules by design: 3D is `record`'s IR, `replay`'s GPU code and
  `painter`'s recording API, and a filter is `record`'s descriptor and `filters`' pass.
- Bad, because a test resolves names itself, following re-exports and aliases as §2 says, where
  the compiler would resolve them; a form of reference the test does not follow is an edge it
  misses, and a cycle the compiler would refuse is found only by the test.
- Neutral, because the crate's public paths stay as they are (§2).

### Confirmation

A test of `flui-engine`, `top_level_modules_import_downward` in `crates/flui-engine/tests/`, holds
the rows of §1 and the exception list of §4. It reads each source file with `syn` (a
dev-dependency on the workspace's `syn` with its `full` and `visit` features), collects the edges
of §2, and fails on:

- an edge to the same or a higher row with no exception;
- an exception that no edge uses;
- a top-level `mod` in `lib.rs` with no row;
- an inherent `impl` outside the module that defines its type, unless excepted.

Its reading of a `use` tree follows `crates/flui-platform/tests/area_imports.rs`; it adds what
that test does not need: module paths per file for `super::`, the `cfg` rule of §2, crate-root
names, re-exports followed to the defining module, and inherent impls. ARCHITECTURE.md's module
map states the rows of §1.

## Pros and cons of the options

### 1. Keep feature modules and document the graph

- Good, because nothing moves and no branch collides.
- Bad, because AGENTS.md's rule stays broken for the largest crate and every new file is free to
  add a cycle.

### 2. Readers hold the order

- Good, because it adds no test and is ADR-0371's default for a rule no rung states.
- Bad, because readers already hold the rule AGENTS.md states, and 38 pairs of modules name each
  other: the rung failed here. ADR-0303 leaves a test of the owning crate as a rung, and
  `area_imports.rs` is one.

### 3. Horizontal layers, generic lower rows, held by a crate test

- Good, because every crossing has a move (§3), and each move lands on its own.
- Good, because lower rows stay generic: the creation seam is in `pipelines`, and each pass owns
  its typed pipelines, as Graphite's `PipelineManager` and Bevy's `SpecializedRenderPipeline` do.
- Bad, because the moves are many and touch busy files.
- Bad, because a test is a weaker rung than the compiler (Consequences).

### 4. One crate per row

- Good, because the compiler holds the order and the rows build in parallel. Vello holds its
  layers this way (`vello_common` below `vello_cpu` and `vello_gpu`), and Impeller holds them as
  GN targets (`impeller/display_list/BUILD.gn:51-58`), so a cycle is a build error in both.
- Bad, because it needs every move of §3 first: a crate cannot name a crate above it. Option 3 is
  its first part.
- Bad, because an item a row hands up becomes `pub` in a published crate. About 390 distinct items
  are named across top-level modules today, and each crossing a row boundary would join a
  crate's public surface. ADR-0006 rejected a separate IR crate on the same ground: no second
  consumer.
- Neutral, because the build-time gain is not measured; the crate's build time is measured before
  and after the moves, and option 4 is revisited with those numbers once the order holds.

### 5. Feature halves

- Good, because a feature stays in one directory.
- Bad, because the order holds inside each feature but not between them: `pipelines`, `frame`
  and `resources` are not features and keep their cycles.
- Bad, because the test has to know each feature's halves, a rule per feature.

### 6. Typed pipelines in `pipelines`

- Good, because every pipeline object stays in one module.
- Bad, because `PipelineSet` gains a field and a type for each new pass, so every feature edits
  the lowest row that builds pipelines, which must then name each pass's types. Impeller's
  `ContentContext` carries the same pull.

Visibility (`pub(in …)`) cannot state the order: a module sees every item of its ancestors, so a
nesting that hides a higher row from a lower one also hides it from the rows above.

## More information

- Skia Graphite: the public `Recorder` snaps an immutable `Recording` that
  `Context::insertRecording` replays; `DrawList` and `DrawPass` sit above a `Task` graph whose
  `prepareResources` and `addCommands` are the only seam to `CommandBuffer`; pipelines are created
  through `SharedContext`'s generic `GlobalCache` and `PipelineManager`, keyed by descriptor.
  `google/skia@7888148c779c src/gpu/graphite/draw/DrawPass.h:41-47`,
  `src/gpu/graphite/task/Task.h:61-66`, `src/gpu/graphite/SharedContext.h:62-72`.
- Flutter Impeller: `display_list` depends on `entity` (`Entity`, `Contents`, `ContentContext`),
  which depends on the backend-agnostic `renderer`, which depends on `core`; backends implement
  `renderer` and `core`. Each is a GN `impeller_component` target, and `ContentContext` owning
  typed pipelines is the one pull toward the passes.
  `flutter/flutter@3.50.3 engine/src/flutter/impeller/display_list/BUILD.gn:51-58`,
  `engine/src/flutter/impeller/entity/contents/content_context.h:373-379`.
- Vello: `vello_common` (flatten, tiles, strips) is a crate below `vello_cpu` and `vello_gpu`.
  `linebender/vello@237b71a3e096 ARCHITECTURE.md`, `vello_gpu/Cargo.toml`.
- Bevy: a pass declares `SpecializedRenderPipeline { type Key; fn specialize }`, and one generic
  `PipelineCache` creates every pipeline. `bevyengine/bevy@v0.17.0
  crates/bevy_render/src/render_resource/pipeline_specializer.rs:28-33`.
- Revisit option 4 when the exception list is gone, with the build times Option 4 names.
