# ADR-0459: flui-engine measures a frame through one timestamp ring, one phase record, and overlays drawn after composition

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-16
- **Revised:** 2026-12-30: an owner may ask for the time line of a slot's frames (§5), so the phase clock keeps when a
  step ran and the times of single passes are read in every build, not by the testing kit and Tracy alone
- **Supersedes:** [ADR-0388](ADR-0388-a-slot-frames-gpu-time-is-read-from-two-timestamp-passes.md)
  items 2 to 7 and 9 (its mechanism)
- **Superseded-by:** [ADR-0516](ADR-0516-a-frames-gpu-time-is-the-span-of-its-own-passes.md) for §1's layout, stamps and discard only: a frame's
  time is the span of its own passes
- **Related:** [ADR-0242](ADR-0242-typed-inspect-and-tracing-conventions.md) (span names and targets),
  [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md) (no
  allocation on an idle frame), [ADR-0395](ADR-0395-a-rebuild-is-shown-over-the-app-it-will-replace.md)
  (the build banner, a scene node like the statistics readout),
  [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (the rows the new types live on)
- **Sources:** `gfx-rs/wgpu` issues 6406, 9414, 11237, 11220; `Wumpf/wgpu-profiler@bab3414f0b71`
  and its issues 64, 84, 107, 111; `bevyengine/bevy@v0.20.1`; `tracy-client` 0.19.1;
  `flutter/flutter@3.50.1`; the WebGPU specification's timestamp section; cited inline

## Context and problem statement

What the engine reports about its own frames, at `fd28cad865`:

| Fact | Evidence |
|---|---|
| Two timestamp mechanisms, each with its own query set, ring, resolve and `map_async`: `FrameGpuTimer` brackets a slot's frame (ADR-0388), `GpuPassProfiler` times each frame-graph pass and lives in the context-wide `GpuResources` | `device/timer.rs`, `device/pass_profiler.rs`, `resources.rs:124,161` |
| ADR-0388 item 9 removed `PassTiming` and rejected a per-pass breakdown for want of a reader; the render-graph change brought both back (`device::PassTiming`, `HeadlessRenderer::set_pass_profiling`, `take_pass_timings`), and no code outside the engine calls them | `device.rs:20`, `headless.rs:265-279`; `git log` of `pass_profiler.rs` |
| Both resolve and copy their queries in the frame's own encoder. On Metal a resolve in the frame's encoder gives `end = 0` on the first frame and `end < begin` in 238 of 240 frames, and a resolve in a later command buffer agrees with Instruments in 236 of 240 (wgpu 11237); on Vulkan a resolve and copy in one encoder reads 0, and the copy in a second encoder reads the stamps (wgpu 6406) | `timer.rs:193-196`, `pass_profiler.rs:391-392` |
| The raster's CPU time is one number for the whole render: walk, recording, lowering, replay, blit, submit and present are not told apart | `executor.rs:1526-1528`, `RasterCounters::raster_cpu_us` |
| The engine has 137 `tracing` event sites (16 on `flui.gpu`) and two trace-level spans; no span marks a frame or its steps | `painter.rs:623,637` |
| The runtime draws two overlays as scene nodes, the frame-statistics readout (`UiRuntime::set_performance_overlay`, `AppConfig::performance_overlay`) and the build banner; nothing shows damage, re-recorded content or layer bounds | `crates/flui-runtime/src/performance_overlay.rs`, `build_overlay.rs` |

The question: through what seams does the engine measure a frame, how does a profiler or a
person see it, and what does measuring cost?

## Decision drivers

- **A fixed price.** The frame's GPU time is part of every frame record (ADR-0388), so a slot on a
  device with timestamps pays for its bracket; nothing else is paid without a reader, and a warm
  frame allocates nothing either way (ADR-0328).
- **One mechanism per kind of measurement** (ARCHITECTURE.md principle 2).
- **A published time is a time.** No zero, negative or reset-crossing duration reaches a reader,
  and a time is absent, never zero, when it was not measured.
- **What measures does not change what is measured:** an overlay does not perturb the damage, the
  retained target, the counters or the GPU time of the frame it marks.
- **Every target the engine builds:** wasm32 and the no-op backend included.

## Considered options

1. Keep both timers and add Tracy and overlays beside them.
2. Adopt `wgpu-profiler` for every GPU scope, with its Tracy and Chrome-trace export.
3. One timestamp ring per slot whose resolve and copy run in command buffers of their own inside
   the frame's submission; a per-frame phase clock; `tracing` spans at the phase seams; a `tracy`
   feature for GPU zones; overlays drawn after the GPU bracket closes.
4. As option 3, with the resolve in a later `Queue::submit` (wgpu 11237's measured fix).
5. As option 3, with overlays drawn into the scene as layers (Flutter's
   `PerformanceOverlayLayer` and repaint rainbow, the runtime's readout).

## Decision

Chosen option: 3.

### §1. One timestamp ring per slot

`device::timestamps::GpuTimestamps` (row 1) replaces `FrameGpuTimer` and `GpuPassProfiler`. A
window or offscreen slot creates one at its first frame where the device has `TIMESTAMP_QUERY`;
a headless capture slot creates one only while pass scopes are armed. The slot's ring lends the
frame's pass scopes to the shared painter for that frame alone (`PassScopeSeat`), and takes them
back before the frame's submission, so pass scopes of slot A never land in slot B's ring.

- **Layout, fixed at creation.** One query set of `RING × (2 + 2 × PASS_SCOPES)` queries
  (`RING = 3`, `PASS_SCOPES = 64`, 390 queries) with its resolve and readback buffers, about 3 KiB
  each. Arming pass scopes reallocates nothing. A pass past `PASS_SCOPES` is not timed, and a
  `flui.gpu` event says so once per slot.
- **One submission.** The frame's encoder writes timestamps only. The resolve goes into a second
  command buffer and the copy with its `map_buffer_on_submit` into a third, and all three go to
  `DeviceDomain::submit` together. The second command buffer starts after the frame's passes
  (wgpu 11237), and the copy is apart from the resolve (wgpu 6406). Option 4 waits for an
  on-device run (below).
- **One owner of an entry's state.** An entry is free, encoded or submitted. It becomes submitted
  only when that one submission is admitted; a refused submission, an error or an unwind between
  encode and submit returns it (ADR-0388 item 3's rule). Each entry records the arm generation it
  was encoded under; arming and disarming bump the generation, and a readback delivers pass
  scopes only from an entry of the current generation.
- **Discard.** A pair with `end <= begin`, or with either stamp 0, publishes nothing. On a host
  whose timestamps are quantized (browser WebGPU), a frame shorter than the quantum reads
  `end == begin` and is absent from the record, so the published times there lean long.
- **Readers of pass scopes:** §3, §5 and the `testing` kit's `arm_pass_scopes` and
  `take_pass_times` over a `HeadlessRenderer`, through which the engine's tests reach the armed
  path. `PassTiming`, `HeadlessRenderer::set_pass_profiling` and `take_pass_timings` left the
  public API. The arm is checked as each frame claims its entry, so a frame encoded before an
  arm or a disarm keeps the generation it was encoded under.

### §2. One phase clock per frame

`flui_foundation::RasterPhases` is a fixed record of `PhaseTime` values: `plan`, `record`
(walk and recording), `lower` (the frame graph), `replay`, `blit`, `overlay`, `submit`,
`present`. A `PhaseTime` is microseconds or `NotRun`, so a path that has no such step says so
instead of reporting 0.

`GpuContext::draw_slot` creates a `PhaseClock` (`device/phases.rs`, a list of `StepSpan`) for
each draw it makes, managed, lent or a capture, and writes it into the counters it delivers
(`RasterCounters::phases`) once the draw returns; the executor's `raster_cpu_us` brackets the
same call. The frame's code adds each step to it: the plan (the backdrop included), the content
step split into `record` and `lower` by their own spans and `replay` as the rest, the blit, the
submission with the ring's closing work, and the present with the surface's acquisition. The
clock belongs to the draw, not to `FramePainter`, so a lent frame's phases never carry into the
next report, and a re-present after a suboptimal present adds to the same draw's clock. An
offscreen slot's frame runs the same sequence with a direct plan it is handed, not one
`plan_frame` computes, and nothing to blit or present, so it reports `plan`, `blit` and
`present` as `NotRun`; `overlay` is `NotRun` while `DebugOverlays` is empty, and holds the
overlay step's CPU time otherwise.

At the same seams the engine opens `info`-level spans on `flui.raster`, one per phase and one per
draw carrying the slot and, for a managed frame, the epoch, so a release build (ADR-0398's
`release-max-level-info`) keeps them; a subscriber that does not enable `flui.raster` pays each
callsite's cached interest check. The phases reach every reader of `RasterCounters`: the
runtime's frame record and its `frame_telemetry` event (`raster_plan_us` to
`raster_present_us`, absent for a step not run), the devtools capture and its timeline, and
`flui_testing`'s `FrameReport`, whose perf baseline keys hold none of them.

### §3. Tracy behind a feature

`flui-engine`'s `tracy` feature depends on `tracy-client` with `default-features = false` and
`enable` only; whether the process streams on demand is the application's choice. Every use is
under `cfg(all(feature = "tracy", not(target_arch = "wasm32")))` (`device/tracy.rs`,
`SlotZones`), so the feature turned on for wasm32 compiles no client. With it:

- each slot's ring has its own Tracy GPU context, created at the first frame read back while a
  viewer is connected (`Client::is_connected`) and dropped with the ring, so a device rebuild
  starts a new context; a slot's frames are submitted and read back in order, so its context
  receives timestamps in increasing order, as `tracy-client` requires;
- GPU contexts exist only on Vulkan, Direct3D 12 and native OpenGL: Metal timestamps are the ones
  wgpu 9414 and 11237 report wrong, `wgpu-profiler` issue 107 hangs Tracy's calibration there, and
  `tracy-client` 0.19.1 has no Metal or WebGPU context type;
- a context is calibrated from the first timed frame's begin stamp against the last CPU instant before
  that frame's submission, without a blocking wait, and recalibrated the same way when a slot
  draws after more than 100 ms without a frame, since GPU clocks reset in low-power states
  (`GpuContext::sync_gpu_time`); the error is the idle queue's submit-to-start latency;
- spans are created at readback, only for pairs that pass §1's discard, and their two stamps
  uploaded at once, so no zone is left open and no discarded pair reaches Tracy; a frame whose own
  pair is discarded uploads none of its passes;
- pass scopes are armed while a viewer is connected, and each presented frame is marked;
- `tracy-client` refuses a 256th GPU context in a process (`TooManyContextsCreated`): the slot
  logs it once and sends no GPU zones.

CPU zones come from §2's spans through `tracing_tracy::TracyLayer`, which an application adds to
its subscriber as `flui-log` documents; `tracing-tracy` 0.12 depends on `tracy-client` 0.19, so
Cargo resolves one client. wgpu's own `profiling` scopes reach Tracy when the application
enables `profiling`'s `profile-with-tracy`.

### §4. Overlays drawn after the bracket closes

`DebugOverlays` (row 11, a slot's configuration) names three overlays, each for what it shows:

- **Damage:** the frame's damage rectangles, outlined.
- **Recorded:** each chunk recorded this frame instead of reused from the recording cache,
  tinted with a colour that rotates per frame.
- **Layer bounds:** the bounds of each offscreen layer the walk composited.

The painter collects the marks while it walks and replays (row 8); the blit (row 10) draws them in
one pass after the frame's closing timestamp, into the image it presents or reads back, never into
the retained target, in the colour encoding of that image (the blit's output transform). The pass
goes through `FrameEncoder::encode_isolated_untallied_pass`, so `GpuWork` and the GPU time exclude it, and its CPU time
is the `overlay` phase. A failure to draw an overlay is logged on `flui.gpu` and drops the overlay,
never the frame.

The rectangles an overlay drew are owed to the screen: they join the slot's owed region and stay
owed until a shown present covers them. Setting or clearing the flags goes through
`RasterBackend::set_debug_overlays` (no default body, so each backend answers; the stand-in answers
`Unsupported`) and owes the slot a frame, so a static window shows an overlay when it is turned on
and loses it when it is turned off. `AppConfig::debug_overlays` and the development agent's
command reach that method, as `performance_overlay` reaches the readout.

The statistics readout and the build banner stay scene nodes: they are application-facing UI with
text the runtime shapes, and their cost is part of the frame by design. The three overlays here
describe the frame itself, so they stay out of it.

### §5. The time line of a slot's frames, on request

The records above say how long. A profiler also draws when, so an owner may ask a slot for the time line of its frames
(`SlotChange::TimeLine`, `RasterBackend::time_frames`) and drain it (`RasterSender::drain_timings`) as `FrameTiming`:

- **`RasterSteps`**, with the settlement of a frame that was presented or owed nothing: the spans of the phase clock. A step has as many
  spans as times it ran: the present is the acquire before the recording and the present after the submission, and the
  replay is what the recording and the lowering leave of the content step. One begin beside each `PhaseTime` was
  rejected, since the acquire's begin with the sum of both would cover every step between them.
- **`GpuPassTimes`**, a frame or two later and only on a device that times: each pass's label, begin and end from the
  begin of the frame's earliest pass, and the last instant before the submission, which no pass can have begun before.
  The two clocks are not compared. A pass without a time (§1's discard) is absent, and `is_complete` says so. The debug
  overlays' pass and the passes of a second encoding, after a suboptimal present, are not stamped at all.

Both name the frame by its epoch, which is how a reader matches them; a frame drawn again at a tick of its tracks gives
a second set under the same one. The owner's inbox holds sixteen undrained and drops the oldest. What a slot keeps for
its owner lives in `SlotRecord::time_line`, which is `None` until the owner asks: such a slot writes the same stamps as
before and keeps no label, no span past the draw and no list, which `a_slot_that_asks_gets_the_time_line_of_its_frames`
and `a_warm_timed_frame_allocates_only_the_pass_times_it_was_asked_for` hold.

### Consequences

- Good, because one ring, one submission and one readback serve every GPU time, and a frame the
  platform cannot time is absent instead of published wrong.
- Good, because a frame's CPU cost splits by phase in the frame record, in `tracing` and in Tracy
  from one clock.
- Good, because an overlay leaves the frame it marks unchanged in damage, retained content,
  counters and GPU time, and no outline outlives the frames that owe its removal.
- Bad, because the engine keeps its own timestamp code and follows wgpu's timestamp defects
  itself.
- Bad, because Tracy shows no GPU zones on Metal or WebGPU, and its calibration carries the idle
  queue's latency.
- Bad, because each slot holds a 390-query set and its buffers whether or not pass scopes are
  armed.
- Neutral, because an overlay costs one pass when on.

### Confirmation

- **Ring.** `a_slot_frame_is_timed_on_the_gpu_under_its_epoch` and
  `frames_that_never_submit_give_their_entries_back` on the ring;
  `a_submission_the_domain_refuses_returns_its_entry`;
  `a_frames_resolve_and_copy_follow_its_work_in_buffers_of_their_own` (the frame's last command
  buffer, then the resolve's, then the copy's); `the_ticks_are_the_second_stamp_less_the_first`
  (the span and its discard are ADR-0516's);
  `a_readback_of_an_earlier_arm_delivers_no_pass_scopes`;
  `two_armed_slots_each_read_only_their_own_passes`;
  `a_renderer_armed_before_its_first_frame_times_that_frame`.
- **Time line.** `a_slot_that_asks_gets_the_time_line_of_its_frames` holds who gets one, its order and its bound;
  `a_content_step_splits_into_record_lower_and_replay` that no span lies over another.
- **Allocation.** `a_warm_timed_frame_allocates_only_the_pass_times_it_was_asked_for`
  (`tests/warm_frame_allocations.rs`) holds 0 allocations of the ring's own per frame read back
  disarmed, and 1 armed, the list handed over; the encoding and the mapping are wgpu's, which ADR-0388
  item 7 counted as a constant per frame. `a_device_without_timestamp_queries_builds_no_ring`
  holds that such a device creates no query set.
- **Phases.** `a_window_frame_reports_the_phases_it_ran` holds that a window frame sets every
  step it runs, leaves `overlay` `NotRun` and sums to at most its render call, and
  `a_lent_frames_phases_do_not_reach_the_next_report` that a lent frame before it adds nothing;
  at the executor,
  `executor_frames_carry_queue_wait_raster_time_and_their_phases` holds that an offscreen frame
  reports `plan`, `blit` and `present` as `NotRun` and sums to at most `raster_cpu_us`;
  `perf_baselines_ignore_phase_times` (`flui-testing`) holds that no baseline key reads them;
  `every_raster_counter_an_inline_sink_reports_reaches_the_produced_frame_and_the_trace`
  (`flui-devtools`) carries them through the telemetry event to the capture and the timeline.
- **Tracy.** CI's `clippy` builds `flui-engine` with `--features tracy` on Linux;
  `a_discarded_pair_creates_no_zone` holds that a discarded pair makes no zone. A run with a
  viewer on Vulkan and Direct3D 12 is owed in the `gpu-frame-time` row of
  `platform-parity.toml`.
- **Overlays.** `damage_overlay_golden_runs_on_a_scripted_window_slot`, `recorded_overlay` and
  `layer_bounds_overlay` (`tests/golden/main.rs`) hold a golden per overlay.
  `debug_overlays_leave_frame_damage_gpu_work_retained_target_and_pass_scopes_unchanged` holds
  that the frame's damage, `GpuWork`, `RetainedTarget` and pass scopes equal those of the same
  frame without overlays while `RasterPhases::overlay` moves from `NotRun` to `Micros`;
  `owed_overlay_rectangles_persist_across_not_shown_and_expand_past_region_max` holds that a
  partial or clearing frame after an overlay presents the overlay's rectangles, a `NotShown`
  frame keeps them owed, and more than `Region::MAX` rectangles expand to the full surface;
  `an_overlay_that_fails_to_draw_drops_the_overlay_not_the_frame`,
  `idle_overlay_toggle_runs_in_overlay_phase_without_tinting_uncached_chunks` and
  `overlay_draws_on_an_hdr_and_a_non_working_format_target` pin containment, idle inspection and
  colour encoding;
  `warm_debug_overlay_mark_collection_allocates_nothing` (`tests/warm_frame_allocations.rs`) holds
  0 heap allocations disarmed and on a warm armed walk;
  `setting_debug_overlays_on_an_idle_window_requests_a_frame` (`flui-app`) holds that changing or
  clearing the flags on an idle window requests and presents a frame.
- **Placement.** The ordering in one submission is option 3's bet; a run on Apple silicon and on
  the Vulkan driver of wgpu 6406 holds that no published time is discarded there, and is a row of
  `platform-parity.toml`. If it fails, the resolve moves to a later submit (option 4).

## Pros and cons of the options

### 1. Two timers plus additions

- Good, because nothing moves.
- Bad, because two rings, two resolves and two readbacks keep the same-encoder resolve twice, and
  a Tracy emitter would read from both.

### 2. `wgpu-profiler`

- Good, because it nests scopes and exports to Tracy, puffin and Chrome traces.
- Bad, because 0.28 builds against wgpu 30 and has no release for wgpu 31 (its issue 111).
- Bad, because it allocates per frame (`HashMap` and `Vec` of results, `src/profiler.rs:742-810`)
  where ADR-0328 asks for none, and its result reaches no frame record.
- Bad, because its open defects are those §1 and §3 work around: a macOS hang on Tracy calibration
  (107), a zero initial timestamp on Vulkan (84), negative durations on Apple (64).

### 3. One ring, one submission, phase clock, Tracy feature, overlays after the bracket

- Good, because every measurement has one seam and one owner, and an entry cannot be stranded
  between two submissions.
- Bad, because whether a later command buffer of the same submission is late enough on Metal is
  not measured; 11237 measured a later submit.

### 4. Resolve in a later submit

- Good, because it is the placement 11237 measured.
- Bad, because the frame and its resolve land in two submissions, so a refusal or unwind between
  them strands an entry unless a second owner tracks the pair, and each timed frame pays one more
  `Queue::submit`.

### 5. Overlays as scene layers

- Good, because an overlay is an ordinary layer and needs no engine pass.
- Bad, because the overlay becomes part of the frame it measures: Flutter's performance overlay
  draws inside the frame and its cost lands in the next raster time, and the repaint rainbow draws
  into the very layer it marks (`packages/flutter/lib/src/rendering/object.dart:400-407`,
  `engine/src/flutter/flow/layers/performance_overlay_layer.cc:127-152`).
- Bad, because a layer added for a damage overlay changes the damage it shows.

## More information

- Bevy v0.20.1 keeps its own ring (`crates/bevy_render/src/diagnostic/internal.rs:24,219`),
  emits Tracy GPU zones from it (`crates/bevy_render/src/diagnostic/tracy_gpu.rs`), splits the
  calibration's copy from its timestamp encoder for wgpu 6406, and returns no Tracy context on
  Metal, WebGPU and the no-op backend (`tracy_gpu.rs:16-27`).
- `tracy-client` 0.19.1: without `enable` every call compiles to nothing (`src/lib.rs:21-22`);
  `Client::new_gpu_context` (`src/gpu.rs:165`) takes a calibration timestamp, timestamps are
  uploaded in increasing order per context, `GpuContext::sync_gpu_time` recalibrates, and a
  process gets at most 255 contexts.
- wgpu 31.0.1 instruments wgpu-core with `profiling::scope!` (141 sites), which expand to nothing
  without a `profiling` backend feature.
- Other wgpu timestamp defects the ring has to survive: Metal 4 counters reading zeros (9414), a
  refused query set losing the device on Metal (11220).
