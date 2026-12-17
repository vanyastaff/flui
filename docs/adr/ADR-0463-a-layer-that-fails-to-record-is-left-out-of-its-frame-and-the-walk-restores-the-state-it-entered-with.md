# ADR-0463: A layer that fails to record is left out of its frame, and the walk restores the state it entered with

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  (its context row "the layer walk returns that error, so the frame is not drawn" is the rule this
  record changes; the change that builds it rewrites the row),
  [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (`layers` at row 9: kept),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (a frame's errors and its owed damage: kept; a chunk left out here is not a fault of the frame,
  and the region it owes goes to the slot's `DamageTracker`),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the memory budget: kept; a limit reached is the frame's).
- **Sources:** the audit of `layers/` and of the chunk capture at `5afaa8c472`, cited inline;
  Skia, Chromium cc and Flutter from knowledge, not read for this record

## Context and problem statement

How `flui-engine` records a scene it cannot fully record, at `5afaa8c472`:

| Fact | Evidence |
|---|---|
| A recording error is sticky: the segment keeps it (`record_error`), the shared budget keeps its own, and after the first one every later `enter` skips and `record_scene` returns `Err`, so the frame is not presented | `layers/walk.rs:411-417,509-511`, `record/command_ir.rs:348-355,585-600` |
| A scene's display lists reach the walk as chunks, leaves of the walk (`Item::Chunk`); before recording a chunk the painter takes a `ChunkEntry`: a `SegmentMark` (the length of every arena of the open segment and the extent of every tail a draw may grow in place), the length of the draw order, the compositor's depth and the active clip | `layers/walk.rs:208-290,434-470`, `painter.rs:1157-1227`, `record/cache/capture.rs:27-58` |
| Each chunk's list is bracketed by exactly one save and one restore; a list its producer left unbalanced (a release `Canvas::finish` only warns, `CustomPaint` checks the count only in debug) leaves a painter save or an open compositor layer behind, so later siblings draw shifted or into the wrong layer | `layers/routing.rs:298-302`, `flui-painting/src/canvas.rs:330-342`, `flui-objects/src/proxy/custom_paint.rs:247-257` |
| An effect layer (transform, clip, opacity, filter, backdrop, shader mask) pushes its state on `enter` and pops it on `exit`; the walk calls `exit` for every item it entered, and skips a subtree only when `enter` answers `Step::SkipSubtree` | `layers/walk.rs:208-290` |
| Some errors are raised when an effect closes: a shader mask's end, a layer's filter output, an image filter's pass planning | `painter/shader_mask.rs`, `painter/layer.rs`, `layers/image_filter.rs` |
| Nesting past 64 effect layers and a clip chain deeper than 64 are `RecordError::Limit`, and a test pins the frame failure | `painter/layer.rs:172-183`, `record/clip_chain.rs:280-293`, `tests/layer_effect.rs:538` |
| An unknown `ColorFilter` variant draws as no filter and warns on every frame | `layers/dispatcher/state_stack.rs:272-281` |
| A panic is caught once, around the whole draw | `executor/draw.rs:71` |

One bad value in one display list (a non-finite rectangle from an animation, a refused filter)
blanks the window for as long as the value lasts, and one unbalanced display list corrupts every
sibling drawn after it.

## Decision drivers

- **A fault of one display list stays that list's:** the rest of the scene draws.
- **The state after a chunk is the state before it,** whatever its list did; held by a value, not
  by a rule each path remembers.
- **A fault of the frame stays the frame's:** an exhausted budget, a limit, an engine bug and an
  error raised where an effect closes are not attributed to whichever chunk met them.
- **A region left out is drawn again** once its cause can have cleared, and never in a loop.
- **The application learns** that something was left out, in the frame's report.

## Considered options

1. Keep failing the frame on the first recording error.
2. Sanitize at the point of use: a non-finite value draws nothing and records no error (Chromium
   cc does not draw a node whose transform is not invertible).
3. Validate where the value is produced (the painting crate refuses a non-finite command), and
   keep the engine as it is.
4. Leave out a failing subtree by unwinding to a mark taken at any node that opens state.
5. Leave out a failing chunk: record it against its `ChunkEntry` and rewind to it on a fault,
   check an effect's input when the walk enters it, and keep every other error the frame's.

## Decision

Chosen option: 5, because a chunk is a leaf of the walk, so rewinding it owes no ancestor an
exit, and its `ChunkEntry` already records every arena a chunk grows.

### §1. A chunk records inside a `ChunkScope`

`Painter::begin_chunk` returns a `#[must_use]` `ChunkScope` for every chunk it records, cached
or not, holding its `ChunkEntry` and the glyph slots logged since; `ChunkScope::finish(self,
painter, outcome)` is its only exit. The scope owns the chunk's faults: while it is open, a
layer-local error goes into its fault slot, never into the segment's `record_error` or the
budget's, so nothing of it outlives the chunk.

On a fault, `finish` rewinds to the entry: it closes the compositor layers the list opened
(their segments and pooled targets go back to the pool), truncates the draw order to the entry's
length (if the list sealed the open segment, which a full clip table or a shader fill does, the
segment the entry marked is taken back from the draw order as the open one), truncates every
arena and tail of that segment to its `SegmentMark` (a
`SegmentMark::rewind` beside the capture's slicing), restores the painter's save depth and
clip, gives back the budget's charges for what it truncated, and releases the glyph slots the
chunk retained. Clip-table entries the chunk added stay unreferenced and go with the frame.

Without a fault, `finish` restores the save depth and the compositor depth to the entry's in
the same way, so a list left unbalanced by its producer is closed where it ends, as Skia
restores to its save count around a picture's playback; a debug build also reports the
imbalance.

### §2. What a chunk may leave out, and what stays the frame's

The layer-local faults are `Geometry` other than `PathCommandLimit`, `ImageFilter`, `Backdrop`
and `External`, raised while the chunk's list is dispatched. Every `Limit`, `PathCommandLimit`,
an error raised when an effect layer closes, and a panic stay the frame's errors, as today: a
limit is shared and the chunk that meets it is not the one that filled it, a closing error
belongs to a node whose children are already recorded, and after an unwind the painter's state
is not known.

An effect layer whose own input is refused (a non-finite transform or offset, a blur sigma or a
filter matrix out of range, a backdrop the adapter cannot draw, an unknown `ColorFilter`
variant) is refused when the walk enters it: `enter` answers `Step::SkipSubtree` before pushing
anything, so no `exit` runs, and the layer counts as left out with its kind.

### §3. Drawing it again

A chunk left out is never cached. Its bounds go to the slot's `DamageTracker` as owed damage
(ADR-0460 §3) only when its cause can clear without a change of the scene: an `External` fault
for an unregistered texture is owed when the external texture registry registers that id, and
the registry keeps those owed bounds per slot, replaced each frame the slot records. A fault of
the content itself (`Geometry`, `ImageFilter`, `Backdrop`) is not owed: re-recording the same
content fails the same way, and the node's next change damages its region as any change does.

### §4. Report

`RasterCounters::chunks_left_out` counts the chunks and effect layers left out in the frame, and
the frame keeps the first one's `LeftOut { kind: LayerFault, bounds }`, `LayerFault` a
`flui-foundation` enum of the four layer-local kinds and `bounds` the device rectangle left
undrawn. A `tracing` warning carries the count and the first fault once per frame that has any;
no state is kept across frames for it.

### §5. One stack of open scopes

`LayerDispatcher` keeps one stack of the scopes the walk opened, in place of `clip_frames`,
`transform_scopes` and `followers`. Its storage lives in the painter, keeps its capacity across
frames and is cleared when a frame begins, so a frame that failed or unwound leaves nothing for
the next. A pop without a push is an engine bug: it is reported with `debug_assert!` and ignored
in release, never a restore of another scope's save.

### Consequences

- Good, because a bad value in one display list costs that list, not the window.
- Good, because an unbalanced list cannot move or swallow its siblings.
- Good, because the rewind reuses the mark the recording cache already takes, and a type, not a
  rule, makes every chunk end.
- Bad, because a frame can show a scene with a region missing; an application that does not read
  the report sees a hole instead of a blank window.
- Bad, because a content fault stays missing until its node changes.
- Neutral, because a chunk already takes its entry when the cache captures it; the scope extends
  that to chunks the cache does not keep.

The change that builds this record rewrites ADR-0306's context row, `ARCHITECTURE.md:147` ("The
scopes assume a balanced list"), and the first line of `docs/gaps.md`'s "The engine's limits its
code does not lift yet", to say that a panic in one layer's paint still fails the whole frame
and why; it moves the expectations of `tests/layer_effect.rs` that pin a frame failure for a
layer-local fault (lines 473-481, 640-670, 790) to the left-out outcome, and keeps those that
pin a `Limit`.

### Confirmation

- A test per layer-local kind through `HeadlessRenderer`: a chunk faulting after it drew a rect,
  a circle and glyphs, followed by a sibling; the sibling draws at its own position, nothing of
  the faulting chunk is drawn, the frame presents, `chunks_left_out` is 1.
- The same with the fault after the chunk's list opened a `SaveLayer`, and inside a mesh
  surface: the sibling draws into its parent's target.
- A test with a display list built through `flui_painting::Canvas` that leaves one `Save` and one
  `SaveLayer` open (a release build of the test, where `finish` only warns): the next sibling
  draws untransformed and into the parent layer.
- An effect layer with a non-finite transform: its subtree is not entered, its parent draws, no
  `exit` runs for it.
- `Limit` at 65 nested layers, a closing error and a panic still fail the frame
  (`competing_effect_errors_and_limits_recover` keeps passing).
- An external texture registered one frame after a chunk sampled it: the next frame redraws the
  chunk's bounds; a geometry fault causes no further frame.
- A pop without a push leaves the painter's save depth unchanged in a release build.
- `rg` finds no `clip_frames`, `transform_scopes` or `followers` stack beside the dispatcher's.

## Pros and cons of the options

### 1. Fail the frame

- Good, because nothing partial is shown.
- Bad, because one animated value blanks the window for as long as it lasts.

### 2. Sanitize at use

- Good, because nothing is reported and nothing is skipped.
- Bad, because the error is invisible, each sanitizing site is a second rule, and a refused
  filter or a missing external texture has no value to sanitize to.

### 3. Validate at the producer

- Good, because a bad value never reaches the engine.
- Bad, because the engine still meets faults no producer can see (an adapter's backdrop
  support, an unregistered texture), and an unbalanced list from a release build still corrupts
  its siblings.

### 4. Unwind any subtree to a mark

- Good, because the whole failing layer goes, not only its list.
- Bad, because the walk owes every entered node its `exit`, which would pop the parent's scopes
  after the unwind, and the state an effect opens spans the compositor, the mesh surfaces and the
  segment swaps a mark of a few counters does not cover.

### 5. Rewind a chunk, check effects at entry

- Good, because the unit is a leaf, its mark already exists, and a type ends every chunk.
- Bad, because an effect's closing error and every limit still blank the frame.

## More information

- Flutter asserts on a non-finite transform in debug and has no per-layer recovery in its layer
  tree's paint; Skia restores to the saved count around `drawPicture` (both from knowledge).
- The other findings of the audit of `layers/` are fixes inside accepted decisions, task T34 of
  engine-capabilities. An opacity of zero keeps its walk: the follower resolver sums the
  translations the walk pushes (`layers/dispatcher/layer_scope.rs:50-66`).
