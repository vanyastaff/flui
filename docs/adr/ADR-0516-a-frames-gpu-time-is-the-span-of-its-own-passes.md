# ADR-0516: A frame's GPU time runs from the begin of its earliest pass to the end of its latest

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-30: every pass begins with its label (§2), so a reader is told of each one and not of the named
  ones alone
- **Supersedes:** [ADR-0459](ADR-0459-flui-engine-measures-a-frame-through-one-timestamp-ring-one-phase-record-and-overlays-drawn-after-composition.md)
  §1 only, in the layout of an entry, in who writes a stamp and in what is discarded;
  [ADR-0388](ADR-0388-a-slot-frames-gpu-time-is-read-from-two-timestamp-passes.md) item 8, the approximation on a tiler
- **Related:** ADR-0388 (a frame's GPU time is
  part of its record), [ADR-0432](ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md) (passes recorded on
  another thread), [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md) (who begins a pass)
- **Sources:** `gfx-rs/wgpu` 31.0.1 (`wgpu-hal`), its issues 9414 and 11237; the WebGPU specification's timestamp
  section; Apple's "Converting GPU timestamps" and `MTLCounterSampleBuffer`; cited inline

## Context and problem statement

A slot's ring stamps a frame with two compute passes that hold nothing: one before the clear, one after the last pass
(ADR-0459 §1). The published time is the difference.

| Fact | Evidence |
|---|---|
| On macOS 27.3.1 on an Apple M1 a compute pass that holds nothing writes no stamp, so no frame has a GPU time: the four tests that ask for one fail | `a_slot_frame_is_timed_on_the_gpu_under_its_epoch` and three more, in every run |
| `wgpu-hal` records the same of encoders with nothing in them, and gives its own blit encoder a dummy write for it | `wgpu-hal/src/metal/command.rs:168-250` |
| Giving the pass work (a dispatch, or a render pass that clears) makes the stamps appear and the time wrong: in all 198 frames measured that draw a 3D card, a pass of the frame ended after the closing stamp, 1.0 ms later in the median and 2.96 ms at most | the same Mac, pass scopes armed |
| On Vulkan the begin of a pass is stamped at `TOP_OF_PIPE`, so the closing stamp is written when the queue reaches the pass, not when the passes before it have finished. Only the end of a pass is stamped at `BOTTOM_OF_PIPE` | `wgpu-hal/src/vulkan/command.rs:142-168`, `:1482` |
| On Direct3D 12 both ends are `EndQuery`, which waits for the work before it | `wgpu-hal/src/dx12/command.rs:990` |

The closing stamp is therefore the begin of a pass that depends on nothing, and Metal and Vulkan do not order it after the
frame's work. The question: what does a frame's GPU time measure, such that it is right on a GPU that runs passes side
by side?

## Decision drivers

- **A published time is a time** (ADR-0459): it is absent where it was not measured, never short.
- **One rule on every backend.** A number that means one thing on a Mac and another on Windows cannot be compared.
- **One mechanism per kind of measurement:** the ring already stamps passes, for pass scopes.
- **A fixed price:** no reallocation by frame, one query set a slot (Metal loses the device past 32 of them), nothing of
  the engine's own allocated in a warm frame.

## Considered options

1. Give the two passes work: a dispatch, or a clear of one texel.
2. A last pass that reads the frame's result, stamped at its end.
3. The command buffers' own times (`MTLCommandBuffer.GPUStartTime`, `GPUEndTime`) through `wgpu-hal`.
4. The frame's own passes carry the stamps, and its time is the span they cover.

## Decision

Chosen option: 4.

### §1. Every pass of a timed frame carries a pair

`FrameEncoder::begin_render_pass` is the one place a render pass begins. While the frame is timed, the encoder holds the
frame's `PassStamps`, lent by the slot's ring, and gives each pass the next pair of queries. No caller writes
`timestamp_writes`, and the two passes that held nothing are gone.

- **The time** is the latest end less the earliest begin over the frame's pairs.
- **It is absent when a stamp it rests on is missing.** Every pass owes its begin, and a pass that issued a draw owes its
  end; a pass that only clears writes no end on the M1, so it may lack one, and a frame in which nothing drew then has no
  time. `CountedPass` knows whether its pass drew.
  Without this rule a lost end of the last pass would publish the end of the one before it.
- **A stamp is one the GPU wrote for this frame.** 0 is not, nor is `u64::MAX` (`MTLCounterErrorValue`), nor the value the
  query held at the entry's last readback: `wgpu-hal` resets no query on Metal and Direct3D 12, so a query a driver
  skips keeps an older frame's stamp, and an older begin would make the time several frames long. After values nobody
  read (a dropped mapping, an unwind past the submission) a frame that writes a query whose value is not known publishes
  nothing.
- **The bound** is 512 passes, one query set of `3 × 512 × 2` queries a slot, 24 KiB (wgpu allows a set 4096 queries). A frame with more has no time, and
  the slot says so once: the pass without a pair may be the one that ends last.
- **A frame that begins no pass** (a presentation that only copies) has no time, and its entry is free at once, with the
  readback it had.

### §2. A pass scope is a name on a pair

Every pass begins with its label (`FrameEncoder::begin_render_pass`), so a reader tells each one apart. `PassScopeSeat`,
the painter's seat for it and `TimestampSlots` go. Arming no longer decides what is stamped, only whether a readback
delivers the pairs one by one, under ADR-0459's generations.

### §3. A pass recorded on another thread takes its pair before it is recorded

The replaying thread reserves a pair for each pass of a `Scene3dRecording` as it prepares it
(`FrameEncoder::reserve_pass`), and the recording begins the pass with it (`begin_reserved_pass`). Whether the pass drew
comes back through bits the pair shares with the entry. A reservation past the bound leaves the whole frame without a
time, as any pass past it does. A recording that panics fails its frame.

### §4. The resolve starts where it did

The ring takes the stamps back when the frame's last pass is encoded, before any overlay (ADR-0459 §4), so what comes
after is not timed. The resolve and the copy keep their own command buffers in the frame's one submission.

### Consequences

- Good, because a frame has a GPU time on a Mac, and on every backend the time ends when the work does.
- Good, because the passes and the frame are one mechanism: the frame's time cannot be shorter than a pass scope in it.
- Good, because a call site no longer carries timestamps, and a new pass is timed without knowing of them.
- Bad, because work outside a pass at the frame's two ends is not in its time: copies before its first pass, and the copy
  of the retained image into the window where the engine copies instead of drawing. Before, Direct3D 12 counted them.
- Bad, because each pass of each frame pays for a pair: two stamps on the GPU, and in `wgpu-core` the bookkeeping of a
  reset, which scans the whole set: 1 to 2 µs of CPU a pass (`wgpu`'s no-op backend, a cloud x86-64 core), and a third of
  that with 64 pairs an entry. The bound is what this price buys.
- Bad, because times published before and after differ, so a stored trend shows a step.
- Neutral, because two frames of a slot may overlap on a tiler: each has its own span, and they do not add up to the
  time the GPU was busy.

### Confirmation

- `a_frames_time_is_the_span_of_its_stamps`: a table over resolved stamps, with passes side by side, a clear without an
  end, a drawn pass without one, an error stamp and clears alone.
- `a_stamp_left_by_an_earlier_frame_is_not_this_frames`: an unchanged query, a faulted frame, an entry nobody read, then a
  longer frame; `an_entry_forgets_stamps_that_nobody_read`: when that is.
- `a_pass_that_draws_owes_its_end`: which passes tell the entry that they drew.
- `every_pass_of_a_timed_frame_carries_a_pair`: over a scene with a blur, a clip mask and a 3D scene the worker records,
  the pairs taken equal `GpuWork::render_passes`, and the frame is timed.
- `a_frame_with_more_passes_than_pairs_has_no_time` and `a_frame_without_a_pass_gives_its_entry_back`.
- `a_slot_frame_is_timed_on_the_gpu_under_its_epoch`, `frames_that_never_submit_give_their_entries_back` and
  `two_armed_slots_each_read_only_their_own_passes`, on an Apple M1 by hand and at night on a hosted Mac.
- `a_warm_timed_frame_allocates_only_the_pass_times_it_was_asked_for`.

## Pros and cons of the options

### 1. Two passes with work

- Good, because it is a few lines.
- Bad, because it publishes a time that is short, as measured above. Nothing the pass touches makes it wait.

### 2. A last pass that reads the frame's result

- Good, because a dependency orders it on every GPU.
- Bad, because a window's image is not always one a shader may read, so the pass would need a copy of it.
- Bad, because it adds a pipeline and a load of the target to every frame to measure it.

### 3. The command buffers' own times

- Good, because Metal reports them without a query.
- Bad, because it reaches under `wgpu` for one backend, and the others have no such time, so a frame would be timed by
  two rules.

### 4. The span of the frame's own passes

- Good and bad as above.
