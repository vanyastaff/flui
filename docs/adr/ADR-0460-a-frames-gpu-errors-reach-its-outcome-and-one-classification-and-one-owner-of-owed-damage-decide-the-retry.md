# ADR-0460: A frame's GPU errors reach its outcome, and one classification and one owner of owed damage decide the retry

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-16
- **Revised:** 2026-12-25: §1 says that the texture of a failed frame goes to the next one. 2026-12-24: the
  Confirmation says what a fault leaves of the pipelines (ADR-0513, Failure paths).
- **Superseded-by:** [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  for the retained candidate and spare in §1 and §2 only: a fault leaves the single retained image
  invalid (ADR-0464 §2), and streak 1 drops that one image.
- **Related:** [ADR-0267](ADR-0267-a-lost-gpu-device-is-rebuilt-on-a-backoff-and-given-up.md)
  (a lost device is rebuilt: kept, and §2's last escalation uses it),
  [ADR-0334](ADR-0334-a-failed-frame-is-painted-again-after-the-dropped-frame-backoff.md) (a failed
  frame is painted again after the backoff: kept),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (the
  executor slot owes a full redraw: kept, §3 states the raster side's half),
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a failure names its layer), [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md)
  (no allocation on a warm frame), [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §2 (the `handle` kind), [ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md) (the
  runtime names no GPU type), [ADR-0459](ADR-0459-flui-engine-measures-a-frame-through-one-timestamp-ring-one-phase-record-and-overlays-drawn-after-composition.md)
  §4 (the slot's owed region).
- **Sources:** `gfx-rs/wgpu@v31.0.1`; `bevyengine/bevy@v0.20.1`; `linebender/vello@v0.12.1`;
  `emilk/egui@0.38.1`; `iced-rs/iced@0.14.0`; `flutter/flutter@3.50.1`; the WebGPU
  specification's error scopes; cited inline

## Context and problem statement

How a GPU error inside a frame reaches the frame's result, at `d6fd241781`:

| Fact | Evidence |
|---|---|
| No frame runs under an error scope; the device's uncaptured-error handler only logs. A buffer or texture the frame fails to allocate, a validation error in its encoding or an internal error in a pipeline it builds is logged, and the frame settles `FrameStatus::Presented` | `gpu_context/rebuild.rs:128-135`; `push_error_scope` appears only in `pipelines/store.rs:238` and a test |
| `FrameProtocol::run` submits, commits the retained candidate and withdraws its full-frame mark before anything could learn of such an error, so a texture wgpu returned invalid is kept as the slot's retained target or spare | `frame/protocol.rs:529-537` |
| An error the engine does return is classified twice: `Error::recoverability` (public, three classes) and `executor::draw::classify` (seven statuses). They disagree: `SurfaceValidation` is `Unrecoverable` in the first and `SurfaceStale`, which the runtime retries, in the second; `GpuUnavailable` and `GpuProgress` are `Fatal` and `DeviceLost`. `recoverability` has one production caller, `classify`'s fallback arm | `error.rs:508-560`, `executor/draw.rs:105-118` |
| A full repaint is owed on the scene side by `ExecutorSlot::full_redraw` until a frame is shown, and on the raster side twice: `FrameProtocol::force_full_next_frame` (armed when a frame begins, withdrawn when it commits) and the `DamageTracker`'s `full_repaint: bool`, which loses the `FullReason` | `executor.rs:167,1280,1463`, `frame/protocol.rs:460,537,600`, `frame/damage.rs:76` |
| A lent frame maps `Drawn` back to the `PresentOutcome` that `draw` mapped it from | `executor.rs:362-372`, `executor/draw.rs:72-81` |
| A contained panic settles `FrameStatus::Retry`, as a timeout does; `FrameOutcome::panicked` and the slot's held failure tell the owner which frame panicked, and the host forgets its base for it | `executor.rs:1302-1305`, `flui-app/src/app/runner/raster_host/frame_submit.rs:335-376` |
| A lost device is marked by the device-lost callback and rebuilt on a backoff (ADR-0267); wgpu never sends device loss to scopes or to the uncaptured handler | `gpu_context/rebuild.rs:137-152`; `wgpu-core/src/error.rs:100` |
| A failed frame reaches the runtime as `SubmitVerdict::Failed` or `Retry`, which carry nothing more, and `Failed` makes no `FrameFailureReport` | `flui-app/src/app/runner/raster_host/frame_submit.rs:536-566`, `flui-runtime/src/ui_runtime/settlement.rs:648,717` |

wgpu 31 routes an out-of-memory, validation or internal error of `create_buffer`,
`create_texture`, `Queue::write_buffer`, `Queue::submit` and `map_async` to the innermost error
scope of the calling thread whose filter matches, and otherwise to the uncaptured handler, which
it calls on that same thread right after it releases its own lock
(`wgpu-core/src/error.rs:150-178`; scopes are per thread since wgpu 28, PR 8685). A command buffer
finished on another thread keeps its error, and `Queue::submit` reports it again on the
submitting thread with its own type (`wgpu-core/src/command/mod.rs:1385-1447`,
`device/queue.rs:762-770,1694-1745,1934-1937`), so the encode worker's errors reach the frame's
thread. An allocation that runs out of memory returns an invalid object, and using it later raises
a validation error: the first error in time names the cause. Metal command-buffer execution errors
are not reported at all (wgpu 9545, 11326).

The question: how does a frame learn of the GPU errors its own work raised, and which one record
decides what the frame became and what the slot owes next?

## Decision drivers

- **A frame's status is true.** On native a frame whose work raised an error is never committed or
  presented, and its error names its kind and its message. On browser WebGPU, where the answer
  arrives after the frame, the frame is corrected.
- **Attribution.** An error raised by another thread's upload or by an earlier frame's late
  answer is not charged to this frame.
- **No cost on a clean native frame:** no allocation (ADR-0328), no wait.
- **One classification per error, one owner per piece of owed state.**
- **Recovery that terminates:** each escalation step is bounded, a device rebuild included,
  whether it fails (ADR-0267) or succeeds and the fault returns.
- **Every frame path:** window, offscreen, lent and headless.

## Considered options

1. Three error scopes (`OutOfMemory`, `Validation`, `Internal`) pushed around each frame's work
   and popped after it, on every target.
2. A per-device error window opened with the frame's submission scope: the uncaptured handler
   writes the first error raised on the frame's thread into it, and the frame reads it before it
   commits; on browser WebGPU, where the handler fires later, error scopes whose answers correct the
   frame; repeated faults escalate.
3. Keep logging, and validate in debug builds only (Vello, egui and iced keep no frame-level
   error record).
4. Treat every uncaptured error as fatal and stop rendering (Bevy's default `StopRendering` with
   `AppExit::error()`).
5. As option 2 without escalation: every errored frame retries on the backoff.

## Decision

Chosen option: 2, because it is the only one that settles a native frame's status before the
frame commits, at no cost to a clean frame, and its escalation ends in at most two device
rebuilds and then a failed frame on the ADR-0334 backoff.

### §1. The frame's error window

`device::FrameErrors` (row 1) belongs to a `DeviceDomain`. The domain's uncaptured handler, which
the domain installs when it is made on any device (context, headless or a caller's), is its only
writer. The handler is a `handle` in ADR-0323 §2's terms, called off the owner thread, so the
window is a `CrossThreadMutex` over the open window and the fault of the last frame that unwound,
locked twice per frame and once per error.

- A device has one handler, so it has one domain. wgpu drops the handler a later
  `on_uncaptured_error` replaces; the handler's `Drop` marks its record displaced, and from then on
  `begin_frame_scope` refuses every frame of the first domain with
  `Error::GpuErrorHandlerReplaced` (`Failed`), since its windows would read clean whatever the
  device refused. A second renderer on a device shares the first's domain
  (`SurfaceBlitter::beside`, a headless capture's limits through `DeviceDomain::sharing_errors`).
- `DeviceDomain::begin_frame_scope`, which every frame path calls (`FrameProtocol::run`, which
  every frame of a window or offscreen slot runs, and `FramePainter::begin_frame`), opens the
  window and records the current thread. The returned scope closes it on drop, an unwind included.
- The handler, on the thread with the window open, keeps the first error in time, with its kind
  (`GpuFault`: `OutOfMemory`, `Validation`, `Internal`) and wgpu's message. Later errors are
  counted, not kept. On any other thread, or with no window open, it logs as today. The message is
  the only allocation, made on the error path.
- The `flui-encode` worker records only command encoders from handles and plain values the frame
  thread prepared (`frame::encode_worker::SideRecording` and its implementations in `scene3d`):
  every buffer and texture a frame creates is created on the frame thread, under the window. An
  error in a worker's encoding resurfaces when the frame thread submits the command buffer.
- `FrameSubmissionScope::fault(&mut self) -> Option<CapturedFault>` closes the window and is
  read after the frame's last submit and before its commit. With a fault, the frame does not
  commit its retained candidate and drops it with its spare, gives its owed damage back (§3),
  leaves its acquired texture unpresented for the next frame (`HeldSurface`), and returns
  `Error::Gpu { fault: GpuFault, message: String }`.
- When the scope closes on an unwind with a fault captured, the window keeps the fault until the
  backend's `RasterBackend::take_unwound_fault` takes it; the fault decides the frame's status and
  the panic stays the slot's held failure. A fault already read whose frame's cleanup then panics
  (the painter's drop, the slot's textures let go) is kept the same way
  (`GpuContext::resume_refused`).
- A slot, a window's or an offscreen one, uploads its external textures and checks out its
  painter, built when none is kept with its glyph atlas and pipelines, before its frame protocol
  opens the frame's window; those steps run under a window of their own
  (`GpuContext::prepare_frame`), and a fault there fails the frame before it draws.
- Test calls `FrameErrors::arm(GpuFault)` (into the next frame's window as it opens) and
  `FrameErrors::inject(GpuFault)` (into an open window) record faults, so tests reach every row
  of §2; the kit's `RefusedCalls` reads the window's log instead of installing a second handler.

`FrameErrors::reach()` answers `Observed` or `Unobserved`: Metal answers `Unobserved` for
command-buffer execution until wgpu reports it (9545), so a frame without a fault there is not
claimed clean. WebGL2 (wgpu's GL backend on wasm32) validates in wgpu-core and calls the handler
inside the failing call, as on native, so it answers `Observed` and its frames run the native
window; browser WebGPU also answers `Observed` through the three error scopes below.

On browser WebGPU the handler fires from a browser event after the frame has settled, so each
frame's preparation and `FrameProtocol::run` push the three scopes (`Internal`, `Validation`,
`OutOfMemory`) in `device::error_scopes::ErrorScopes`, whose drop pops them innermost first on
every exit; a clean exit pops them into three futures driven into the slot's bounded
`ScopeAnswers` (at most `MAX_PENDING_SCOPE_EPOCHS` in-flight draws and ready events per slot),
keyed by draw and `FrameEpoch`, and closed when the slot detaches or its device is replaced. An
answer with a fault for a settled frame wakes the executor through the slot's `SlotFrameWaker`,
runs §2 (`RasterExecutor::service_scope_events`), marks full-surface damage debt on the slot, and
delivers a `LateFrameFault` that the host applies through `UiRuntime::correct_settled_frame`. A
fault-free draw retires as `ScopeEvent::CleanPresented` to reset the slot's fault streak. The
scopes allocate one future each per frame there.

### §2. One classification, one escalation

`executor::verdict::status_of(&Error) -> (FrameStatus, SurfaceLoss)` is the one match over
`Error`, with no wildcard arm; `Recoverability`, `Error::recoverability` and `classify` go. Each
variant keeps the status `classify` gives it today, the answer the host acts on.
`Error::Gpu { .. }` maps to `Retry`, and the slot's streak may raise it.

The slot owns a `FaultStreak`: the count of its draws in a row whose work the device refused.
Every draw counts (a frame, a tick, a lent scene). A presented draw and a rebuilt device restart
the run; a draw that presents nothing (not shown, no damage, hidden, refused for another cause)
neither breaks nor extends it. A draw with a fault, `n` its place in the run:

| `n` | The backend, before it returns | Status |
|---|---|---|
| 1 | resets the painter as a contained panic does (caches, atlas, retained target and spare dropped, `note_painter_reset`); an `OutOfMemory` fault also gives back what `Critical` pressure does (`RasterBackend::reclaim`) | `Retry` |
| 2 | the same | `Failed`, on the ADR-0334 backoff |
| 3 and on | marks the domain lost | `DeviceLost`, rebuilt and given up under ADR-0267 |

The reset is what ends a cycle of invalid objects: a texture or buffer wgpu returned invalid lives
only in what the painter holds, and the reset drops it.

A rebuild that succeeds resets ADR-0267's count, so a fault every frame raises (content the device
always refuses, an allocation it can never make) would rebuild the device for ever. The executor
therefore owns one `FaultRebuilds` for its device: the rebuilds faults asked for since the last
presented draw of any slot. Past `FAULT_REBUILDS` (2) such rebuilds, a draw that reaches `n` 3
settles `Failed` instead, on the backoff, with the device kept; the first such draw holds
`Error::GpuFaultPersists { fault, rebuilds }` for the host, which logs it once. Two, because the
first rebuild cures a device the faults left in a bad state, and a second that no presented draw
follows shows the cause is what the frames draw; each rebuild re-requests the device, warms the
pipelines again and repaints every window. A presented draw resets the count.

The fault reaches the application. The host's answer to the runtime carries
`Option<flui_foundation::GpuFault>` beside the `SubmitVerdict`, and the runtime reports it as
`FrameFailureKind::GpuFault { fault }` for every settlement that carries one; `GpuFault` lives in
`flui-foundation`, as `GpuFrameTime` does, so the runtime names no GPU type (ADR-0083). The report
counts its frame into `consecutive_failures` once: a frame its verdict already counted (`Failed`,
`DeviceLost`) carries the count as it stands, and a retried one is counted by the report.

A contained panic with no fault keeps its status: `Retry`, with `panicked` and the slot's held
failure as its record. The audit's finding that a panic and a timeout are one `Retry` holds only
for the status; the owner tells them apart through that record.

`Drawn::Shown` keeps the backend's `PresentOutcome`, so a lent frame returns it instead of mapping
it back. An offscreen slot and a headless capture return `Err(Error::Gpu { .. })`.

### §3. One owner per side of owed damage

- **Scene side:** `ExecutorSlot::full_redraw` stays the slot's debt until a frame is shown, as
  ADR-0304 has it: it covers frames that never reach the backend (stale, hidden, refused).
- **Raster side:** the slot's `DamageTracker` owns what its next frames must draw: rectangles and
  a full repaint as `Option<FullReason>`. Its `plan`
  is a read. A frame that begins takes what it will draw out of the tracker by move, as an
  `OwedDamage` value, and carries it to its end: the frame pays it once it is shown; a fault, a
  refusal, an unwind or a present that never happened drops it, and its `Drop` gives it back to
  the tracker as `Full` with the frame's reason (`Resync(RasterReset)` when the frame owed only
  rectangles).
  A mark made while the frame runs goes into the emptied tracker and is owed to the next frame
  untouched: ADR-0459 §4's overlay cover and ADR-0461 §4's eviction marks take this path, and
  ADR-0463 §3's unregistered-texture bounds and a fault answered late on browser WebGPU take it when
  they are built. `FrameProtocol::force_full_next_frame`,
  the in-flight mark and `DamageTracker::reset` go; one value, moved, replaces the three.
- The host's `RasterBase` is not a debt: it records what the screen shows, the base the next
  frame is diffed against.

### Consequences

- Good, because an error in a frame's work reaches the frame's status, its report and its
  recovery, and on native the frame never commits or presents.
- Good, because a clean native frame pays two uncontended locks and allocates nothing.
- Good, because one match classifies an error, one streak escalates, and every escalation is
  bounded.
- Bad, because the window depends on wgpu calling the handler on the failing thread; the
  injection test cannot hold that, so a test over a real wgpu refusal on the frame's thread does.
- Bad, because Metal command-buffer execution errors still reach no frame; `reach()` says so and a
  row of `platform-parity.toml` records it.
- Bad, because on browser WebGPU a failed frame may be shown until its correction is drawn, and a
  frame allocates three futures.
- Bad, because a fault every frame raises fails each frame on the backoff once two rebuilds did
  not end it, until a frame is presented; the host's log names it once.

### Confirmation

- **Debt:** a full repaint marked while a frame runs is owed to the next frame
  (`a_mark_made_while_a_frame_runs_is_owed_to_the_next_frame`); a begun frame that is not shown
  and a faulted damage-off frame give their debt back
  (`an_uncommitted_frame_gives_its_debt_back_in_full`,
  `a_faulted_damage_off_frame_gives_damage_off_back`); `force_full_next_frame` is gone.
- **Each row of §2:** the executor settles a run of refused frames `Retry`, `Failed`, then
  `DeviceLost` with the device marked lost and the painter reset at each, and the first fault on
  the rebuilt device is `Retry` (`a_gpu_fault_streak_retries_then_fails_then_loses_the_device`);
  over `FaultStreak` alone, `a_fault_streak_escalates_to_a_lost_device_while_rebuilds_remain`;
  every error that settles `DeviceLost` marks the device lost
  (`status_of_device_lost_variants_mark_the_domain_lost`). A draw that presents nothing neither
  breaks nor extends the run (`an_unshown_frame_neither_breaks_nor_extends_a_fault_run`), and a
  refused lent scene or tick counts in it (`a_lent_scene_the_device_refused_counts_in_the_slots_run`,
  the `GpuFault` row of `a_tick_that_cannot_draw_ends_the_ticks`).
- **Bound:** a fault every frame raises rebuilds the device twice, then fails its frames with
  `Error::GpuFaultPersists` held once, and a presented frame restores the escalation
  (`a_fault_every_frame_raises_fails_its_frames_after_two_rebuilds`).
- **The backend:** a faulted window frame is neither presented nor committed, its painter is let
  go and the next frame repaints in full (`a_faulted_window_frame_is_neither_presented_nor_committed`,
  `a_faulted_frame_drops_its_retained_candidate_and_spare`); a fault leaves the pipelines that were built
  (`a_fault_of_a_native_frame_leaves_the_built_pipelines`), but one the device refused goes with its frame
  (`a_presentation_pipeline_the_device_refused_does_not_outlive_its_frame`); an upload wgpu
  refuses fails its frame on the window and the offscreen path and its textures leave the device
  (`an_upload_the_device_refuses_fails_its_frame_on_each_path`,
  `an_upload_that_runs_out_of_memory_settles_as_out_of_memory`); a painter setup wgpu refuses
  fails the window frame (`a_painter_setup_the_device_refuses_fails_the_window_frame`).
- **Order:** an armed `OutOfMemory` followed by a `Validation` settles as `OutOfMemory`
  (`the_first_fault_of_a_frame_names_its_cause`); the handler keeps the first wgpu error by its
  kind and counts the rest (`the_handler_keeps_the_first_error_by_its_kind_and_counts_the_rest`).
- **One handler:** a second domain on a device displaces the first, whose frames are refused
  (`a_second_record_on_a_device_displaces_the_first`).
- **Unwind:** a fault captured before a panic in the frame settles by the fault, a run of such
  frames reaches `DeviceLost`, and the panic is the slot's held failure
  (`a_frame_that_panics_after_a_fault_settles_by_the_fault_and_holds_the_panic`,
  `a_frame_that_unwinds_after_a_fault_keeps_the_fault_for_its_owner`); a fault read before a
  panic in its cleanup is kept (`a_fault_read_before_a_panic_in_its_cleanup_is_kept`), an upload
  that panics after its refusal lets the textures go
  (`an_upload_that_panics_after_its_refusal_lets_the_textures_go`), and a panic of
  `take_unwound_fault` or `lose_device` is held after the draw's own
  (`a_panic_in_a_backend_call_after_the_draw_is_held_after_the_draws_own`,
  `a_panic_losing_the_device_after_a_refused_tick_is_held`).
- **Real wgpu:** a frame whose encoding wgpu refuses on the frame's thread (a copy out of bounds)
  settles with `Validation`; a texture refused on another thread during a frame is logged and the
  frame is presented (`a_refused_call_fails_the_frame_only_on_the_frames_thread`); a copy encoded
  on another thread fails the frame when it is submitted
  (`a_copy_encoded_on_another_thread_fails_the_frame_with_validation`).
- **Paths:** the window path above, an offscreen slot and a headless capture return
  `Err(Error::Gpu { .. })` (`a_headless_capture_returns_the_frames_gpu_fault`).
- **Cost:** a counting test opens and closes a frame's window on a warm device with 0
  allocations (`warm_rect_gradient_text_record_allocates_nothing`, through
  `testing::measure_frame_error_window`).
- **Report:** each verdict with a fault reports it, and the frame counts once into the streak
  (`each_verdict_with_a_gpu_fault_reports_it_with_the_frames_count`,
  `a_settlement_carrying_a_gpu_fault_delivers_gpu_fault`); the headless host's sink answers a
  frame refused by the GPU, which its pump raises (`an_unshown_frame_is_recovered_as_its_reason_says`).
- **Classification:** a table test over every `Error` variant asserts `status_of`
  (`status_of_answers_each_variants_status`); `Recoverability` and `classify` are gone (`rg`).
- **Browser WebGPU:** the three error scopes pop innermost first on drop and capture real wgpu
  errors (`error_scopes_pop_innermost_first_on_drop_and_capture_real_wgpu_errors`), the first fault
  wins and wakes once per epoch (`first_scope_fault_wins_and_wakes_once_per_epoch`), clean draws
  retire bounded without waking (`clean_epochs_retire_without_unbounded_growth_or_wakes`), stalled
  promises stay bounded and closed records ignore late answers
  (`stalled_promises_stay_bounded_and_closed_records_ignore_late_answers`), a forced-scope context
  resets retained state and damage on a late fault and drops pending scopes on detach
  (`deferred_error_scopes_deliver_late_fault_and_reset_retained_damage`), a late fault wakes the
  executor, runs §2 escalation, repaints in full and ignores stale answers after detach or rebuild
  (`a_late_error_scope_fault_wakes_escalates_and_repaints_in_full`,
  `a_late_error_scope_answer_for_a_detached_slot_is_dropped`,
  `a_late_fault_for_an_undrained_settlement_corrects_it_in_place`), the runtime corrects settled
  epochs once and rejects stale corrections
  (`a_late_gpu_fault_corrects_a_settled_frame_and_escalates_its_streak`), and the inline host
  delivers the late fault and repaints in full
  (`an_inline_late_gpu_fault_wakes_and_corrects_the_settled_frame`). `FaultReach::of` answers
  `Unobserved` for Metal and `Observed` for WebGL2 and browser WebGPU
  (`metal_leaves_a_frames_errors_unobserved_and_browser_webgpu_is_observed`).

## Pros and cons of the options

### 1. Error scopes around the frame

- Good, because it is the WebGPU mechanism and wgpu keeps per-thread stacks for it.
- Bad, because native `pop` boxes its ready future (`wgpu/src/backend/wgpu_core.rs:1699-1701`):
  three allocations per frame against ADR-0328, plus a scope-stack lock per push and pop.
- Bad, because an unbalanced pop panics (`wgpu-core/src/error.rs:373-420`), so every exit needs a
  guard.

### 2. Error window, scopes on wasm32, bounded escalation

- Good, because a clean native frame allocates nothing, the window closes with the submission
  scope on every exit, and the verdict precedes the commit.
- Bad, because two mechanisms exist, one per target family, behind one type.

### 3. Log, validate in debug

- Good, because nothing changes.
- Bad, because an out-of-memory frame is reported shown and its invalid objects are kept.

### 4. Every error fatal

- Good, because nothing runs after a GPU error.
- Bad, because an out-of-memory frame that a released cache would fix ends the application.

### 5. Retry without escalation

- Good, because it needs no streak.
- Bad, because a deterministic validation error, or an invalid object a holder keeps, fails every
  frame on the backoff for ever; Bevy's default handler notes that ignoring such an error will
  likely hit it again, and offers a device rebuild (`Recover`).

## More information

- Bevy v0.20.1 keeps the first uncaptured error, because later ones are downstream of it, and
  applies a policy per frame (`Ignore`, `StopRendering`, `Recover`;
  `crates/bevy_render/src/error_handler.rs:17-86,125-195`); its one scope wraps shader creation
  (`render_resource/pipeline_cache.rs:152-175`).
- Vello v0.12.1 scopes only shader reloads (`vello/src/lib.rs:611`); egui-wgpu 0.38.1 maps the
  acquire result and installs no handler (`crates/egui-wgpu/src/winit.rs:906-940`); iced 0.14.0
  panics on an out-of-memory acquire (`winit/src/lib.rs:992-995`).
- Flutter 3.50.1's Impeller logs a failed Vulkan image allocation and a failed present and reports
  no frame result (`impeller/renderer/backend/vulkan/allocator_vk.cc:392`,
  `swapchain/khr/khr_swapchain_impl_vk.cc:512-530`).
- wgpu issues the window has to live with: 7460 (out-of-memory detection), 9745 (Vulkan does not
  fall back to host memory), 11102 (a panic when `begin_encoding` runs out of memory).
