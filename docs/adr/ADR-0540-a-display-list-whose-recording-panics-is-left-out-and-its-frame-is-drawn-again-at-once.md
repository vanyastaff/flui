# ADR-0540: A display list whose recording panics is left out, and its frame is drawn again at once with a new painter

- **Status:** Proposed (2026-12-25)
- **Date:** 2026-12-25
- **Related:**
  [ADR-0463](ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md)
  (a list refused with an error; its §2 keeps a panic the frame's error),
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §7 (a frame
  that panics settles `Retry` and drops the painter),
  [ADR-0478](ADR-0478-a-render-object-whose-paint-panics-is-left-out-of-its-frame-poisoned-until-marked-again-and-reported-as-a-contained-panic.md)
  (the rule for a render object's own paint, whose word, poison, this record takes; it calls a panic
  in the engine the frame's),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §2, §9 (a
  chunk's owner, ordinal and content version, and what a kept recording is keyed by),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (the fault a frame raised before it unwound decides its status),
  [ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md) §2 (a shown
  frame that asks for one more),
  [ADR-0515](ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md)
  (the frame's fills are cut into triangles after its walk),
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) and
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (panic containment)
- **Sources:** `chromium/chromium` `content/browser/gpu/fallback.md`; Bugzilla 1879504 (Firefox);
  `servo/servo` pull request 30290; `nical/lyon` issues 500, 521, 562, 599, 674 and 953

## Context and problem statement

At `caec0880`; paths are under `crates/flui-engine/src/` unless named:

| Fact | Evidence |
|---|---|
| Every draw of a slot runs in one catch; a panic in it drops the painter every slot shares and is resumed to the executor | `gpu_context.rs:689-874`, `gpu_context/warmup.rs:325` |
| The executor settles the frame `Retry`, holds the payload as the slot's failure and counts a painter reset, after which every window's next frame repaints in full | `executor/draw.rs:144-161`, `executor.rs:1566`, `crates/flui-app/src/app/runner/raster_host/slot_surface.rs:553-569` |
| The application refuses such a frame and draws nothing until the window's next change, whose frame meets the same list | `crates/flui-app/src/app/runner/raster_host/frame_submit.rs:260-265` |
| A recording fault that is no panic leaves its list, or the effect layer it opens, out, and the rest of the scene draws | ADR-0463 §1, §2 |
| The walk knows the entry it stands at: `SceneVisitor::enter` is given its `EntryAddress` | `layers/walk.rs:150-290` |
| What a recording reads beside its content is known: the device transform without its whole pixels, the size of the target, whether text has stripes | `record/cache/key.rs`, `RasterKey` and `AmbientKey` |
| The recording code holds 88 assertions and `expect`s and 20 `debug_assert`s of its own in 43 000 lines, slices as it goes, and calls lyon, the font stack and a `tracing` subscriber | `layers/`, `painter/`, `record/`, tests left out |
| A frame's fills are cut into triangles by lyon after its walk, by path cache entry and not by list; a fill that cannot be cut keeps the frame on its tiles | `record/batches/frame_fills.rs:118`, `record/path_cache.rs:752-830` |
| lyon's tessellator has panicked on paths applications draw more than once | its issues 500, 521, 562, 599, 674, 953 |

So one display list the engine panics on stops its window: every change of it is drawn, fails and is
not shown, for as long as the list is in the scene. The same list refused with an error costs only
itself. What does the engine draw when the recording of a list panics, what does it remember, and
who hears of the panic?

Browsers answer this with a process. Chromium restarts its GPU process and falls back to software
after "usually 3 crashes in a short timeframe"; Firefox restarts its own up to
`layers.gpu-process.max_restarts` times, six by default, and then draws in software; Servo shows a
page in place of a document whose thread panicked. None of them leaves out the one element that
fails, since a crashed process does not say which it was. An unwinding thread does.

## Decision drivers

- **One broken list costs itself,** as one refused list does: the rest of the window draws and
  moves in the same frame.
- **Nothing that was open across an unwind is drawn from again.** No rule that every cache and
  arena the recording writes stays whole at every panic point, since no type holds such a rule.
- **A list that is whole again draws again,** without a change of the scene where the scene was not
  what broke it.
- **The cost of a broken scene is bounded** per frame, however many lists are broken and however
  they change, and an idle window stays idle.
- **A scene without a broken list pays nothing** a counter or an allocation test can see.
- **The panic is reported,** with the place it came from, and once for a list that panics in every
  version of an animation.
- **A test does not pass over an engine's panic** because the frame was shown.

## Considered options

1. Fail the frame, as now.
2. Catch around each list, rewind its `ChunkScope` and keep the painter.
3. Fail the frame, remember the list, and leave it out of the window's next frame.
4. Drop the painter, remember the list by its place and what it was recorded from, and draw the
   frame again at once without it.
5. As 4, but after the first panic walk the scene once with a painter that is thrown away, catching
   around each list, and draw once more without all that panicked.
6. Give the raster work a process, or a device, of its own and restart it, as browsers do.

## Decision

Chosen option: 4, because it is the one that shows the frame and draws from nothing an unwind
crossed. Its price, a painter made anew, is paid only by a frame that panicked.

### §1. The walk says where it stands

`Recorder::enter` (`layers/walk.rs`) notes the `EntryAddress` of a display list or an effect layer
in the slot's `PoisonedEntries` (§2) before it records the list or opens the effect, and takes the
note back when that is done. A note that is still there after an unwind names the entry whose
recording panicked. It is one `Option<EntryAddress>` stored by value.

A panic without a note has no place of its own in the scene and fails the frame as before (ADR-0305
§7): closing an effect layer, whose children are recorded by then, as ADR-0463 §2 has it for an
error there; opening a boundary's own offset; joining, lowering and replaying the draws; the
submission; the present.

### §2. What is remembered, and when it is tried again

`PoisonedEntries` belongs to the slot's record in `GpuContext`, is lent to the painter for a frame
and taken back before the painter goes, as the slot's textures are. An entry holds

- its place: the node, the render object that painted it, its ordinal, and whether it is a list or
  an effect layer;
- what it was recorded from: the content (the list's `ContentVersion`; for an effect layer, which
  has no version, the boundary's content it stands in, held as a `Weak`), the `RasterKey` and the
  `AmbientKey` it was entered under, and for a list that draws external textures the count of the
  slot's texture updates.

The walk leaves out an entry whose place is held, the effect with its subtree, and counts it as
ADR-0463 counts a refused one, with the new kind `LayerFault::Panicked`. One that was recorded from
something else than what the scene has there now is **due**:

- **A frame tries one due entry**, the first it meets, or the one that has waited longest. Drawn, it
  leaves the record; panicking, it is held with what it was recorded from this time.
- **The others wait.** A shown frame that left a due entry untried owes the window one more, full
  frame, through the seam that asks for the glyphs a frame left out (`RasterBackend::owes_glyphs`,
  ADR-0511 §2, renamed for both). Each such frame settles one entry, so an idle window stops after
  as many frames as entries were due.

A scroll by whole pixels makes nothing due, since `RasterKey` leaves them out. A zoom, a repaint and
a new frame of a video do.

The record goes with its slot and is cleared when the device is rebuilt, since what panicked may
have been the device's limit. It holds at most 256 entries. When it is full, those whose place the
scene no longer has make room; an entry the scene has is never dropped for another, so a scene with
more broken lists fails its frames as before, at the price of one painter each.

### §3. The frame is drawn again at once

`GpuContext::render` draws the frame again when the unwind left a note, the entry was not held or
was due, dropping the torn painter raised no second panic, and no GPU fault was captured. The draw
starts from a new painter and repaints in full, since the region of a list that is left out is not
the frame's damage. Its answer is the frame's answer: shown, hidden, refused by the surface.

A place the record did not have costs one draw, once. So a frame that brings many broken lists at
once is late by as many draws, 256 at most, and every frame after it draws at most twice.

A capture (`HeadlessRenderer`) and a lent scene (`RasterExecutor::render_immediate`) are given no
record: they leave nothing out, draw once, and the panic is resumed to their caller, who is waiting
for the pixels of this scene, the second time as the first.

### §4. A tessellation that panics

`PathCache::cut_tile_mesh` runs lyon after the walk, for a fill whose tiles already draw it. A panic
there is caught at the call: its scratch (the `Tessellator`, the stroker) is replaced by a new one,
the fill is marked as one that cannot be cut, and the frame draws its fills from tiles, as it does
for a fill lyon refuses. The painter stays: the call writes to the scratch and, once it has
returned, to the entry. The payload goes the way of §5; a capture resumes it once its pixels are
drawn.

### §5. Who hears of it

`RasterBackend::take_left_out_panic(&mut self, slot)` answers the first panic the slot's last draw
contained and answered all the same. The executor holds it as `SlotFailure::LeftOut(payload)`, a
variant of its own beside `Panicked`, whatever the frame's status is. The application reports either
one as `FrameFailureKind::CallbackPanic` with `FailureDisposition::Contained`, and settles the frame
of a `LeftOut` by its status alone: `Panicked` refuses a frame that settled `Retry` until the next
change, which would lose the frame whose second draw found its surface busy.

- **No other window hears of it.** A contained panic is no painter reset for the owners
  (`DeviceSnapshot::painter_epoch`): the windows' images are committed and the scenes are theirs, so
  their next frames draw their damage with the new painter. Counting it would repaint each window's
  root boundary, make an effect layer in it due, and feed the panic that caused it.
- A place that panics again while it is held is not reported again: its payload goes to
  `discard_payload` and a `debug` event. A place that drew in between starts anew.
- Each newly held place is one `error` event with the render object that painted it, the node, the
  ordinal and whether it was a list or an effect layer.
- `RasterCounters::first_left_out` names the region and `LayerFault::Panicked` for as long as the
  window shows without it.

### Consequences

- Good, because a window with a broken list goes on drawing, and lists and effect layers that panic
  are left out where ADR-0463 leaves out those that are refused.
- Good, because nothing in the recording code has to be unwind-safe: what the unwind crossed is
  dropped whole, as it was.
- Good, because the report says which render object painted the list, which a frame's panic did not.
- Bad, because a frame can show a scene with a region missing, and input still reaches what is not
  drawn, as with a refused list (ADR-0463).
- Bad, because a list that panics in every version of an animation costs a painter a frame. On
  lavapipe a frame of a new painter took 6.4 to 6.6 ms against 2.2 to 3.0 ms of a warm one.
- Bad, because the first frame of a scene with many broken lists takes one draw for each.
- Bad, because a list whole again waits for its turn: with several due, one frame each.
- Neutral, because a panic of a `tracing` subscriber inside a list leaves that list out until
  something it is recorded from changes.
- Neutral, because the web builds with `panic=abort`: a panic there still ends the page's program.

### Confirmation

- A scene of a list that panics beside a whole one is shown in the same frame, the whole one's
  pixels in place and the other's region bare; the second frame records neither again
  (`a_list_that_panics_is_left_out_and_its_frame_is_shown`).
- An effect layer that panics as it opens is left out with its subtree, and one that panics as it
  closes fails its frame (`an_effect_that_panics_as_it_opens_is_left_out_with_its_subtree`,
  `an_effect_that_panics_as_it_closes_fails_its_frame`).
- A held list draws once its content, its scale or its texture is another, and not after a scroll
  (`a_held_list_is_tried_when_what_it_is_recorded_from_changes`).
- Of three due lists a frame tries one, the frames it owes try the others, and then none is owed
  (`a_frame_tries_one_due_list_and_owes_a_frame_for_the_rest`).
- A list that panics in every version is reported once
  (`a_list_that_panics_in_every_version_is_reported_once`), two that panic in one frame are both
  left out and the first is the one reported
  (`two_lists_that_panic_in_one_frame_are_both_left_out`), and one more than the record holds fails
  each frame with one painter (`more_broken_lists_than_the_record_holds_fail_the_frame`).
- A panic without a place, one with a GPU fault beside it and one whose painter panics as it goes
  fail the frame as before (`a_panic_after_the_walk_fails_its_frame`,
  `a_fault_beside_a_panic_decides_the_frame`, `two_panics_in_a_walk_keep_the_first`).
- Two captures of one scene both resume the panic (`a_capture_resumes_the_panic_of_a_list`).
- The other window of a context draws its next partial frame as partial, with the right pixels
  (`a_contained_panic_costs_the_other_window_no_repaint`).
- A panic of the tessellator leaves the frame on its tiles, keeps the painter, and is not met again
  by the same fill (`a_fill_whose_tessellation_panics_is_drawn_from_tiles`).
- The executor holds `LeftOut` beside whatever the frame settled, and counts no reset, over a
  scripted backend (`a_contained_panic_is_held_beside_the_frames_status`); the application retries a
  frame that settled `Retry` with it (`a_retry_beside_a_contained_panic_is_retried`).
- A frame of a scene without a held entry allocates nothing more: the engine's allocation tests
  and perf baselines stay as they are.
- The engine's own tests draw through one helper that fails when a draw contained a panic its test
  did not take.

## Pros and cons of the options

### 1. Fail the frame

- Good, because the state after a panic is the simplest there is.
- Bad, because the window stands still for as long as the list is in its scene, and an error in the
  same place does not do that.

### 2. Catch around each list and keep the painter

- Good, because it costs a rewind and no painter, and the frame needs no second draw.
- Bad, because a rewind gives back arenas and stacks and not what the caches hold: the glyph pages,
  the path and image caches, the scratch of lyon and of the font stack can each be half written at
  any panic point. The rule that they never are would be one no type holds, and its breach would
  show as wrong pixels in another list.
- §4 takes this form for the one call whose writes are all to a scratch of its own.

### 3. Leave the list out of the next frame

- Good, because one draw a frame is kept, and no answer changes its meaning.
- Bad, because the application draws nothing until the next change after a panic, so it would have to
  retry at once, and it would do so with a new content where one is animated: each frame meets its own
  panic and none is shown.

### 4. Drop the painter and draw again at once

- Good, because the frame is shown and nothing is drawn from state an unwind crossed.
- Bad, because the painter's caches are filled again, and many lists broken at once are found one
  draw at a time.

### 5. Find every broken list in one walk

- Good, because a frame of any number of broken lists takes three draws.
- Bad, because the walk goes on with the painter the first panic tore, which is thrown away and yet
  judges: a list it panics on may be whole, and would be left out until something of it changed. To
  try each again with a new painter is option 4.

### 6. A process or a device of its own

- Good, because it contains what no unwind does: an abort, a driver's crash, `panic=abort`.
- Bad, because a mobile application and a page cannot have the process, a texture's path between
  processes is a design of its own, and a restarted process meets the same list: Chromium and
  Firefox count the restarts and give up on the GPU.
- A lost device is already rebuilt (ADR-0305 §8), which answers the driver's part.

## More information

Accepted with its code, this record supersedes ADR-0463 §2 for the clause that a panic is the
frame's error, and ADR-0305 §7 for the clauses that a panicking frame settles `Retry` and that every
slot's caches go with a reset the owners hear of, each only where the panic has a place (§1). The same
change rewrites what teaches the old rule: ADR-0478's sentences on the engine side, "A panic is
contained to its frame" in `crates/flui-engine/ARCHITECTURE.md`, the row of a panicking recording in
`docs/PANIC-POLICY.md`, the entry of `docs/gaps.md` on the engine's limits, and the test
`a_panic_inside_a_faulting_lists_scope_fails_only_its_frame`, which asserts `Retry` for a panic
inside a list.
