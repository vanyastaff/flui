# ADR-0540: A display list whose recording panics is left out, and its frame is drawn again at once with a new painter

- **Status:** Proposed (2026-12-25)
- **Date:** 2026-12-25
- **Supersedes:** [ADR-0463](ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md)
  §2 only for the clause that a panic stays the frame's error;
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §7 only for
  the clause that the panicking frame settles `Retry`, where the panic has a place in the scene (§1)
- **Related:**
  [ADR-0478](ADR-0478-a-render-object-whose-paint-panics-is-left-out-of-its-frame-poisoned-until-marked-again-and-reported-as-a-contained-panic.md)
  (the same rule for a render object's own paint, whose word, poison, this record takes),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §2 (a
  chunk's owner, ordinal and content version),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (the fault a frame raised before it unwound decides its status),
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
| A recording fault that is no panic leaves its list or effect out, and the rest of the scene draws | ADR-0463 §1, §2 |
| The walk knows the entry it stands at: `SceneVisitor::enter` and `exit` are given its `EntryAddress` | `layers/walk.rs:150-290` |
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
- **A scene without a broken list pays nothing** a counter or an allocation test can see.
- **No spin.** One content of one list is tried once, and the draws a frame makes are bounded.
- **The panic is reported,** with the place it came from, and once for a list that panics in every
  version of an animation.
- **A test does not pass over an engine's panic** because the frame was shown.

## Considered options

1. Fail the frame, as now.
2. Catch around each list, rewind its `ChunkScope` and keep the painter.
3. Fail the frame, remember the list, and leave it out of the window's next frame.
4. Drop the painter, remember the list by its place and its content, and draw the frame again at
   once without it.
5. Give the raster work a process, or a device, of its own and restart it, as browsers do.

## Decision

Chosen option: 4, because it is the one that shows the frame and draws from nothing an unwind
crossed. Its price, a painter made anew, is paid only by a frame that panicked.

### §1. The walk says where it stands

`Recorder::enter` and `Recorder::exit` (`layers/walk.rs`) note the `EntryAddress` they work at in
the slot's `PoisonedEntries` (§2) before they do anything and take the note back when they are
done, so a note that is still there after an unwind names the list or the effect layer whose
recording panicked. Closing an effect layer composes its subtree, so a panic there is the effect's.
The note is one `Option<EntryAddress>` stored by value.

A panic without a note has no place in the scene: opening a boundary's own offset, joining and
lowering the draws, replaying them, the submission, the present. It fails the frame as before
(ADR-0305 §7).

### §2. What is remembered, and until when

`PoisonedEntries` belongs to the slot's record in `GpuContext`, is lent to the painter for a draw
and taken back before the painter goes, as the slot's textures are. It holds at most 64 entries of

```rust
struct PoisonedEntry {
    place: Place,          // the node, the render object that painted it, its ordinal, list or effect
    content: Recorded,     // Recorded::List(ContentVersion) | Recorded::Effect(Weak<BoundaryContent>)
}
```

- **The same content is not recorded again.** Where the walk enters a place that is held with the
  content the scene has there, it leaves the list out, or the effect with its subtree, and counts
  it as ADR-0463 counts a refused one, with the new kind `LayerFault::Panicked`.
- **Another content is tried,** since it may be the repaired one. Drawn, it takes its place out of
  the record; panicking, it takes the entry over. So an animation that panics in every version holds
  one entry and not one a frame.
- An effect layer has no version of its own, so its content is the boundary's it stands in: a
  repaint of anything in that boundary tries it again.
- The record goes with its slot and is cleared when the device is rebuilt, since what panicked may
  have been the device's limit. When it is full, the entries whose place the scene no longer has go
  first, then the oldest.

A place and not a timer decides, so nothing is owed a wake: what the record holds back changes only
with a new scene, which draws anyway.

### §3. The frame is drawn again at once

`GpuContext::render` draws the frame again when the unwind left a place that was not held with that
content, dropping the torn painter raised no second panic, and no GPU fault was captured. The draw
starts from a new painter and repaints in full, since the region of a list that is left out is not
the frame's damage. Its answer is the frame's answer: shown, hidden, refused by the surface. A
window's surface is configured first, because the draw that unwound did not present the image it was
given.

Each further draw follows one more poisoned place, and one draw of a frame poisons at most as many
as the record holds; past that the frame fails with its first panic. The places stay held, so the
window's next change goes on from there.

A capture (`HeadlessRenderer`) and a lent scene (`RasterExecutor::render_immediate`) are not drawn
again: their caller is waiting for the pixels of this scene, and the panic is resumed to it.

### §4. A tessellation that panics

`PathCache::cut_tile_mesh` runs lyon after the walk, for a fill whose tiles already draw it. A panic
there is caught at the call: its scratch (the `Tessellator`, the stroker) is replaced by a new one,
the fill is marked as one that cannot be cut, and the frame draws its fills from tiles, as it does
for a fill lyon refuses. The painter stays: the call writes to the scratch and, once it has
returned, to the entry.

### §5. Who hears of it

`RasterBackend::take_contained(&mut self, slot) -> Option<ContainedPanic>` answers what the slot's
last draw contained and answered all the same: whether the painter was torn, and the first payload
that is to be reported. The executor counts a torn painter as a reset, as it does for a frame that
unwound, and holds the payload as the slot's `SlotFailure::Panicked` beside the frame's own status.
The application reports it as `FrameFailureKind::CallbackPanic` with `FailureDisposition::Contained`,
through the path a panic beside a shown frame already takes.

- A place that panics again with other content while it is held is not reported again: its payload
  goes to `discard_payload` and a `debug` event. A place that drew in between starts anew.
- Each poisoned place is one `error` event with the render object that painted it, the node, the
  ordinal and whether it was a list or an effect.
- `RasterCounters::first_left_out` names the region and `LayerFault::Panicked` for as long as the
  frame shows without it.

### Consequences

- Good, because a window with a broken list goes on drawing, and one rule covers a list that is
  refused and one that panics.
- Good, because nothing in the recording code has to be unwind-safe: what the unwind crossed is
  dropped whole, as it was.
- Good, because the report says which render object painted the list, which a frame's panic did not.
- Bad, because a frame can show a scene with a region missing, and input still reaches what is not
  drawn, as with a refused list (ADR-0463).
- Bad, because a list that panics in every version of an animation costs a painter a frame. On
  lavapipe a frame of a new painter took 6.4 to 6.6 ms against 2.2 to 3.0 ms of a warm one, and
  the other windows repaint in full at their next frame. Several such lists at once cost as many.
  Skipping versions for a time would spare it and could leave out the one that is whole; the place
  would then be owed a frame by a timer.
- Bad, because a panic whose cause was not the content (a subscriber's, a limit since raised)
  leaves the list out until its content changes or the device is rebuilt.
- Neutral, because the web builds with `panic=abort`: a panic there still ends the page's program.

### Confirmation

- A scene of a list that panics beside a whole one is shown in the same frame, the whole one's
  pixels in place and the other's region bare; the second frame records neither again
  (`a_list_that_panics_is_left_out_and_its_frame_is_shown`).
- An effect that panics where it opens, and one where it closes, is left out with its subtree
  (`an_effect_that_panics_is_left_out_with_its_subtree`).
- The next version of the list draws, and one that panics again is not reported again
  (`a_list_draws_again_with_its_next_content`,
  `a_list_that_panics_in_every_version_is_reported_once`).
- Two lists that panic in one frame are both left out and the first panic is the one reported
  (`two_lists_that_panic_in_one_frame_are_both_left_out`); more than the record holds fail the frame
  with the first (`more_lists_than_the_record_holds_fail_the_frame`).
- A panic without a place, one with a GPU fault beside it and one whose painter panics as it goes
  fail the frame as before (`a_panic_after_the_walk_fails_its_frame`,
  `a_fault_beside_a_panic_decides_the_frame`, `two_panics_in_a_walk_keep_the_first`).
- A capture resumes the panic (`a_capture_resumes_the_panic_of_a_list`).
- A window's surface is configured before the second draw and shows it
  (`a_window_shows_the_frame_it_drew_again`, on a real X window).
- A panic of the tessellator leaves the frame on its tiles, keeps the painter, and is not met again
  by the same fill (`a_fill_whose_tessellation_panics_is_drawn_from_tiles`).
- The executor holds the payload beside a `Presented` status and counts the reset, over a scripted
  backend (`a_contained_panic_is_held_beside_the_shown_frame`).
- A frame of a scene without a poisoned entry allocates nothing more: the engine's allocation tests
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
  the path and image caches, the scratch of lyon and of the font stack can each be half written at any
  panic point. The rule that they never are would be one no type holds, and its breach would
  show as wrong pixels in another list.
- §4 takes this form for the one call whose writes are all to a scratch of its own.

### 3. Leave the list out of the next frame

- Good, because one draw a frame is kept, and no answer changes its meaning.
- Bad, because the application draws nothing until the next change after a panic, so it would have to
  retry at once, and it would do so with a new content where one is animated: each frame meets its own
  panic and none is shown.
- Remembering the place alone, whatever its content, would show those frames. A list that is repaired
  then waits for a timer, and a timer needs a wake where nothing else moves.

### 4. Drop the painter and draw again at once

- Good, because the frame is shown, a repaired list draws with the scene that brings it, and
  nothing is drawn from state an unwind crossed.
- Bad, because the painter's caches are filled again, for every window.

### 5. A process or a device of its own

- Good, because it contains what no unwind does: an abort, a driver's crash, `panic=abort`.
- Bad, because a mobile application and a page cannot have the process, a texture's path between
  processes is a design of its own, and a restarted process meets the same list: Chromium and
  Firefox count the restarts and give up on the GPU.
- A lost device is already rebuilt (ADR-0305 §8), which answers the driver's part.

## More information

The rule for a list that is refused with an error stays ADR-0463's, and the rule for a panic in a
render object's own paint ADR-0478's.
