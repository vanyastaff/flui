# ADR-0463: A layer that fails to record is left out of its frame, and the walk restores the state it entered with

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-16
- **Superseded-by:** [ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)
  for what a rewound scope gives back in the glyph atlas in §1 only: the marks of the tiles it alone
  read, whose age stays.
  [ADR-0540](ADR-0540-a-display-list-whose-recording-panics-is-left-out-and-its-frame-is-drawn-again-at-once.md)
  for §2's clause that a panic stays the frame's error only: a list whose recording panics, or an effect
  layer that panics as it opens, is left out as a refused one is, and the frame is drawn again.
- **Related:** [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  (its context row on a non-finite rectangle states the rule this record changes),
  [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (`layers` at row 9: kept),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (a frame's errors and its owed damage: kept; a chunk left out here is not a fault of the
  frame),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the memory budget: kept; a limit reached is the frame's).
- **Revised:** 2026-12-24: §2's refused inputs name no filter parameter and no unknown `ColorFilter`, since a
  filter's numbers are finite by their types and the enum is closed (ADR-0447 §8)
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
5. Leave out a failing chunk: record it against an entry taken where it begins and rewind to it
   on a fault, check an effect's input when the walk enters it, and keep every other error the
   frame's.

## Decision

Chosen option: 5, because a chunk is a leaf of the walk, so rewinding it owes no ancestor an
exit, and the mark the recording cache already took at a chunk's entry covers every arena a
chunk grows.

### §1. A chunk records inside a `ChunkScope`

Every display list the walk records, a scene's chunk or a layer tree's picture, and every effect
layer's entry, records inside a `#[must_use]` `ChunkScope` (`painter/chunk_scope.rs`):
`FramePainter::begin_chunk` answers `ChunkStart::Replayed` for a chunk spliced from the
recording cache and `ChunkStart::Record(ChunkScope)` for every other, kept for the cache or not;
`begin_list` opens a picture's scope and `begin_effect_entry` an effect's.
`ChunkScope::finish(self, painter, origin) -> Option<LayerFault>` is its only exit; a scope a
panic dropped is cleared when the next frame begins (`FramePainter::reset_frame_state`).

The scope's entry holds what a recording can grow: the open segment's `SegmentMark` and its
address, the draw order's length, the compositor's depth and the layers it suppressed past the
nesting limit, the state stack's `StateMark` (both stacks' depths, the transform, scissor, SDF
clip and clip chain), and the depth of the walk's scopes (§5).

The scope owns its faults. `RecordingBudget` carries a fault slot (`FaultSlot`) that the scope
opens and closes; while it is open, `record_error` puts a layer-local error (§2) in the slot and
never in the budget's latch, whose first failure refuses every later charge, so nothing of the
fault outlives the scope. The slot travels with the budget into every segment the recording
branches off (a layer's, a seal's successor) and comes back through `adopt_error_from` when a
layer closes. A list whose scope holds a fault records nothing more: `dispatch_commands` stops
at the fault.

On a fault, `finish` rewinds to the entry: the compositor layers the scope opened are taken off
without compositing (`LayerCompositor::abandon_top`), each giving back the parent segment and
draw order it saved, the suppressed count goes back, the draw order is truncated to the entry's
length (when a seal moved the entry's segment into the draw order, which a full clip table
does, that segment is taken back as the open one), every arena and tail of the open
segment is truncated to its mark (`DrawSegment::rewind` beside the capture's slicing), which
gives back the budget's charges for what it truncated, and the state stack and the walk's
scopes are reinstalled as they were. Clip-table entries the list added stay unreferenced and go
with the frame; the glyph slots only the scope pinned this frame are released
(`GlyphAtlas::release_scope`) and moved to the head of their page's recency queue so an atlas at
the device limit can evict them within the same frame.

A list may not close what was open where it began: its scope holds a floor on the state stack
(`GpuStateStack::hold_floor`) and on the compositor (`LayerFloor`), below which `restore` and
`restore_layer` warn and do nothing. Without a fault, `finish` closes what the list left open,
innermost layer first, and reinstalls the entry's state, so a list left unbalanced by its
producer is closed where it ends, as Skia restores to its save count around a picture's
playback; a debug build also warns of the imbalance. An effect's entry keeps what it opened for
its subtree, which the walk's `exit` closes.

### §2. What a chunk may leave out, and what stays the frame's

One total match without a `_` arm (`record::fault::error_scope` over `crate::Error`,
`RecordError::scope` over a recording error) splits every error into a layer-local fault of one
of four `LayerFault` kinds or the frame's:

- `Geometry`: every `GeometryError` but `PathCommandLimit`;
- `External`: every `ExternalTextureError` but `GenerationExhausted`;
- `Backdrop`: `UnsupportedBackdropFilter`;
- `ImageFilter`: `UnsupportedImageFilter`.

Every `Limit`, `PathCommandLimit`, `GenerationExhausted`, `PreparedResourceLimit`,
`UnsupportedMaskShader` (a mask shader the engine has no lowering for is a gap of the engine,
not of the layer's values), every device and surface error, an error raised when an effect
layer closes, and a panic in no list and in no opening of a layer (ADR-0540 §1) stay the frame's
errors: a limit is shared and the list that meets it is not the one that filled it, a closing error
belongs to a node whose children are already recorded, and such a panic names no list to leave out.

An effect layer whose own input is refused (a non-finite transform or offset, a filter whose transform
steps take its lengths past the finite range, a filter chain past its bounds, a backdrop the adapter
cannot draw) is refused where the walk enters it: its entry scope takes back whatever the
entry began, `enter` answers `Step::SkipSubtree`, so no `exit` runs, and the layer counts as
left out with its kind.

### §3. Drawing it again

A chunk left out is never cached, and no damage is owed for it: it draws again with the next
frame that damages its region, as any content does. A fault of the content itself (`Geometry`,
`ImageFilter`, `Backdrop`) needs nothing more: re-recording the same content fails the same way,
and the node's next change damages its region.

An `External` fault for an unregistered texture can clear without a change of the scene, so its
bounds are owed to the slot's `DamageTracker` (ADR-0460 §3) when the external texture registry
registers that id, the registry keeping those owed bounds per slot, replaced each full frame the
slot records (`ExternalTextureRegistry::note_missing_texture` and `drain_owed_damage`).

### §4. Report

`RasterCounters::chunks_left_out` counts the lists and effect layers left out in the frame, each
once however many damage rects of a partial frame reach it (`layers::recorder::LeftOutTally`, which
the frame's region passes share), and `RasterCounters::first_left_out` keeps the first one's
`LeftOut { kind: LayerFault, bounds }`, `LayerFault` a `flui-foundation` enum of the four
layer-local kinds and `bounds` the whole device pixels of the frame left undrawn: the list's
bounds, or the effect's own where it has them (a backdrop's, a mask's), mapped by the transform in
force and cut by the clip in force and the surface, in whole pixels with no cast through `f32`; a
partial frame's is the union of each pass's share. Where the extent is unknown or does not map
affinely onto the frame, it is the clip alone: an effect without bounds of its own, a transform
with a perspective row, a projective group (its content stands in the pixels before its warp, and
the clip is the one in force where the group opened), and a mesh surface (in the surface's own
texels; the clip is the frame's where the outermost surface opened). Summing two frames' counters
keeps the earlier first. A `tracing` warning carries the count and the first one once per frame that has
any (`layers::recorder::report_left_out`); no state is kept across frames for it.

### §5. One stack of open scopes

The walk's open scopes are one stack of `WalkScope` (a clip's `ClipFrame`, a transform's
`TransformScope`, a follower's resolved transform with its `EntryAddress`), in place of the
dispatcher's `clip_frames` and `transform_scopes` and the recorder's `followers`. Its storage
lives in the painter (`FramePainter::walk_scopes`), keeps its capacity across frames and is
cleared when a frame begins, so a frame that failed or unwound leaves nothing for the next; a
rewind truncates it to the scope's entry. Each pop names the scope it closes
(`FramePainter::close_walk_scope`); a pop without its push is an engine bug that every build warns
of and ignores, never a restore of another scope's save.

### §6. A full frame is culled by its surface

A full frame walks with the surface as its cull, as a partial frame walks with its damage: a
slot, an effect with its scope or a chunk nothing of which lands on the surface, under the clips
above it, is not entered. `flui_layer::SubtreeCull` holds the spaces it stands in, a boundary's own
or one under an effect, eight of them inline for one-shot culls, and reuses a
`SubtreeCullScratch` kept on `FramePainter` (`SceneVersion::subtree_cull_with`) so a
warm walk of any depth asks the heap for nothing.

### Consequences

- Good, because a bad value in one display list costs that list, not the window.
- Good, because an unbalanced list cannot move or swallow its siblings.
- Good, because the rewind reuses the mark the recording cache already takes, and a type, not a
  rule, makes every chunk end.
- Bad, because a frame can show a scene with a region missing; an application that does not read
  the report sees a hole instead of a blank window.
- Bad, because a content fault stays missing until its node changes.
- Neutral, because a chunk already took its entry when the cache captured it; the scope extends
  that to every list and every effect's entry.
- Bad, because each row a scroll brings under a clip records again on the `DRAWS_TO_ADMIT` draws
  that admit it to the recording cache, where before the capture frame recorded every row once,
  the hidden ones included, and no later frame recorded any (`scroll_one_row_under_fixed_clip`
  held that and now holds at most the admission's draws per row entered). The cost is kept
  because the full frame's cull it comes from stops recording every row the surface or a clip
  hides whole on each frame that records, which a long list pays in every row it holds.

### Confirmation

- One total match classifies every error
  (`every_error_variant_is_classified_as_chunk_or_frame_by_one_total_match`).
- A list faulting after it drew a rect, a circle and glyphs, for each kind a list can raise,
  through a scene's chunks and a layer tree's pictures: nothing of it is drawn, the sibling draws
  at its own position, the frame presents, `chunks_left_out` is 1 and `first_left_out` names the
  kind and the device pixels (`a_list_that_faults_is_left_out_and_its_sibling_draws_at_its_position`,
  `a_picture_layer_that_faults_is_left_out`); the refused gradients and textures of
  `layer_effects_capture_as_specified` leave their lists out with the same outcome.
- The fault never reaches the latch, the charges go back and the next sibling charges
  (`a_chunk_left_out_does_not_latch_the_budget_so_the_next_sibling_charges`), those of a sibling
  segment the image path kept included
  (`a_rewind_gives_back_what_a_kept_sibling_segment_charged`); a fault after a `SaveLayer` or
  after a seal takes the layer or the segment back, and what the segment held before the list
  stays (`a_fault_after_a_save_layer_takes_the_layer_back`,
  `a_fault_after_a_seal_takes_the_marked_segment_back`,
  `content_before_a_list_survives_the_rewind_of_a_seal_its_layer_made`); a fault inside the
  list's own layer reaches the list through its `restore_layer`
  (`a_fault_inside_a_lists_layer_reaches_the_list_through_its_restore`); a list records nothing
  after its fault (`a_list_records_nothing_after_its_fault`).
- An unbalanced list is closed by its scope (`an_unbalanced_list_is_closed_by_its_scope`), and a
  list with more restores than saves keeps the walk's save and layer
  (`a_list_with_extra_restores_keeps_the_walks_save_and_layer`). A frame begun after a walk
  unwound starts with no scope open
  (`a_frame_begun_after_an_unwound_scope_starts_with_none_open`).
- The report counts a list two damage rects reach once
  (`a_list_two_damage_rects_reach_is_left_out_once`), names its bounds in the frame's pixels where
  it stands in other pixels
  (`left_out_bounds_are_in_the_frames_pixels_where_a_list_stands_in_others`), and the frame
  content path warns once (`a_frame_that_left_a_list_out_warns_once`).
- An effect whose input is refused, a non-finite transform, filter lengths past the finite range or a
  backdrop chain past its bounds, is not entered and is counted with its kind
  (`an_effect_whose_input_is_refused_is_not_entered`).
- `Limit` at 65 nested layers, a mask shader without a lowering and a closing error still fail
  the frame (`competing_effect_errors_and_limits_recover` in `layer_effects_capture_as_specified`).
- A panic inside a list's scope costs the list alone (ADR-0540;
  `a_panic_inside_a_faulting_lists_scope_costs_the_list_alone`), one at the frame's warning fails that
  frame alone, and of two in a walk the first is kept
  (`a_panic_at_the_frames_left_out_warning_fails_only_its_frame`,
  `two_panics_in_a_walk_keep_the_first`).
- A pop without a push leaves the painter's save depth unchanged
  (`a_pop_without_a_push_leaves_the_save_depth_unchanged`).
- A full frame does not enter a list outside the window
  (`a_full_frame_does_not_enter_a_node_outside_the_window`), and a warm walk deeper than eight
  boundaries allocates nothing (`a_warm_walk_deeper_than_eight_boundaries_allocates_nothing`).
- Registering a previously unregistered external texture redraws its owed bounds on the next
  frame without a scene change and never loops
  (`registering_a_missing_external_texture_redraws_its_owed_bounds`).
- A rewound scope releases the glyph tiles only it read this frame
  (`a_rewound_chunk_releases_the_tiles_it_alone_read`), and a faulting list inside a mesh surface's
  subtree is left out while its sibling draws
  (`a_fault_inside_a_mesh_surface_is_left_out_and_its_sibling_draws`).
- `rg` finds no `clip_frames`, `transform_scopes` or `followers` field in `crates/flui-engine`.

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
- The other findings of the audit of `layers/` are fixes inside accepted decisions; the ones not
  made yet are in [gaps](../gaps.md#the-engines-limits-its-code-does-not-lift-yet). An opacity of
  zero keeps its walk: the follower resolver sums the translations the walk pushes
  (`layers/dispatcher/layer_scope.rs`).
