# ADR-0460: A frame's GPU errors reach its outcome, and one classification and one owner of owed damage decide the retry

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0267](ADR-0267-a-lost-gpu-device-is-rebuilt-on-a-backoff-and-given-up.md)
  (a lost device is rebuilt: kept),
  [ADR-0334](ADR-0334-a-failed-frame-is-painted-again-after-the-dropped-frame-backoff.md) (a failed
  frame is painted again after the backoff: kept),
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a failure names its layer), [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md)
  (no allocation on a warm frame), [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §2 (state two threads share), [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (rows), [ADR-0459](ADR-0459-flui-engine-measures-a-frame-through-one-timestamp-ring-one-phase-record-and-overlays-drawn-after-composition.md)
  §4 (the slot's owed region)
- **Sources:** `gfx-rs/wgpu@v31.0.1`; `bevyengine/bevy@v0.20.1`; `linebender/vello@v0.12.1`;
  `emilk/egui@0.38.1`; `iced-rs/iced@0.14.0`; `flutter/flutter@3.50.1`; the WebGPU
  specification's error scopes; cited inline

## Context and problem statement

How a GPU error inside a frame reaches the frame's result, at `d6fd241781`:

| Fact | Evidence |
|---|---|
| No frame runs under an error scope; the device's uncaptured-error handler only logs. A buffer or texture the frame fails to allocate, a validation error in its encoding or an internal error in a pipeline it builds is logged, and the frame settles `FrameStatus::Presented` | `gpu_context/rebuild.rs:128-135`; `push_error_scope` appears only in `pipelines/store.rs:238` and a test |
| An error the engine does return is classified twice: `Error::recoverability` (public, three classes) and `executor::draw::classify` (seven statuses). They disagree: `SurfaceValidation` is `Unrecoverable` in the first and `SurfaceStale`, which the runtime retries, in the second; `GpuUnavailable` and `GpuProgress` are `Fatal` and `DeviceLost`. `recoverability` has one production caller, `classify`'s fallback arm | `error.rs:508-560`, `executor/draw.rs:105-118` |
| A full repaint is owed in three places: `ExecutorSlot::full_redraw` (scene side), `FrameProtocol::force_full_next_frame` (armed when a frame begins, withdrawn when it commits) and the `DamageTracker`'s `full_repaint`; the headless renderer reaches the third through its own `mark_full_repaint` | `executor.rs:167,1463`, `frame/protocol.rs:460,537,600`, `frame/damage.rs:76`, `headless.rs:1205` |
| A lent frame maps `Drawn` back to the `PresentOutcome` that `draw` mapped it from | `executor.rs:362-372`, `executor/draw.rs:72-81` |
| A contained panic settles `FrameStatus::Retry`, as a timeout does; `FrameOutcome::panicked` and the slot's held failure tell the owner which frame panicked, and the host forgets its base for it | `executor.rs:1302-1305`, `flui-app/src/app/runner/raster_host/frame_submit.rs:335-376` |
| A lost device is marked by the device-lost callback and rebuilt on a backoff (ADR-0267); wgpu never sends device loss to scopes or to the uncaptured handler | `gpu_context/rebuild.rs:137-152`; `wgpu-core/src/error.rs:100` |

wgpu 31 routes an out-of-memory, validation or internal error of `create_buffer`,
`create_texture`, `Queue::write_buffer`, `Queue::submit` and `map_async` to the innermost error
scope of the calling thread whose filter matches, and otherwise to the uncaptured handler, which
it calls on that same thread right after it releases its own lock
(`wgpu-core/src/error.rs:150-178`, `wgpu/src/backend/wgpu_core.rs`; scopes are per thread since
wgpu 28, PR 8685). `Surface::get_current_texture` reports a failed acquire as
`CurrentSurfaceTexture::Validation`. Metal command-buffer execution errors are not reported at all
(wgpu 9545, 11326).

The question: how does a frame learn of the GPU errors its own work raised, and which one record
decides what the frame became and what the slot owes next?

## Decision drivers

- **A frame's status is true.** A frame whose work raised an error is never `Presented`, and the
  error names its kind and its message.
- **Attribution.** An error raised by another thread's upload or by an earlier frame's late
  answer is not charged to this frame.
- **No cost on a clean frame:** no allocation (ADR-0328), no wait, on every target.
- **One classification per error, one owner per piece of owed state.**
- **Recovery that terminates:** an out-of-memory frame frees what the engine holds and tries
  once more; a second failure is a failed frame on the dropped-frame backoff (ADR-0334), never a
  loop.

## Considered options

1. Three error scopes (`OutOfMemory`, `Validation`, `Internal`) pushed around each frame's work
   and popped after it, on every target.
2. A per-device error window: the frame opens it on its thread, the uncaptured handler writes the
   first error raised on that thread into it, the frame closes it before present and reads it; on
   wasm32, where the handler fires later, error scopes whose answers settle the frame by epoch.
3. Keep logging, and validate in debug builds only (Vello, egui and iced keep no frame-level
   error record).
4. Treat every uncaptured error as fatal and stop rendering (Bevy's default `StopRendering` with
   `AppExit::error()`).

## Decision

Chosen option: 2.

### §1. The frame's error window

`device::FrameErrors` (row 1) belongs to a `DeviceDomain` and is shared with its uncaptured
handler, a wgpu callback that runs on whichever thread made the failing call: a crossing ADR-0323
§2 names for driver callbacks, held in a `CrossThreadMutex` that is locked twice per frame and
once per error.

- `FrameErrors::open(epoch)` before the frame's first GPU call returns a guard; it records the
  current thread and the epoch. Dropping the guard closes the window on every exit, an unwind
  included.
- The handler, on the thread that has a window open, keeps the window's first error of each
  kind: `OutOfMemory`, `Validation`, `Internal`, with wgpu's message. On any other thread, or
  with no window open, it logs as today. The message is the only allocation, made on the error
  path.
- The window closes after the frame's submit and before its present. A frame with an error does
  not present; its acquired texture is dropped unpresented.

On wasm32 the handler fires from a browser event after the frame has settled, so the frame pushes
the three scopes instead and keeps their `pop` futures; each future's answer arrives with the
frame's epoch, and an error answer settles a correction (§2). A future costs one allocation per
scope on wasm32, which ADR-0328's bar does not hold there today.

### §2. One classification

`Error::frame_status(&self) -> FrameStatus` replaces `Error::recoverability`, `Recoverability` and
`classify`: one exhaustive match, owned by `error` (row 0, which takes `FrameStatus` down with
it), with the surface effect beside it. Each variant has the status `classify` gives it today; the
disagreeing classes resolve to `classify`'s answer, the one the host acts on.

A frame's captured errors map as follows:

| First error in the window | Status | The engine then |
|---|---|---|
| `OutOfMemory` | `Retry` | releases its pools and caches as under critical memory pressure (`ReclaimMode::Pressure(Critical)`) and owes the slot a full frame; a second out-of-memory frame in a row is `Failed` |
| `Validation`, `Internal` | `Failed` | reports the message on `flui.gpu` at error level, with the frame's epoch |

`FrameOutcome` carries the kind (`gpu_error: Option<GpuErrorKind>`), and the host's frame failure
report names it. A wasm32 correction for an already settled frame reports the error and owes the
slot a full frame; the screen keeps the frame until then.

A contained panic keeps its status: `Retry`, with `panicked` and the slot's held failure as its
record. The audit's finding that a panic and a timeout are one `Retry` holds only for the status;
the owner tells them apart through that record, and a new status would be a second record of the
same fact.

`Drawn::Shown` keeps the backend's `PresentOutcome`, so a lent frame returns it instead of mapping
it back.

### §3. One owner of owed damage

The slot's `DamageTracker` owns everything the screen is owed: rectangles, a full repaint and its
`FullReason`, and (ADR-0459 §4) the overlay rectangles.

- `FrameProtocol::force_full_next_frame` becomes the tracker's in-flight mark: a frame that
  begins marks the tracker, and only its commit withdraws the mark.
- `ExecutorSlot::full_redraw` becomes a call that owes `Full(reason)` to the slot's tracker
  through the backend, so the executor keeps no copy.
- `HeadlessRenderer::mark_full_repaint` goes; its tests owe damage through the publication, as a
  host does.

### Consequences

- Good, because an out-of-memory or validation error in a frame's work reaches the frame's
  status, its report and its retry, and the host never counts that frame shown.
- Good, because a clean frame pays two uncontended locks and allocates nothing on native.
- Good, because one match classifies an error and one tracker holds what a slot owes.
- Bad, because the window depends on wgpu calling the handler on the failing thread; a wgpu that
  moved the call elsewhere would charge errors to no frame. The test in Confirmation holds it.
- Bad, because Metal command-buffer execution errors still reach no frame (wgpu 9545); a row of
  `platform-parity.toml` records it.
- Bad, because on wasm32 a failed frame may stay on screen until its correction is drawn.

### Confirmation

- An executor test on a device whose buffer limit a frame's upload exceeds: the frame settles
  `Retry` with `GpuErrorKind::OutOfMemory`, is not presented, and the next frame is full; a second
  such frame settles `Failed`.
- An executor test whose frame encodes a validation error: `Failed`, with the message in the
  report.
- An upload from another thread that fails during a frame is logged and the frame settles
  `Presented`.
- `warm_frame_allocations` holds 0 allocations with the window.
- A table test over every `Error` variant asserts its `frame_status`; `Recoverability` and
  `classify` are gone (`rg`).
- Tests that the slot's tracker alone answers whether a full repaint is owed after a begun and
  uncommitted frame, a surface change and a raster reset; `force_full_next_frame` and
  `full_redraw` are gone.
- A wasm32 test: an out-of-memory scope answer for a settled epoch owes a full frame.

## Pros and cons of the options

### 1. Error scopes around the frame

- Good, because it is the WebGPU mechanism and wgpu keeps per-thread stacks for it.
- Bad, because native `pop` boxes its ready future (`wgpu/src/backend/wgpu_core.rs:1699-1701`):
  three allocations per frame against ADR-0328, plus a scope-stack lock per push and pop.
- Bad, because an unbalanced pop panics (`wgpu-core/src/error.rs:373-420`) and the frame path has
  several exits.

### 2. Error window, scopes on wasm32

- Good, because a clean native frame allocates nothing and the guard closes on every exit.
- Bad, because two mechanisms exist, one per target family, behind one type.

### 3. Log, validate in debug

- Good, because nothing changes.
- Bad, because an out-of-memory frame is reported shown and is never retried with the memory
  freed.

### 4. Every error fatal

- Good, because nothing runs after a GPU error.
- Bad, because an out-of-memory frame that a released cache would fix ends the application.

## More information

- Bevy v0.20.1 keeps the first uncaptured error and applies a policy per frame (`Ignore`,
  `StopRendering`, `Recover`; `crates/bevy_render/src/error_handler.rs:17-86,125-195`); its one
  scope wraps shader creation (`render_resource/pipeline_cache.rs:152-175`).
- Vello v0.12.1 scopes only shader reloads (`vello/src/lib.rs:611`); egui-wgpu 0.38.1 maps the
  acquire result and installs no handler (`crates/egui-wgpu/src/winit.rs:906-940`); iced 0.14.0
  panics on an out-of-memory acquire (`winit/src/lib.rs:992-995`).
- Flutter 3.50.1's Impeller logs a failed Vulkan image allocation and a failed present and reports
  no frame result (`impeller/renderer/backend/vulkan/allocator_vk.cc:392`,
  `swapchain/khr/khr_swapchain_impl_vk.cc:512-530`).
- wgpu issues the window has to live with: 7460 (out-of-memory detection), 9745 (Vulkan does not
  fall back to host memory), 11102 (a panic when `begin_encoding` runs out of memory).
