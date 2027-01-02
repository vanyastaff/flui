# flui-engine architecture

`flui-engine` turns a [`flui_layer::Scene`](../flui-layer/src/scene.rs) into wgpu draw calls on one
device and one queue, for every window and offscreen target of a process. What is above it (the
widget tree, the display list, `Layer`) is data; this crate lowers that data, owns the GPU resources
it needs and presents the result.

This document says what holds and who owns it. Why a decision was made is in its ADR, listed under
[Decisions](#decisions); what a function does is in its documentation; open work is in
[`docs/gaps.md`](../../docs/gaps.md).

## Engineering principles

The repository's rules are in [AGENTS.md](../../AGENTS.md). These are the engine's own.

1. **wgpu is the engine, not a backend behind one.** No other rasteriser is planned and nothing here
   makes one pluggable. The crate re-exports the `wgpu` it links (`flui_engine::wgpu`).
2. **A piece of state has one owner and one type.** What a context keeps for a slot is one
   `SlotRecord`, so a detach is one removal and a stale id reaches nothing.
3. **A concept has one path.** A frame, a tick, a lent scene and a capture are drawn by one sequence;
   a frame's items and a layer's items replay through one loop; a scene is walked by one traversal.
4. **Data flows down.** Each stage hands the next a narrow bundle of borrows. A trait marks a seam
   that a test double or a second implementation stands behind, and nothing else.
5. **An error says what happened, and one place decides what follows.** No code reads an error's text.
6. **A match over the scene, a command or an outcome is exhaustive.** A new `Layer`, `DrawOp`,
   `Error` or `PresentOutcome` does not compile until every place that classifies one names it.
7. **What the GPU keeps is counted.** One ledger holds the bytes of every cache, pool and target, and
   one pass gives them back.
8. **An idle frame draws nothing and a warm one allocates nothing of the engine's own.** Without damage
   there is no present; an unchanged chunk replays its recording.
9. **A fast route shows the pixels of the general one.** An instance, a slot, a tile or a splice is an
   optimisation of a drawing that exists without it, and a test compares the two.

## High-level architecture

```text
 owner thread                            raster executor (inline, or its own thread)
┌───────────────────┐  frames, changes  ┌───────────────────────────────────────────────┐
│ RasterSender      │ ────────────────▶ │ RasterExecutor                                │
│ SurfaceFactory    │  one inbox a slot │   │ RasterBackend                             │
│ (surfaces)        │ ◀──────────────── │   ▼                                           │
└───────────────────┘  settlements      │ GpuContext: device, painter, blitter, slots   │
                                        │   │ FrameProtocol                             │
 HeadlessRenderer ─── one capture ────▶ │   ▼                                           │
                                        │ layers::walk ▶ LayerDispatcher ▶ FramePainter │
                                        │   │ Command IR                                │
                                        │   ▼                                           │
                                        │ FrameGraph ▶ GpuReplay ▶ FrameEncoder ▶ wgpu  │
                                        └───────────────────────────────────────────────┘
```

Two intermediate forms sit in a producer and consumer chain ([ADR-0006]):

| Form | Types | Written by | Read by |
|---|---|---|---|
| Scene | `flui_layer::Scene`, `flui_painting::DisplayList` | the paint phase | `layers` |
| Command IR | `DrawSegment`, `DrawItem` (`record::command_ir`) | `DrawBatcher` | `replay` |

An embedder uses these, each named at the crate root:

| Entry point | For |
|---|---|
| `SurfaceFactory` | making a window's surface on the thread that owns the window |
| `GpuContext` | the device and everything drawn with it, for all windows |
| `RasterExecutor` and its `RasterSender` | driving the context from an owner thread, inline or through a raster thread |
| `HeadlessRenderer` | one image of a scene, read back, on a context of its own |
| `Error` | the one error type; `Result` is its alias |

A protocol type (a slot's id, a frame's outcome, a device's health) is public in `device`, `executor`
or `surface`, under one path. Everything below `Scene` (the painter, the Command IR, the pipelines) is
crate-private. The `testing` feature adds the kit in `testing`, which is outside the public API.

A few traits mark the seams: `RasterBackend` (the executor's: `GpuContext`, or a stand-in without a GPU),
`FrameSteps` (what differs between a window's frame and an offscreen one), `SurfaceAcquireBackend`,
`LayerSource` and `SceneVisitor` (test doubles), `SideRecording` (the encode worker's job, which keeps the
worker from naming the module that records) and `MemoryHolder` (a cache as the ledger sees it).

## Module responsibility map

`src/` has 16 ordered rows. A module imports only from rows above its own in this table, and two
modules of one row do not import each other ([ADR-0458]; `tests/module_hierarchy.rs` holds it with no
exception).

| Row | Module | Owns |
|---|---|---|
| 0 | `error` | `Error` and the causes it names |
| 0 | `pixel_space` | the types of the root's and an attachment's pixels |
| 0 | `pulse` | the signs of life a thread gives an owner that waits for it |
| 0 | `shaders` | the WGSL texts, and the keys and constants shared with them |
| 1 | `device` | adapter negotiation, `DeviceDomain` (submission, loss, the pipeline table), the frame's encoder with its counts, timestamps, error windows and readback |
| 2 | `resources` | `MemoryLedger`, pools, the image cache, KTX2 uploads, external textures, the glyph atlas |
| 3 | `record` | the Command IR and what writes it: `DrawBatcher`, the state stack, clip chains, the recording and path caches |
| 4 | `pipelines` | how each pipeline is described, the one place that creates them, what is kept between runs, fragment programs |
| 5 | `graph` | the order and the targets of a frame's offscreen passes |
| 6 | `filters` | the passes of blur, morphology, resample, colour matrices, blends and program filters |
| 7 | `replay` | the Command IR into wgpu passes; clip masks; 3D scenes |
| 8 | `painter` | `FramePainter`: the recorder's front, over `resources`, `record` and `replay` |
| 9 | `layers` | the walk of the scene and the lowering of each `Layer` and `DrawCommand` |
| 10 | `frame` | what a frame owes and redraws, `RetainedTarget`, the order of a frame's steps |
| 10 | `blit` | the copy to the surface, its colour transform, the debug overlays |
| 11 | `surface` | a window's surface: its lease, configuration, present mode and acquisition |
| 12 | `executor` | slots as the owner sees them: commands, inboxes, settlements, health, ticks, the raster thread |
| 13 | `gpu_context` | slots as the GPU sees them: the shared device, painter and blitter, warm-up, rebuild |
| 14 | `headless` | `HeadlessRenderer` |
| 15 | `testing`, `tests` | the kit of the `testing` feature, and the suites that read pixels back |

**Shaders.** One text serves every backend, so each is written for the narrowest, GLES 3.0 and WebGL2:
no query of a texture's level count, uniform blocks of whole 16-byte rows, and one blend state for all
targets of a pass. Only a device with dual-source blending builds the texts that need it. A text several
shaders share is linked once and joined where a device compiles the module (`ShaderText`).
`wgsl_bindgen` writes the filter shaders' uniform types from `build.rs`; each `generated.rs` holds the
`include!` and the `const` assertions that fail the build when a layout drifts.

**Features.** The backend features pass through to wgpu and are additive; `Cargo.toml` enables the right
ones per target, and those entries stay non-optional, since an instance without a backend panics.

## Frame execution pipeline

A frame is synchronous. `async` appears where wgpu's adapter and device requests are, and where the
pipelines an earlier run kept are read.

### A turn of the executor

`RasterExecutor::step` applies what the owner sent, then draws:

1. the memory budget and the strongest pressure notice since the last turn;
2. the lifecycle queue in order: attach, release, restore, detach, device retry, programs, snapshots;
3. the snapshots a finished copy answers, then a lost device's rebuild, in that order, so that a
   snapshot of the lost device is answered as lost;
4. every slot: late GPU faults, its newest frame, or a tick of the scene it keeps;
5. the memory pass, once, after every slot drew;
6. the owner's wake, if anything settled.

A picture can lack glyphs: the atlas had no room for them until its frame ended ([ADR-0511] §2). The slot
then asks its owner for one more frame of the scene (`RasterSender::take_redraw_owed`), once until a draw
of the slot owes none. It asks after each draw while an entry that panicked waits to be tried again
([ADR-0540] §2). A scene in motion asks when it rests, since its next tick is such a draw.

A frame that supersedes a pending one takes its damage, and `SendOutcome::Replaced` names the one that
will not be drawn. Every other accepted frame settles once, on every exit, under its own stamp
([ADR-0305]).

### A slot's frame

`GpuContext::draw_slot` is the one sequence for a window's frame and tick, a scene lent to a window, a
standing or an offscreen slot's frame and a headless capture:

1. **Refuse** a lost device, a slot that is not attached and a draw the slot does not take, before any
   work. A slot with no surface or no size answers `NotShown`.
2. **Prepare** the slot's texture uploads, the painter and the blitter, under an error window of their
   own.
3. **Plan.** `FrameProtocol` closes the owed damage over what moved tracks and backdrop filters read,
   and answers a `FramePlan`: nothing, everything into the surface, everything or a region into the
   retained image, or the overlays alone.
4. **Acquire** the surface's texture, and plan again where that configured the surface.
5. **Record.** The scene is walked once, or once a rect of the region; the walk writes the Command IR.
   Then the frame's text settles its stripes, its fills choose tiles or triangles, and each segment
   joins its runs.
6. **Lower** filters, shadows and offscreens onto the frame's graph, which gives each pass its target.
7. **Replay** the items in recorded order into the frame's one encoder, then the blit and the overlays.
8. **Submit** once.
9. **Judge.** The first GPU error the frame's own work raised is read before anything is committed.
10. **Commit** the retained image, the damage and the counters, and present.

A step that fails skips to the cleanup, which runs the painter's end of frame exactly once on success,
error and unwind.

### Rules of the path

- **The walk is iterative** (`layers/walk.rs`), since a stack overflow aborts the process. It reads the
  retained version in place and steps over a boundary, a chunk or an effect its rect cannot reach
  ([ADR-0304] §9). A tree built by hand reaches it as `SceneVersion::from_tree`.
- **A display list is one scope of state.** Its clips and transform do not leak into a sibling, whatever
  it saved or restored without a pair ([ADR-0463] §1). A run of commands under one transform installs it
  once ([ADR-0306] §5).
- **The painter coordinates and the batcher records.** `FramePainter` splits itself into disjoint borrows
  and hands them to `DrawBatcher`, which never sees the painter.
- **A frame owns one submission.** Clears, content and presentation are recorded into one encoder. The
  copies that move a glyph page run in a submission before it.
- **GPU work goes through `FrameEncoder`.** It counts every pass, bind, draw and copy into `GpuWork`,
  opens the debug groups a capture tool shows (in debug builds, or with `debug-groups`), and stamps the
  passes. wgpu's own calls for a pass and a texture copy are disallowed methods.
- **A caller that is not a slot** (a bench, through `testing`) calls `begin_frame`, submits as often as
  it likes and calls `finish_frame` once.

### Ticks

A scene whose layers carry motion tracks is drawn again without the owner while a track moves
([ADR-0439], [ADR-0530]). The slot keeps the frame (`executor/tracks.rs`) and draws it at each newer tick;
a tick writes no settlement. The kept frame goes when the last track settles, when the owner's next frame
is taken, and when a tick cannot be drawn, which the owner is told (`RasterSender::take_tracks_cut`).
`FrameProtocol` alone knows the time the tracks stand at in the retained image, and adds what they
changed since to the damage. A reader that names no time samples the tracks at rest.

### Measurement

A committed frame reports `RasterCounters`: the counts of its work, the time of each step
(`PhaseClock`), its GPU time and the memory it left ([ADR-0459], [ADR-0516]). The painter is shared by
every slot, so a report is the difference since the last one delivered; a frame that was skipped reports
zero, and one that failed leaves its work to the next. A frame's GPU time runs from the earliest stamp
of its passes to the latest, is read back at the slot's next frame, and is absent when a stamp is.
Debug overlays are drawn after the composition into the presented image, never into the retained one,
and outside the counts; an overlay that fails is dropped alone.

## State ownership

| State | Owner | Held as |
|---|---|---|
| The device and its queue | `DeviceDomain`, shared by the context, the painter, the blitter and the warm-up | an `Arc`; it is open or lost, and a lost one refuses all work |
| The painter and the blitter | `GpuContext` | one of each, lent to one slot's frame at a time |
| A slot on the GPU side: target, external textures, timestamps, kept 3D images, undelivered counters | `GpuContext`'s `SlotTable` | a `SlotRecord` under the owner's `SlotId`; its generation makes a stale id reach nothing |
| A slot on the owner's side: pending frame, size, visibility, settlements | the slot's `SlotInbox` | a mutex held to swap values; the settlement ring is as deep as the slot's placement |
| A window's surface | `WindowSlot`'s `SurfaceLease` | the surface drops before the target it was made on ([ADR-0063]) |
| What a frame owes | the slot's `DamageTracker` | taken out as `OwedDamage`; dropped unpaid it comes back as a full repaint with its reason ([ADR-0460] §3) |
| The last image of a window | the slot's `RetainedTarget` | one image; valid from a verdict without a fault until a frame writes it or goes past it |
| A rebuild in progress | the executor's `DeviceRebuilds` | `Healthy`, `Rebuilding` or `GivenUp`; the owner reads the `DeviceHealth` it publishes |
| Recordings, paths, images, glyphs, colour tables, 3D resources | `FramePainter`, its `GpuResources` and its `ReplayResources` | each a holder of the memory ledger |
| Pipelines and what they are made of | `DeviceDomain`'s `PipelineTable` | each made once a device by whoever asks first ([ADR-0513]) |
| Registered fragment programs | `GpuContext`'s `ProgramTable` | bounded; it survives a rebuild, and what the device built of it does not |

A detach takes the record out, drops its target first, and runs every later step when one unwinds.

A `HeadlessRenderer` is a context of its own. A re-entrant call on one fails with `FrameAlreadyActive`,
which is not backpressure.

## Resource lifecycle

- **Creation is admitted** ([ADR-0100]). `DeviceDomain` counts the objects a frame prepares and holds them
  until the GPU completes the submission; it refuses a frame past its backlog of submissions with
  `GpuBackpressure`. `RecordingBudget` bounds what a frame records, before the arena grows. Neither is a
  limit of the process.
- **Use is a lease.** A draw of an external texture captures the allocation it saw, so replacing the id
  cannot redirect it, and the lease goes with the submission. A pooled texture returns as its handle
  drops, on an error and an unwind too.
- **Release waits for the GPU.** What a holder drops is retired until the last submission that may read
  it completes.

**External textures.** The scene names a `TextureId`; each slot keeps its own table, or draws that of the
slot it was attached to draw for (`SlotConfig::textures_of`), whose waiting frame gives its images up to a
draw of the other. The images are uploaded only when a slot draws, and the table is lent to the painter for its
frame. A registration is checked before a view exists, and a
refused replacement keeps the old entry. A producer's surface is imported as textures of the slot's
device, and the producer hears that its access ended when the last lease drops, after every submission
that sampled it ([ADR-0444]).

**Pipelines.** Every pipeline is created by `PipelineDevice` and found in the device's table. The warm-up
builds what a slot's frames can ask for on threads of its own, or in budgeted calls where there are none
([ADR-0456], [ADR-0513]); on an adapter that is the processor, only what a first frame draws with. What an earlier run built is kept as the driver's cache on Vulkan and as shader
bytecode on Direct3D 12 ([ADR-0519]), where the bytecode of the engine's own shaders is built in
([ADR-0646]); a payload is read only under the adapter's key and its digest. Saves
go through the host's `Storage`, and none waits on disk on the frame path. A pipeline the device refused is not
kept.

**Snapshots.** `RasterSender::snapshot` copies a window's retained image without drawing a frame: a ticket
on the slot's lifecycle queue, a bounded staging buffer, an answer in the slot's snapshot record
([ADR-0472]). A slot without a valid image answers `NoImage`.

## Threading and synchronization

The engine follows [ADR-0323]: state only the owner touches is `Rc`, `Cell` and `RefCell`; state two
threads share is behind a `CrossThreadMutex`.

| Thread | Does | Ends |
|---|---|---|
| The owner's | makes surfaces, sends, drains settlements; runs the executor when it is inline | |
| `flui-raster` | the executor's turns, woken by a doorbell | when its `ExecutorHandle` stops or drops; one that is stuck past `WEDGED_AFTER` is given up |
| The warm-up's, up to eight | build pipelines | when the queue is empty, or joined as the context drops |
| A device request's worker | asks the driver for a device | after handing it over; it is not joined, so a driver that hangs holds no owner |
| The encode worker | records a frame's 3D scenes into command buffers ([ADR-0432]) | with the painter |

- **One mutator.** `GpuContext`, `HeadlessRenderer` and the atlases are `Send` and `!Sync`, by a
  declaration a compile-time assertion checks. There is no manual `Send` or `Sync`.
- **A lock is held to swap values.** No callback, waker, destructor or `tracing` event runs under one. The
  exception is the domain's submit gate, held across `queue.submit` to order submissions.
- **A build does not hold a table's lock.** A thread that needs an object another is building waits for
  that object alone, and a warm frame takes no lock.
- **Code the engine does not own** (the owner's wake and clock, a surface target, a producer's callback)
  runs under `flui_foundation::panic`: the first panic is kept, the state is committed, and the panic
  resumes at the end ([ADR-0287]).
- **The crate denies `unsafe`.** Each production site states its reason in its `expect`: the driver's
  pipeline cache (`pipelines::store`), the system's shader compiler and its bytecode (`device::bytecode`),
  a surface on a composition handle (`surface::layers`), DXGI's statistics and waitable object
  (`surface::swap_chain`), the import of a producer's memory (`resources::external_textures::import`). It
  is `deny` and not `forbid` because `wgsl_bindgen`'s types declare an unsafe function nobody calls.

## Rendering architecture

### Recording and replay

- **Recorded order is compositing order.** Recording appends typed runs (`DrawRun`) to an open segment;
  an effect, a layer or a blend that needs a pass of its own seals the segment into a `SealedSegment` and
  becomes an item between two. Replay reads items in that order through one loop (`replay/items.rs`).
- **A run joins the last one of its kind** when neither meets a run drawn between them, whatever clips
  they carry ([ADR-0488], [ADR-0510]). Copies of one path are brought together the same way. Joining waits
  for the end of the recording, because a list that fails cuts the segments back to where it began.
- **Runs share a pass.** Instanced and tessellated runs, and fills by an image or a program ([ADR-0524]),
  draw in one pass on one attachment; a run that reads its destination ends it.
- **One recording budget a frame.** The open segment owns it and hands it on as it seals.
- **Replay restores the attachment's state** on success and on refusal.

### The recording cache

`RecordingCache` keeps a chunk's recording, so an unchanged chunk is spliced and not recorded again
([ADR-0304] §9, [ADR-0306]).

- **Admission.** A chunk is captured on the second frame that draws it under one key, so content drawn once
  or changing each frame is never copied. The table of candidates is bounded.
- **What can be kept** stayed one fragment of the open segment, under a finite affine transform, with every
  glyph placed: no external texture, no item, layer or clip of its own.
- **The key** is the chunk's content version, its transform without the whole pixels of the translation, the
  target's size and whether its text has stripes, and the epoch of its font source. The scissor, the clip and
  the opacity it enters under are not in it: the splice applies those, so one recording serves a chunk
  scrolled under a fixed clip and one drawn under two clips.
- **A hit checks what the recording rests on**: the generation of each image and of each glyph tile, and
  whether the clip cuts pixels the way a stroke's depth step assumed. One that moved is a miss.
- **A long text is kept over a window**, the target and half of it on each side ([ADR-0562]). Its recording
  holds the lines there and is made again, at once, where the chunk can show past the window. A chunk whose
  text lies in the window, or one under a filter that goes by all of its input, is kept whole. Inside a layer
  the window stands around what the content can bring to the target through the filters there.
- **A content version compares only within its lineage.** Entries of a lineage no target draws go that frame.

### Rounding to the device grid

`GpuStateStack` holds one `Ctm`, the drawing matrix with its grid ([ADR-0425]). The grid is `Direct` while the
transform at rest is a translation and a positive axis-aligned scale, and `Off` once a matrix at rest
rotates, skews, reflects or projects. A moving translation is carried in whole device pixels; any other moving
matrix turns the grid off.

What a rectangle is for decides how it becomes whole pixels:

| Purpose | Rule | Gives |
|---|---|---|
| A content edge: a fill, an image, a tile, a slice, a clip, a saved layer's bounds, the box of an inset shadow, the top of a paragraph | `fit_edges`: the nearest boundary, ties toward +∞ (`PixelFrame::fit` for a paragraph, which has one such edge) | `GridRect`, which only the fits construct and the carriers that draw on the grid take |
| A ring, a stroke of a box | `fit_ring`: both edges, at least one pixel a side | `GridRect` |
| An axis-parallel hairline | `fit_hairline`: the row or column that holds its centre line | `GridRect` |
| Bounds of a read, a copy or an offscreen | `fit_cover`: floor and ceiling | a box that loses no partly covered pixel |

A carrier that draws between pixels takes the `NotSnapped` that sent it there: off the grid, thinner than a
pixel, or with no axis-parallel edge. A path keeps its curves as recorded, unless it was made as one shape
([Shapes and paths](#shapes-and-paths)). A program's `uv` and a gradient's points stay as recorded while the
box they fill is fitted.

### Clips

- **A clip is an immutable expression**: ordered intersections and differences, each with the transform it
  was recorded under in `f64`. A singular intersection is empty and a singular difference changes nothing;
  geometry that is not finite is a typed error, never a clamped shape.
- **The form of a chain says what cuts by it** (`ClipForm`, [ADR-0489]): a scissor where every link is an
  upright rectangle on whole pixels, a slot of the clip table where there is one other shape, a mask for the
  rest. A recorded run starts at its chain's form and keeps what is left of it for its draws.
- **A slot is a shape a draw carries** (`ClipSlot`), made in one place for a rounded rectangle, a superellipse
  or a turned rectangle. It gives a pixel the area the shape covers. A shape it cannot hold near enough (a
  corner far longer than wide, sides that lean into a square corner) takes a mask.
- **A mask is tiles cut on the CPU** along the chain's contours ([ADR-0499]), 64 samples a pixel for the whole
  chain, over the bounds of the draws that read it. The work of a frame's masks is bounded, and the one that
  would pass the bound is refused before it is done.
- **A clip costs its edge.** Draws a clip holds whole are cut by a scissor or by nothing, and a pixel in the
  middle of a slot's shape reads nothing of it. Of several shapes, one in another, a draw names the one that
  cuts it (`DrawSegment::name_what_cuts`). The draws of a run read a mask where two shapes cut one of them, a
  link of the chain is a path, a cut-out or a shape without a slot, or the clip table of the segment is full;
  and, but for the fills of shaders, where a shape cuts draws that keep their coverage apart from their colour.
- **Hard clips that share a side share no pixel and leave none out**, at any angle, and where one is a scissor
  and the other a slot.

### Coverage and blending

- **Coverage mixes the operator's whole result with the destination** ([ADR-0057], [ADR-0103]); it is not
  folded into the source's alpha where the mode does not allow it. `BlendMode::coverage_class` is the one
  classification every route reads.
- **A mode is a factor of the source and a weight of what is under it** ([ADR-0527]). With dual-source
  blending most modes draw in place through a shared pipeline; without it, a mode the fixed blender cannot
  give composites from a copy of the destination.
- **A draw takes passes of its own only for itself.** Two draws that may be mixed apart are never merged.
- **The edge of a box is measured from the centre of its pixel.** A box, a gradient, an arc, or a box filled by an
  image or a program hands its fragments the inverse of its map and where its middle lies in the pass, both flat, and
  the place of the pixel comes of them and of `@builtin(position)` (`placeInBox`, `shaders/include/sdf.wgsl`). A place
  the card interpolates may be a sixteenth of a pixel off, by another amount in a pass over a part of the target, and
  what lies beneath a side on the grid shows through. Shadows, paths and pictures between pixels still interpolate
  theirs ([gaps](../../docs/gaps.md)).
- **A shape thinner than a pixel covers its area**: it is drawn a pixel wide and its coverage scaled.
- **A box pays for its edge.** A large box is two parts of one instance: a ring that measures its distance to
  the contour, and a middle that does not (`replay/quad.rs`).
- **Opacity is a group's**, never multiplied into a mesh or a shader's colours. A solid shader and a mesh's
  own colours replace the paint's.

### Shapes and paths

| What is drawn | How |
|---|---|
| A rectangle, circle, oval, rounded rectangle or superellipse, and the path made as one | an analytic instance: one draw at one sample ([ADR-0427]) |
| A ring or a solid stroke whose corners are analytic | an instance that measures both edges |
| Any other fill of a path, whatever shades it | tiles of its contour, covered by area at one sample, or by whole pixels where the paint asks for no anti-aliasing ([ADR-0512], [ADR-0555]) |
| Any other stroke | the tiles of its outline ([ADR-0520]) |
| The solid and gradient fills of a frame whose tiles would cost more than a four-sample pass | triangles, cached on the GPU ([ADR-0466], [ADR-0515]) |
| A blend tiles are not drawn in: `Plus`, one that clears outside the path on a device with one blend source, and for a gradient one mixed with a copy | triangles in a four-sample pass, bounded to its edges where that is cheaper ([ADR-0454], [ADR-0481], [ADR-0482]) |
| A path in an image or a program that no tiles draw | triangles at one sample ([ADR-0524]) |
| A `LineMesh` | an instance a segment over points that stay on the GPU (`record/line_cache.rs`), its width and colour in the draw's block ([ADR-0621]); by a pattern, how far along its line each point is lies beside it ([ADR-0630]) |
| An `AreaMesh` | the triangles between the points of its outline, which stay on the GPU with them, and then the outline, which smooths the half pixel past the edge ([ADR-0623]) |
| An image or a video | a quad on whole pixels, or one that covers its own sides where it lies between them ([ADR-0559]); the sprites of an atlas keep hard sides |
| A drop shadow | an analytic instance, or a mask of the path's tiles blurred by the graph ([ADR-0428]) |

`PathShape::of` (`record/path_shape.rs`) answers the shape a path was made as, and the fill, the stroke and the clip
of a path read it, so they end at one edge. A path's tiles and triangles are cut once for its commands, fill
rule and scale; a full cache keeps what a larger scene draws in turn, and draws the rest uncached. A dash
follows its contour, and one past the bounds on its count draws solid and is counted.

Bounds stay local: an instance holds its extents and an affine matrix, with its origin transformed in `f64`.

### Gradients and shaders

- **One lowering.** A gradient on a fill, a stroke, a mesh or a glyph reads one header and one table of stops
  ([ADR-0509], [ADR-0522]). Stops are bounded, and a draw past the bound is refused, never truncated.
- **A ramp is even points where that is exact enough** ([ADR-0525]), and its stops where it is not: a hard
  edge, few pixels a step, a recording whose table is half full.
- **A gradient is mixed in its ramp's colour space** and dithered by at most 0.4 of an 8-bit step
  ([ADR-0525] §4). Nothing else dithers.
- **Numbers are prepared in `f64`**: a linear gradient's coefficients and a sweep's phase, so distance from the
  origin costs no precision. A radial gradient interpolates two circles ([ADR-0116]).

### Images

- **An image is premultiplied as it is uploaded** ([ADR-0501]); one whose texels cannot be is read texel by
  texel. A shader that takes texels as they are loads the image under a key of its own.
- **The host decides what a draw reads** (`record::texel_read`): the levels, the number of points and the
  cubic ([ADR-0457]). A read is clamped to the source rectangle at every level, so a sprite takes nothing
  from its neighbours.
- **Small images share pages**; an image wider than sRGB, with a range, or past a page's side has a texture of
  its own. One past the texture side is held as the levels that fit, and in tiles where a draw shows more.
- **A range is applied to the interpolated sample** by one shader include, in every route: a gain map weighted
  by the window's headroom, an HDR image scaled to it ([ADR-0477]).
- **KTX2** uploads its own blocks where the device has the format, and decodes for the upload where it does
  not. A refusal is kept under the image's key ([ADR-0431], [ADR-0474]).

### Text

- **The engine shapes nothing.** A paragraph arrives as the runs its recorder measured ([ADR-0416] §4).
- **Two routes** ([ADR-0430]): at rest on the grid, up to a size, a glyph is a hinted mask; otherwise it is a
  distance field at one canonical size, finer for a letter of thin strokes ([ADR-0620]), so a zoom rasterises
  nothing new.
- **A word along a line** has a turn for each glyph and is drawn from fields alone, and a halo is a glyph image of
  its own, drawn as any other ([ADR-0626]).
- **Coverage is corrected for blending in sRGB encoding**, and a colour glyph at rest draws at its device size
  ([ADR-0471], [ADR-0476]).
- **Stripes** are given to a glyph whose place is opaque and shown pixel for pixel, once the frame is recorded
  ([ADR-0528]).
- **A font source owns its namespace.** The application's fonts and a plugin's each have a rasteriser, a table
  of glyphs and an epoch, over shared pages. A window whose last frame drew from another source repaints whole.
- **A shadow** casts a glyph's silhouette, through a blur where it has one ([ADR-0309] §3).

### Layers, effects and compositing

- **A layer composites its whole region with its mode** ([ADR-0099]): its bounds under the transform at its
  start, cut by the clip in force. A mode that changes the destination under a transparent source changes every
  pixel of the region, so an empty `Clear` layer still composites.
- **A layer that changes nothing splices** into its parent and makes no offscreen.
- **A clip cuts a group once**, at its composite, and not its children as well.
- **A shader mask is a group in the same recording**, with no painter or submission of its own.
- **A filter chain is lowered once, for a layer and for a backdrop** (`record::filter_chain`). Its lengths map
  to the device through the transform above it; its content ends at the clips inside it; its reads are cut to
  what the output shows; its cost is charged to the frame by one model ([ADR-0447], [ADR-0468]).
- **A backdrop filter reads what is under it before its children draw**, over one copy. Members of a backdrop
  group read one capture, taken at the first of them, and share a run of their filter where that costs less
  ([ADR-0230]). What it shows is drawn in the pass of the segment after it, and a member goes before the draws
  recorded since the one before it where it meets none of them, so a page of cards is one segment.
- **A blur halves its input** until its sigma is small, and one route draws every blur ([ADR-0506]). A
  morphology costs the logarithm of its radius.
- **A perspective row** draws its subtree offscreen and resamples it ([ADR-0437]).
- **The frame's graph** (`FrameGraph` over `RenderGraph`, [ADR-0414], [ADR-0429]) orders the passes of filters,
  shadows, offscreens and blends before replay, and lends their textures. Clip masks and a blend's copy of its
  destination come from the pool instead.
- **A 3D scene runs a plan of up to four passes**: its shadows, the opaque draws, the translucent ones and their
  composite ([ADR-0542]). What one pass alone touches comes from the attachments the 2D passes take in turn, which
  hold no memory on a tile-based GPU; what a later pass reads the scenes keep. The passes record on the encode
  worker, identical instances are drawn together, and the image of a still scene stays in the window's cache
  ([ADR-0432], [ADR-0434], [ADR-0435], [ADR-0473]). A metal mirrors the light's environment map, a cube the
  application filtered and the engine uploads once ([ADR-0569]).
  Replay asks that the program records scenes before it draws one, so a binary that records none holds no
  replay of them ([ADR-0594]).
  Every light that casts a shadow draws it into tiles of one depth atlas, a point light into six ([ADR-0573]).

### Damage and the retained image

- **Damage is the footprint of the scene's patch** ([ADR-0304]): nothing, a region of a few disjoint
  rectangles, or everything, with the reason.
- **A region is redrawn rectangle by rectangle, or under its box**, whichever is predicted cheaper
  (`frame/region_cost.rs`). Each pass clears and draws its own rectangle under its own scissor.
- **Damage closes over what reads it.** A backdrop filter, a blend that reads its destination and a moved track
  each widen it before the plan.
- **A partial frame never draws into the swapchain**, whose images have no age. It draws into the slot's
  retained image, in place, which is then copied whole to the surface ([ADR-0464]). A full frame draws into the
  surface, unless the surface cannot be read or shows another encoding.
- **A standing slot shows the retained image itself** (`SlotTarget::Standing`, [ADR-0554] §5): no surface, no blit,
  and `GpuContext::standing_image` lends the view. A frame of a new size is drawn into an image of its own, and the
  old one stays lent until that frame is committed. A fault leaves the image lent and its next frame whole; one a
  browser tells after the frame has the next frame drawn into another image.
  A test's window is drawn this way too (`testing::WindowRenderers`, [ADR-0406] §5), over its scene's background.
- **The present names the rectangles** the frame redrew, measured against the last present.
- **A clear writes the window's background** ([ADR-0469]).

### Surfaces and colour

- **The owner makes surfaces and the engine configures them** ([ADR-0305] §2). Only a window made of layers has
  its swap chains made by the slot, so that it shows none before it holds a frame ([ADR-0500]).
- **The application's swap mode and who paces the window pick the present mode** ([ADR-0356], [ADR-0462],
  [ADR-0495]). A mode the driver refuses is dropped for the slot's life, and each presented frame names the
  mode it got.
- **An acquisition reconfigures once.** What stays wrong after that is the frame's answer. A suboptimal texture
  is presented, and its surface configured right after. On Vulkan a surface whose last frame ended without a
  present is configured before it is asked, since wgpu gives that frame's image back to no Vulkan swap chain
  (`OwedConfigures`).
- **Shaders blend in extended sRGB encoding.** A surface is negotiated from HDR to wide gamut to sRGB, and any
  encoding but the working one is converted by the blit ([ADR-0256]).
- **Backends are tried in the order of the platform's family**, each on an instance of its own: Vulkan then GLES,
  WebGPU then WebGL2 where the application asks for it, Direct3D 12 then WARP, Metal alone ([ADR-0244],
  [ADR-0404]). `Error::NoSupportedGpu` names what refused each.

## Error and recovery model

`Error` says what happened. `executor::verdict::status_of` matches every variant and answers two things: the
frame's `FrameStatus`, which the owner acts on, and what became of the slot's surface ([ADR-0460] §2).

| Status | Comes from | Says |
|---|---|---|
| `Retry` | backpressure, a timeout, a retained image that is gone, a GPU fault, a contained panic | a paced retry can succeed |
| `SurfaceStale` | a stamp of a surface generation the slot no longer has, a surface still refused after one reconfiguration | the image went with the surface; a frame of the newest generation draws in full |
| `NotShown` | a hidden slot, an occluded window, a surface the slot had to drop | the content is still owed |
| `DeviceLost` | a lost device, a replacement refused | the image went with the device, and a rebuild is due |
| `Failed` | what a retry cannot change: content, a limit, a configuration | the frame is over; the error names why |

- **A list's own fault costs that list.** An error of a display list or an effect rewinds the recording to where
  it began, and the frame is drawn without it and counts it ([ADR-0463]). A limit and a closing error are the
  frame's.
- **A GPU fault fails the frame whose work raised it** ([ADR-0460] §1). An error window is open on the frame's
  thread while the frame is prepared and while it draws; in a browser, where the answer comes later, error scopes
  bring it back to the slot under the frame's epoch. A frame with a fault commits nothing and lets the painter go. Metal's
  execution errors reach no frame.
- **A fault that repeats is raised.** A slot's `FaultStreak` counts the run, which a presented draw or a new
  device ends. The executor asks for a device rebuild a bounded number of times without a presented draw, then
  holds `Error::GpuFaultPersists`.
- **A lost device is rebuilt on a backoff and given up** ([ADR-0267]). Every frame meanwhile settles as
  `DeviceLost`. A rebuild uploads each slot's external textures again and starts its caches empty.
- **On a device an application lent, the engine hears through its `DeviceWatch`** ([ADR-0554] §6). The device's
  handlers stay the application's. `DeviceWatch::takes` reads a mark the thread carries while it runs a call of the
  engine (`DeviceDomain::enter`), which names the context whose `FrameErrors` the error goes to, so two contexts
  draw on one device and neither reads the other's fault. A submission wgpu did not take is told from a loss by an
  empty one after it. Such a context asks for no device: its frames settle as `DeviceLost` until
  `GpuContext::replace_host_device`. A new entry of `GpuContext` that creates, writes or submits holds a mark, and
  so does a thread the engine starts that calls the device.
- **A list that panics is left out as one that is refused** ([ADR-0540]). The painter the panic tore goes, and the
  frame is drawn again at once by a new one, without the list or the effect layer it unwound in. The slot's
  `PoisonedEntries` hold that entry out of later frames until something it is recorded from changes. Its owner
  takes the panic from `RasterSender::take_left_out_panic`; no other window repaints. A capture leaves nothing out.
- **Any other panic is contained to its frame.** It drops the painter and with it every recording, settles the frame
  as `Retry` and leaves the slot owing a full repaint; `PainterEpoch` tells the owner ([ADR-0305] §7). A panic of
  lyon costs neither: the fill it was cutting is drawn from its tiles.
- **An unpaid debt survives.** Whatever ends a frame before it is shown, what it owed is owed by the next.

## Cache maintenance

One `MemoryLedger` counts what the engine keeps, and one order gives it back ([ADR-0461]).

**Classes.** A byte is pinned (lent to the open frame), cache, transient or retained. The budget bounds all four;
eviction takes transient before cache, the oldest first, and never what the current draw used. The default budget
follows the kind of device and the size of the windows shown, and `GpuContext::set_memory_budget` replaces it. A
draw that does not fit without its own entries runs over and says so; past the hard limit a frame's attachments
are refused.

**Clock.** Caches age by `DrawTick`, which a turn that draws advances once, however many windows it drew. The
time of day ages nothing; seconds measure only how long nothing was drawn.

| Trigger | Call | Gives back |
|---|---|---|
| The end of a turn that drew | the memory pass | what is over the budget, and what no draw used for its holder's number of draws |
| A chunk recorded over the budget | `FramePainter::hold_budget` | entries of earlier draws |
| A pressure notice | `RasterBackend::reclaim(level)` | `Moderate`: the transient class, and the cache down to half the budget. `Critical`: both classes, and what is not in them: scratch, unregistered programs, the blitter's pipelines, the retained images of hidden windows. A hidden standing image stays, since the application may sample it |
| No window is shown | `FramePainter::release_transient` | the transient class |
| Nothing drawn for `IDLE_RECLAIM_AFTER` | `RasterBackend::reclaim_transient`, once a stretch | the transient class, which a frame refills without recording anything again |

Each holder keeps the replacement that suits it, under that one order:

| Holder | Replaces | Because |
|---|---|---|
| Recordings, paths | by a `RecencyList`, in constant time | entries are many and small |
| Images | by the draw that last used them; a page goes with its last image | an image is large, and an atlas page is shared |
| Glyph pages | by whole tiles, and only at the device's limit ([ADR-0511]) | a tile fills once, so kept recordings stay valid until it goes |
| Pooled textures and buffers | the one free longest | a resized working set replaces the old one |
| Pipelines | nothing | a pipeline costs a stall, and there is one for each state |

An eviction tells no other holder. A recording over something that went finds out by its generation and is made
again; the bind groups of an evicted image go in the same pass. A painter let go hands its ledger to the next, so
what is still held stays counted.

`RasterCounters::memory`, `GpuContext::memory` and `HeadlessRenderer::memory` read the ledger.

## Testing and performance verification

| Instrument | Shows |
|---|---|
| Unit tests beside a module | a model without a device: damage, plans, ledger, admission, geometry |
| The executor over `testing::ScriptedSlots` | orders of commands, settlements, rebuilds and panics, without a GPU |
| Slots on wgpu's no-op backend, with scripted acquisitions | a window's frame up to its present, and what each answer of its surface does to it |
| `tests/window_present.rs`, on an X server of its own | what a window shows after a frame, over the driver's own swap chain: its pixels, its size, that it hears of a present before it, and the frame's time on the GPU (Linux) |
| `src/tests`, with `testing` | pixels read back from a local adapter, against the exact area, a reference drawing or the general route |
| `testing::WindowRenderer`, on a standing slot | the image a window keeps, against the same scene drawn by a renderer that kept nothing |
| The `golden` target | a frame of each render domain, exactly on the adapter `goldens.toml` names, and that it looks alike on any other (ADR-0598) |
| `painter_warm_path_allocation`, `warm_frame_allocations` | that recording, graph and tick of a warm frame allocate nothing outside wgpu |
| `perf` | the GPU work of a warm frame, and what a window's renderer walks, records, replays and draws for a scene of 1 000 chunks, against their baselines |
| `benches/` | where the thresholds of `region_cost` and `edge_rects` stand, and the time of a first frame |

- A test that finds no adapter ends early, and on GitHub Actions fails unless its job names `gpu` in
  `FLUI_LACKS`; `WGPU_BACKEND` names the backend.
- A readback samples pixels that differ between the right drawing and the wrong one, under a rotation and a
  scale that is not uniform where the route takes them.
- A claim about allocations or GPU work is a count a test holds. A timing belongs to a bench, not to this
  document. [Testing](../../docs/testing.md) has the commands.

## Decisions

The records in [`docs/adr/`](../../docs/adr/README.md) this crate follows, by subject.

| Subject | Records |
|---|---|
| The crate's shape | [ADR-0006], [ADR-0087], [ADR-0458] |
| Executor, slots, threads | [ADR-0091], [ADR-0287], [ADR-0305], [ADR-0323], [ADR-0432] |
| Scene, damage, retained image, snapshots | [ADR-0068], [ADR-0304], [ADR-0306], [ADR-0464], [ADR-0469], [ADR-0472] |
| Motion tracks | [ADR-0439], [ADR-0530] |
| Errors, faults, device loss | [ADR-0101], [ADR-0267], [ADR-0460], [ADR-0463], [ADR-0540], [ADR-0554] |
| Memory and admission | [ADR-0100], [ADR-0461], [ADR-0511] |
| Measurement | [ADR-0388], [ADR-0459], [ADR-0516] |
| Pipelines and their warm-up | [ADR-0456], [ADR-0513], [ADR-0519], [ADR-0646] |
| Passes, order, samples | [ADR-0414], [ADR-0429], [ADR-0454], [ADR-0481], [ADR-0482], [ADR-0488], [ADR-0510], [ADR-0524] |
| Device grid | [ADR-0425] |
| Clips | [ADR-0489], [ADR-0499] |
| Coverage and blending | [ADR-0057], [ADR-0103], [ADR-0527] |
| Shapes, paths, shadows | [ADR-0427], [ADR-0428], [ADR-0466], [ADR-0512], [ADR-0515], [ADR-0520], [ADR-0555], [ADR-0621], [ADR-0623], [ADR-0630] |
| Gradients | [ADR-0066], [ADR-0116], [ADR-0470], [ADR-0509], [ADR-0522], [ADR-0525], [ADR-0571] |
| Images | [ADR-0115], [ADR-0431], [ADR-0457], [ADR-0474], [ADR-0477], [ADR-0501], [ADR-0559] |
| Text | [ADR-0067], [ADR-0309], [ADR-0413], [ADR-0416], [ADR-0430], [ADR-0471], [ADR-0476], [ADR-0528], [ADR-0620], [ADR-0626] |
| Layers, filters, backdrops | [ADR-0099], [ADR-0230], [ADR-0437], [ADR-0447], [ADR-0468], [ADR-0506] |
| 3D scenes | [ADR-0434], [ADR-0435], [ADR-0473], [ADR-0542], [ADR-0569] |
| External surfaces | [ADR-0444] |
| Surfaces, colour, pacing, backends | [ADR-0063], [ADR-0244], [ADR-0256], [ADR-0356], [ADR-0404], [ADR-0462], [ADR-0495], [ADR-0500] |
| Goldens, a test's window | [ADR-0400], [ADR-0406] |

[ADR-0006]: ../../docs/adr/ADR-0006-c-ir-record-replay-seam.md
[ADR-0057]: ../../docs/adr/ADR-0057-coverage-correct-blending-is-capability-gated.md
[ADR-0063]: ../../docs/adr/ADR-0063-the-renderer-owns-its-surface-target.md
[ADR-0066]: ../../docs/adr/ADR-0066-display-list-command-representation.md
[ADR-0067]: ../../docs/adr/ADR-0067-engine-owned-glyph-atlas.md
[ADR-0068]: ../../docs/adr/ADR-0068-frame-disposition-replaces-the-presented-bit.md
[ADR-0087]: ../../docs/adr/ADR-0087-raster-contract-and-cpu-backend.md
[ADR-0091]: ../../docs/adr/ADR-0091-one-owner-thread-isolated-realms-raster-thread.md
[ADR-0099]: ../../docs/adr/ADR-0099-save-layer-region-and-blend.md
[ADR-0100]: ../../docs/adr/ADR-0100-prepared-gpu-work-and-retained-frame-commit.md
[ADR-0101]: ../../docs/adr/ADR-0101-transient-render-failure-retains-frame-demand.md
[ADR-0103]: ../../docs/adr/ADR-0103-portable-independent-primitive-coverage.md
[ADR-0115]: ../../docs/adr/ADR-0115-image-source-affine-paint-boundary.md
[ADR-0116]: ../../docs/adr/ADR-0116-two-circle-radial-gradients.md
[ADR-0230]: ../../docs/adr/ADR-0230-backdrop-groups.md
[ADR-0244]: ../../docs/adr/ADR-0244-os-version-floors-and-gates.md
[ADR-0256]: ../../docs/adr/ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md
[ADR-0267]: ../../docs/adr/ADR-0267-a-lost-gpu-device-is-rebuilt-on-a-backoff-and-given-up.md
[ADR-0287]: ../../docs/adr/ADR-0287-owner-state-is-committed-before-user-code-runs.md
[ADR-0304]: ../../docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md
[ADR-0305]: ../../docs/adr/ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md
[ADR-0306]: ../../docs/adr/ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md
[ADR-0309]: ../../docs/adr/ADR-0309-every-text-paint-attribute-crosses-the-display-list.md
[ADR-0323]: ../../docs/adr/ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md
[ADR-0356]: ../../docs/adr/ADR-0356-a-surface-its-compositor-paces-presents-without-waiting-on-the-compositor.md
[ADR-0388]: ../../docs/adr/ADR-0388-a-slot-frames-gpu-time-is-read-from-two-timestamp-passes.md
[ADR-0400]: ../../docs/adr/ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md
[ADR-0404]: ../../docs/adr/ADR-0404-the-webs-webgl2-fallback-is-a-feature-an-application-names.md
[ADR-0406]: ../../docs/adr/ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md
[ADR-0413]: ../../docs/adr/ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md
[ADR-0414]: ../../docs/adr/ADR-0414-render-graph-pass-scheduling-and-3d-scene-composition.md
[ADR-0416]: ../../docs/adr/ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md
[ADR-0425]: ../../docs/adr/ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md
[ADR-0427]: ../../docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md
[ADR-0428]: ../../docs/adr/ADR-0428-a-paths-drop-shadow-is-its-silhouette-blurred-by-a-render-graph-chain.md
[ADR-0429]: ../../docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md
[ADR-0430]: ../../docs/adr/ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md
[ADR-0431]: ../../docs/adr/ADR-0431-image-loads-wait-for-their-slots-by-viewport-level-and-ktx2-decodes-as-an-encoded-image.md
[ADR-0432]: ../../docs/adr/ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md
[ADR-0434]: ../../docs/adr/ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md
[ADR-0435]: ../../docs/adr/ADR-0435-a-scene3d-shades-eight-punctual-lights-in-one-forward-loop-and-its-environment-as-sh9-radiance-through-a-precomputed-dfg-table.md
[ADR-0437]: ../../docs/adr/ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md
[ADR-0439]: ../../docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md
[ADR-0444]: ../../docs/adr/ADR-0444-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md
[ADR-0447]: ../../docs/adr/ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md
[ADR-0454]: ../../docs/adr/ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md
[ADR-0456]: ../../docs/adr/ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md
[ADR-0457]: ../../docs/adr/ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md
[ADR-0458]: ../../docs/adr/ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md
[ADR-0459]: ../../docs/adr/ADR-0459-flui-engine-measures-a-frame-through-one-timestamp-ring-one-phase-record-and-overlays-drawn-after-composition.md
[ADR-0460]: ../../docs/adr/ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md
[ADR-0461]: ../../docs/adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md
[ADR-0462]: ../../docs/adr/ADR-0462-an-application-chooses-a-swap-mode-and-the-engine-resolves-it-against-the-surface-and-reports-what-it-got.md
[ADR-0463]: ../../docs/adr/ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md
[ADR-0464]: ../../docs/adr/ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md
[ADR-0466]: ../../docs/adr/ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md
[ADR-0468]: ../../docs/adr/ADR-0468-a-backdrop-filter-runs-any-image-filter-chain-planned-against-the-live-attachment.md
[ADR-0469]: ../../docs/adr/ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md
[ADR-0470]: ../../docs/adr/ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md
[ADR-0471]: ../../docs/adr/ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md
[ADR-0472]: ../../docs/adr/ADR-0472-a-window-snapshot-is-a-ticketed-copy-of-its-retained-image-answered-once-on-the-owners-thread.md
[ADR-0473]: ../../docs/adr/ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md
[ADR-0474]: ../../docs/adr/ADR-0474-an-image-holds-pixels-or-ktx2-blocks-and-a-ktx2-image-decodes-only-for-an-upload-that-needs-it.md
[ADR-0476]: ../../docs/adr/ADR-0476-an-svg-glyph-is-read-by-a-bounded-subset-interpreter-into-the-colour-glyph-canvas-and-draws-its-outline-where-it-uses-more.md
[ADR-0477]: ../../docs/adr/ADR-0477-an-hdr-image-is-scene-referred-in-the-working-target-and-a-gain-map-is-weighted-by-its-windows-headroom-where-the-image-is-sampled.md
[ADR-0481]: ../../docs/adr/ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md
[ADR-0482]: ../../docs/adr/ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md
[ADR-0488]: ../../docs/adr/ADR-0488-a-sealed-segment-draws-each-run-with-the-last-of-its-kind-when-it-meets-no-draw-between-them.md
[ADR-0489]: ../../docs/adr/ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md
[ADR-0495]: ../../docs/adr/ADR-0495-a-desktop-host-starts-a-windows-frame-once-its-swap-chain-has-room.md
[ADR-0499]: ../../docs/adr/ADR-0499-a-clip-mask-is-tiles-cut-on-the-cpu-along-its-contours.md
[ADR-0500]: ../../docs/adr/ADR-0500-a-window-shows-a-swap-chain-once-it-holds-a-frame.md
[ADR-0501]: ../../docs/adr/ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md
[ADR-0506]: ../../docs/adr/ADR-0506-a-blur-halves-its-input-to-a-sigma-of-one-and-a-half-to-three-texels-and-one-route-draws-every-sigma.md
[ADR-0509]: ../../docs/adr/ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md
[ADR-0510]: ../../docs/adr/ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md
[ADR-0511]: ../../docs/adr/ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md
[ADR-0512]: ../../docs/adr/ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md
[ADR-0513]: ../../docs/adr/ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md
[ADR-0515]: ../../docs/adr/ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md
[ADR-0516]: ../../docs/adr/ADR-0516-a-frames-gpu-time-is-the-span-of-its-own-passes.md
[ADR-0519]: ../../docs/adr/ADR-0519-on-direct3d-12-the-engine-compiles-its-shaders-itself-and-keeps-their-bytecode-between-runs.md
[ADR-0646]: ../../docs/adr/ADR-0646-the-engine-ships-the-direct3d-bytecode-of-its-own-shaders.md
[ADR-0520]: ../../docs/adr/ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md
[ADR-0522]: ../../docs/adr/ADR-0522-a-path-in-a-gradient-is-an-instance-that-names-the-gradients-header.md
[ADR-0524]: ../../docs/adr/ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md
[ADR-0525]: ../../docs/adr/ADR-0525-a-gradients-colours-are-even-points-a-pixel-mixes-two-of.md
[ADR-0571]: ../../docs/adr/ADR-0571-a-mesh-gradient-is-its-points-on-the-gpu-and-the-vertex-stage-places-its-patches.md
[ADR-0527]: ../../docs/adr/ADR-0527-a-blend-mode-is-a-factor-of-the-source-and-a-weight-of-what-is-under-it.md
[ADR-0528]: ../../docs/adr/ADR-0528-text-takes-the-stripes-of-its-display-where-its-place-is-opaque.md
[ADR-0530]: ../../docs/adr/ADR-0530-a-tick-redraws-where-its-tracks-stood-and-where-they-stand.md
[ADR-0540]: ../../docs/adr/ADR-0540-a-display-list-whose-recording-panics-is-left-out-and-its-frame-is-drawn-again-at-once.md
[ADR-0542]: ../../docs/adr/ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md
[ADR-0554]: ../../docs/adr/ADR-0554-an-application-that-runs-its-own-loop-turns-an-interface-and-draws-it-on-its-own-device.md
[ADR-0555]: ../../docs/adr/ADR-0555-a-path-filled-by-an-image-or-a-program-is-the-tiles-a-solid-one-is.md
[ADR-0559]: ../../docs/adr/ADR-0559-a-picture-between-pixels-covers-its-sides-in-its-own-draw.md
[ADR-0562]: ../../docs/adr/ADR-0562-a-recording-of-a-long-text-holds-the-lines-in-a-window-around-the-target.md
[ADR-0569]: ../../docs/adr/ADR-0569-a-scene-reflects-an-environment-map-filtered-once-on-the-cpu-into-a-cube-of-one-level-for-each-roughness.md
[ADR-0573]: ../../docs/adr/ADR-0573-every-light-of-a-3d-scene-that-casts-a-shadow-draws-it-into-its-tiles-of-one-depth-atlas.md
[ADR-0594]: ../../docs/adr/ADR-0594-a-binary-holds-the-drawing-of-a-payload-only-where-the-program-records-one.md
[ADR-0620]: ../../docs/adr/ADR-0620-a-letter-of-thin-strokes-has-a-distance-field-as-fine-as-its-outline-takes.md
[ADR-0621]: ../../docs/adr/ADR-0621-lines-made-ahead-lie-on-the-gpu-as-points-and-their-width-is-a-number-of-the-draw.md
[ADR-0623]: ../../docs/adr/ADR-0623-an-area-is-cut-into-triangles-where-it-is-made-and-its-outline-smooths-its-edge.md
[ADR-0626]: ../../docs/adr/ADR-0626-a-word-goes-along-a-line-and-under-a-halo-as-the-paragraph-it-is.md
[ADR-0630]: ../../docs/adr/ADR-0630-a-dash-and-an-arrow-are-a-pattern-that-the-gpu-lays-along-a-line-by-its-length.md
