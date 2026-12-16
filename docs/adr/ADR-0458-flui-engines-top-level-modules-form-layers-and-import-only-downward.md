# ADR-0458: flui-engine's top-level modules form layers and import only downward

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md) (§5, a crate's top-level
  modules import in one direction), [ADR-0006](ADR-0006-c-ir-record-replay-seam.md) (the
  record/replay seam this order makes a boundary), [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (a rule about one crate's modules is that crate's test), [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md)
  (§1, one creation seam for pipelines)
- **Sources:** `google/skia@7888148c779c`, `flutter/flutter@3.50.3`, `linebender/vello@237b71a3e096`,
  cited inline

## Context and problem statement

AGENTS.md states that a crate's top-level modules import in one direction (ADR-0081 §5). No
program has held that rule for `flui-engine`, and its 20 top-level modules do not follow it. At
`70ca2dced6`, counting `crate::<module>` paths outside test files (grouped `use crate::{…}`
imports, 68 of them, not counted, so these are lower bounds):

| Fact | Evidence |
|---|---|
| 146 of the 380 possible directed edges between the 20 modules exist, and 31 pairs of modules name each other: `pipelines`↔`replay`, `frame`↔`painter`, `device`↔`executor`, `resources`↔`graph`, `record`↔`layers` among them | `crate::` paths per module |
| Under the order this record chooses, 36 module pairs and 266 paths point upward | same count against §1 |
| 70 of the 96 paths from lower modules into `frame` name `FrameEncoder` or `CountedPass`, a GPU encoding primitive that sits in the same module as the damage protocol | `frame/encoder.rs` |
| `pipelines` builds instance layouts from `record::instancing` and holds pipeline objects that `replay` and `scene3d` define (`PortableCoveragePipeline`, `PathShadowPipeline`, `ClipMaskPipeline`, `Scene3dPipelines`) | `pipelines/set.rs:99-105` |
| The Command IR names filter descriptors and graph stage ids (`filters::image_source::ImageSourceFilter`, `filters::resample::Homography`, `graph::frame::StageId`) | `record/command_ir.rs:246,1013`, `record/command_ir/filter.rs:8` |
| `resources` owns the `FrameGraph` and `Scene3dResources` | `resources.rs:115,121` |
| `FramePainter` holds record state and replay state in one struct (24 fields), so the seam ADR-0006 draws is a convention inside it | `painter.rs` |

The cause is one shape: modules are grouped by feature (filters, scene3d, frame), and each
feature holds both the data the recording names and the GPU code that executes it. A feature
module then sits both below and above the recording. The question: in what order do the
engine's modules depend on each other, and what holds that order?

## Decision drivers

- **A reader opens one file without the conversation.** Which modules a file may name should
  follow from where the file sits, not from history.
- **One owner per kind of thing.** Pipelines, GPU encoding, frame protocol and resources each
  have one home (AGENTS.md, "Code for the next reader"; ARCHITECTURE.md principle 1).
- **Layers, not micro-crates** (AGENTS.md): a feature inside a layer is a module.
- **Rules are types** (ADR-0303): the compiler first, then a lint, then a test of the owning crate.
- **The move must not stall other engine work:** the engine has several branches open at once.

## Considered options

1. Keep feature modules and document the graph as it is.
2. Horizontal layers in one crate: top-level modules ordered by stage, each importing only lower
   ones, held by a test of `flui-engine` with an exception list that only shrinks.
3. One crate per layer (`flui-engine-device`, `-record`, `-replay`, …).
4. Feature modules kept, each split into a data half below the recording and a GPU half above
   it, the order held inside each feature.

## Decision

Chosen option: 2. It is the shape the three renderers studied take (§ More information), it gives
each kind of thing one home, and a crate test holds it without the crate split that AGENTS.md
rules out.

### §1. The order

Lowest first. A module imports only modules on a lower row; modules on one row do not import
each other.

| Row | Modules | What lives there |
|---|---|---|
| 0 | `error`, `pixel_space`, `shaders` | the error type, pixel spaces, WGSL sources |
| 1 | `device` | device, queue, domain and submissions, adapter and backend choice, GPU timers, and the encoding primitives `FrameEncoder`, `CountedPass`, `GpuWork`, `RasterCounters` and `DebugGroups` |
| 2 | `resources` | pools, the image texture cache and its atlas, mipmaps, KTX2, external textures, the glyph atlas |
| 3 | `pipelines` | every pipeline object and its creation (ADR-0420 §1), and the vertex and instance formats a pipeline is built over |
| 4 | `record` | the Command IR and everything it names as data: filter descriptors, graph stage ids, the state stack, batches, tessellation, the recording and path caches |
| 5 | `graph`, `filters`, `replay`, `scene3d` | the passes that execute a recording |
| 6 | `painter`, `layers` | `FramePainter`, which owns a recording and its replay and the frame graph and 3D resources they share; the scene walk and dispatch into it |
| 7 | `frame`, `blit` | the damage protocol, the retained target, the frame plan; the presentation blit |
| 8 | `surface` | window slots, acquire and present |
| 9 | `gpu_context`, `executor` | the context every slot shares and the raster protocol |
| 10 | `headless` | a context with offscreen slots |
| 11 | `testing` | the test kit |

### §2. What an import is

An import is a path that names a module of the crate (`crate::m`, `super::` paths that reach
another top-level module, a grouped `use crate::{…}`, a path inside a macro call) in a source
file that is not a test file and not under `#[cfg(test)]`. A `pub use` in a public module
(`device`, `executor`, `surface`) that only forms a public path is not an import, so the public
paths of the crate do not move with this record.

### §3. The moves the order implies

- The encoding primitives move from `frame/` to `device/`; `frame/` keeps the damage protocol.
- Vertex and instance formats (`record::instancing`, `record::vertex`, `CLIP_TABLE_UNIFORM_BYTES`)
  move to `pipelines`; the pipeline objects `replay` and `scene3d` define move to `pipelines`.
- Filter descriptors the IR names and `StageId` move into `record`; `filters` and `graph` keep
  the passes and import them.
- `FrameGraph` and `Scene3dResources` move from `GpuResources` to `FramePainter`.
- `BackendFailure` moves to `error`, and `impl From<DomainError> for Error` to `device`.
- `CoverageShaderSources` moves to `shaders`.
- The executor's outcome types that `frame` and `device` name (`PresentOutcome`,
  `GpuFrameTime`) move where the frame-outcome record of the engine program puts them; until
  then they are exceptions.

With `record` below `replay` and `painter`, record code cannot name replay state: the seam of
ADR-0006 becomes a boundary between modules. How `FramePainter`'s own fields split between a
recorder and its replay is left to that work, under this order.

### §4. The exception list

The test of §Confirmation carries the list of the edges that still point upward, each with the
move of §3 that removes it. An entry nobody uses fails the test, so the list only shrinks; a new
upward edge fails the test. The change that removes the last entry deletes the list.

### Consequences

- Good, because each module's place says what it may name, and a new upward edge fails a test
  instead of waiting for a reader.
- Good, because pipelines, GPU encoding, IR data and frame protocol each get one home.
- Good, because the record/replay seam is held by the module order, not by a convention.
- Bad, because the moves touch most engine files; they collide with open engine branches unless
  each runs between them.
- Bad, because a source-reading test is a slower and weaker rung than the compiler; it reads
  paths, not resolved names, so a type reached through a re-export of a lower module is not seen.
- Neutral, because the crate's public paths stay as they are (§2).

### Confirmation

A test of `flui-engine`, `top_level_modules_import_downward` in `crates/flui-engine/tests/`, reads
each source file with `syn`, collects the paths §2 names, and fails on an edge to the same or a
higher row that is not in the exception list, and on an exception that no edge uses. Its parsing
follows `crates/flui-platform/tests/area_imports.rs`, which holds ADR-0365's area order the same
way. ARCHITECTURE.md's module map states the rows of §1.

## Pros and cons of the options

### 1. Keep feature modules and document the graph

- Good, because nothing moves and no branch collides.
- Bad, because it leaves AGENTS.md's rule broken for the largest crate and every new file free to
  add a cycle.
- Bad, because the record/replay seam stays a convention.

### 2. Horizontal layers held by a crate test

- Good, because it matches how Graphite, Impeller and Vello divide the same work.
- Good, because the moves can land one at a time, each removing exceptions.
- Bad, because the moves are many and touch busy files.

### 3. One crate per layer

- Good, because the compiler holds the order and the layers build in parallel.
- Bad, because AGENTS.md rules out micro-crates for a feature inside a layer; most of these rows
  are not features another crate would use.
- Bad, because `pub(crate)` items would become public across crates, widening the surface.

### 4. Feature modules split into a data half and a GPU half

- Good, because a feature stays in one directory.
- Bad, because the order then holds inside each feature but not between them: `pipelines`,
  `frame` and `resources` are not features and keep their cycles.
- Bad, because a test has to know each feature's halves, a rule per feature instead of one order.

## More information

- Skia Graphite: the public `Recorder` snaps an immutable `Recording` that `Context::insertRecording`
  replays; `DrawList` and `DrawPass` sit above a `Task` graph whose `prepareResources` and
  `addCommands` are the only seam to `CommandBuffer`; pipelines live in `SharedContext`'s
  `GlobalCache` and `PipelineManager`. `google/skia@7888148c779c src/gpu/graphite/draw/DrawPass.h:41-47`,
  `src/gpu/graphite/task/Task.h:61-66`, `src/gpu/graphite/SharedContext.h:62-72`.
- Flutter Impeller: `display_list` (`Canvas`, `DlDispatcher`) depends on `entity` (`Entity`,
  `Contents`, `ContentContext`), which depends on the backend-agnostic `renderer` (`Context`,
  `CommandBuffer`, `RenderPass`, `PipelineLibrary`), which depends on `core`; backends implement
  `renderer` and `core`. `ContentContext` owning typed pipelines is the one upward pull.
  `flutter/flutter@3.50.3 engine/src/flutter/impeller/display_list/dl_dispatcher.h:494`,
  `engine/src/flutter/impeller/entity/contents/content_context.h:373-379`.
- Vello: `vello_common` (flatten, tiles, strips) below `vello_cpu` and `vello_gpu`;
  `vello_gpu/src/render/{common,wgpu,webgl}` split the preparer from the backends.
  `linebender/vello@237b71a3e096 ARCHITECTURE.md`, `vello_gpu/src/render/wgpu/mod.rs:112-125`.
- Revisit when the moves of §3 are done and the exception list is gone, or if a measured build
  time of `flui-engine` makes option 3's parallel builds worth the wider surface.
