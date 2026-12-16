# ADR-0459: flui-engine measures a frame through one timestamp ring, one phase record, and overlays drawn after composition

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0388](ADR-0388-a-slot-frames-gpu-time-is-read-from-two-timestamp-passes.md)
  (the frame's GPU time; on acceptance this record supersedes its item 9 and the pass breakdown
  its option 2 rejected, and the change that accepts it rewrites both), [ADR-0242](ADR-0242-typed-inspect-and-tracing-conventions.md)
  (span names and targets), [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md)
  (no allocation on an idle frame), [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (the rows the new types live on)
- **Sources:** `gfx-rs/wgpu` issues 6406, 9414, 11237, 11220; `Wumpf/wgpu-profiler@bab3414f0b71`
  and its issues 64, 84, 107, 111; `bevyengine/bevy@v0.20.1`; `tracy-client` 0.19.1;
  `flutter/flutter@3.50.1`; the WebGPU specification's timestamp section; cited inline

## Context and problem statement

What the engine reports about its own frames, at `fd28cad865`:

| Fact | Evidence |
|---|---|
| Two timestamp mechanisms, each with its own query set, ring, resolve and `map_async`: `FrameGpuTimer` brackets a slot's frame (ADR-0388), `GpuPassProfiler` times each frame-graph pass | `device/timer.rs`, `device/pass_profiler.rs` |
| ADR-0388 item 9 removed `PassTiming` and rejected a per-pass breakdown for want of a reader; the render-graph change brought both back (`device::PassTiming`, `HeadlessRenderer::set_pass_profiling`, `take_pass_timings`) and no code outside the engine calls them | `device.rs:20`, `headless.rs:265-279`; `git log` of `pass_profiler.rs` |
| Both resolve their queries in the frame's own encoder. On Metal that resolve gives `end = 0` on the first frame and `end < begin` in 238 of 240 frames, and a resolve in a later submission agrees with Instruments in 236 of 240 (wgpu 11237); on Vulkan a resolve issued too soon reads 0 (wgpu 6406) | `timer.rs:193`, `pass_profiler.rs:391` |
| The raster's CPU time is one number for the whole render: walk, recording, lowering, replay, blit and submit are not told apart | `executor.rs:1526-1528`, `RasterCounters::raster_cpu_us` |
| The engine emits two trace-level spans and 16 events; no span marks a frame or its steps, so a profiler attached to the process shows no engine structure | `painter.rs:623,637`; `target: "flui.gpu"` |
| No overlay shows repaints, damage or layer bounds; the only debug overlay in the workspace is the gesture inspector | `packages/flui-devtools/src/gesture_overlay.rs` |

The question: through what seams does the engine measure a frame, how does a profiler or a
person see it, and what does measuring cost when nobody looks?

## Decision drivers

- **Off costs nothing.** A frame nobody profiles allocates nothing, creates no query set and maps
  no buffer (ADR-0328; `disabled_profiler_allocates_no_queries_and_issues_zero_map_async_calls`).
- **One mechanism per kind of measurement** (ARCHITECTURE.md principle 2).
- **A published time is a time.** No zero, negative or reset-crossing duration reaches a reader.
- **What measures does not change what is measured:** an overlay does not perturb damage, the
  retained target or the counters of the frame it marks.
- **Every target the engine builds:** wasm32 and the no-op backend included.

## Considered options

1. Keep both timers and add Tracy and overlays beside them.
2. Adopt `wgpu-profiler` for every GPU scope, with its Tracy and Chrome-trace export.
3. One timestamp ring in `device`, resolved in a later submission, serving the frame bracket
   always and pass scopes on demand; a fixed phase record; `tracing` spans at the phase seams;
   a `tracy` feature for GPU zones; overlays drawn after composition.
4. As option 3, with overlays drawn into the scene as layers (Flutter's `PerformanceOverlayLayer`
   and repaint rainbow).

## Decision

Chosen option: 3.

### §1. One timestamp ring

`device::timestamps::GpuTimestamps` replaces `FrameGpuTimer` and `GpuPassProfiler`. One per slot,
created at the slot's first timed frame where the device has `TIMESTAMP_QUERY`:

- One query set holds a ring of frames; each frame has two slots for its bracket and, while pass
  scopes are armed, two per frame-graph pass up to a fixed count. A pass past that count is not
  timed, and the frame says how many were dropped.
- The frame's encoder writes timestamps only. Resolve, copy and map go into a separate encoder
  submitted after the frame's (Bevy's `tracy_gpu.rs` workaround for wgpu 6406; the later-submission
  resolve of wgpu 11237).
- A frame is read back at a later frame of its slot; nothing waits. A pair with `end <= begin`,
  or either value 0, is discarded, as the WebGPU specification allows for a counter reset.
- Pass scopes are armed by a reader (§3) and disarmed with it; arming allocates the ring's pass
  slots once, and disarming drops the records not yet taken.
- `PassTiming`, `HeadlessRenderer::set_pass_profiling` and `take_pass_timings` leave the public
  API: their only reader is §3's.

### §2. One phase record

`RasterCounters` gains `RasterPhases`, a fixed set of microsecond durations: `plan`, `record`
(walk and recording), `lower` (the frame graph), `replay`, `blit`, `submit`, `present`. Each is
measured at its seam (`FrameProtocol::run` and its `FrameSteps`, `FramePainter`'s lowering and
replay, the slot's present) with one `Instant` read per boundary, and summed like the other
counters. `raster_cpu_us` stays the whole render, so the phases can be checked against it.

At the same seams the engine opens a `tracing` span per phase (`flui.raster` target, `debug`
level, names fixed by ADR-0242's conventions) and one per frame carrying the slot and epoch.
A filtered span costs its callsite's interest check.

### §3. Tracy behind a feature

`flui-engine`'s `tracy` feature depends on `tracy-client` with `default-features = false` and
`enable` and `ondemand` set. With it the engine:

- creates one Tracy GPU context per device where the backend has a Tracy context type (Vulkan,
  Direct3D 12, OpenGL), calibrated once from a timestamp written in its own encoder, and none on
  Metal, WebGPU or the no-op backend (Tracy has no type for them; Bevy skips Metal for
  `wgpu-profiler` issue 107);
- arms §1's pass scopes while a viewer is connected and sends each frame's bracket and passes as
  GPU zones;
- marks each presented frame.

CPU zones come from §2's spans through `flui-log`'s Tracy layer, which an application installs.
wgpu's own `profiling` scopes reach Tracy when the application enables `profiling`'s
`profile-with-tracy`; the engine sets no `profiling` feature. Without `tracy` no Tracy code is
compiled.

### §4. Overlays drawn after composition

`DebugOverlays`, a set of flags a slot is configured with, names three overlays:

- **Damage:** the frame's damage rectangles, outlined.
- **Repaint:** each region whose recording was made this frame (a recording-cache miss), tinted
  with a colour that rotates per frame.
- **Layer bounds:** the bounds of each offscreen layer the walk composited.

The engine draws them in one pass after the frame's composition, into the image it presents or
reads back, never into the retained target, and outside every phase and counter of §2. The
rectangles an overlay drew join the damage of the slot's next present, so a partial present never
leaves an outline behind. A slot with no flags opens no pass and reads no flag past one branch.

### Consequences

- Good, because one ring, one resolve path and one readback serve every GPU time, and a frame
  the platform cannot time is dropped instead of published wrong.
- Good, because a frame's CPU cost splits by phase in the frame record, in `tracing` and in Tracy
  from the same seams.
- Good, because overlays leave the frame they mark unchanged: damage, retained content and
  counters are those of the frame without them.
- Bad, because the engine keeps its own timestamp code instead of a shared crate, and follows
  wgpu's timestamp defects itself.
- Bad, because Tracy shows no GPU zones on Metal or WebGPU.
- Bad, because the extra submission for the resolve is one more `Queue::submit` per timed frame.
- Neutral, because an overlay costs one pass when on and is not part of the measured frame.

### Confirmation

- `a_slot_frame_is_timed_on_the_gpu_under_its_epoch` and
  `frames_that_never_submit_give_their_entries_back` hold on the new ring; a new test feeds the
  readback `end <= begin` and 0 and holds that no time is published.
- `warm_frame_allocations` and the off-path test hold 0 allocations, 0 query sets and 0
  `map_async` calls with pass scopes disarmed, and 0 allocations per frame with them armed after
  the first.
- A test of the phase record holds that each phase is set on a drawn frame and that their sum is
  at most `raster_cpu_us`.
- The `size` job holds the release build unchanged without `tracy`.
- A golden per overlay, and a test that a partial frame after an overlaid one presents the
  overlay's rectangles; `GpuWork::render_passes` is unchanged with no flag set.

## Pros and cons of the options

### 1. Two timers plus additions

- Good, because nothing moves.
- Bad, because two rings, two resolves and two readbacks keep the same-encoder resolve defect
  twice, and a Tracy emitter would read from both.

### 2. `wgpu-profiler`

- Good, because it nests scopes and exports to Tracy, puffin and Chrome traces.
- Bad, because 0.28 builds against wgpu 30 and has no release for wgpu 31 (its issue 111).
- Bad, because it allocates per frame (`HashMap` and `Vec` of results, `src/profiler.rs:742-810`)
  where ADR-0328 asks for none, and its result reaches no frame record.
- Bad, because its open defects are those §1 works around: a macOS hang on Tracy calibration
  (107), a zero initial timestamp on Vulkan (84), negative durations on Apple (64).

### 3. One ring, phases, Tracy feature, overlays after composition

- Good, because every measurement has one seam and off costs nothing.
- Bad, because it is the most code the engine owns.

### 4. Overlays as scene layers

- Good, because an overlay is an ordinary layer and needs no engine pass.
- Bad, because the overlay becomes part of the frame it measures: Flutter's performance overlay
  draws inside the frame and its cost lands in the next raster time, and the repaint rainbow draws
  into the very layer it marks (`packages/flutter/lib/src/rendering/object.dart:400-407`,
  `engine/src/flutter/flow/layers/performance_overlay_layer.cc:127-152`).
- Bad, because a layer added for the overlay changes the damage and the retained scene.

## More information

- Bevy v0.20.1 keeps its own ring (`crates/bevy_render/src/diagnostic/internal.rs:24,219`,
  `MAX_TIMESTAMP_QUERIES = 256`), emits Tracy GPU zones from it
  (`crates/bevy_render/src/diagnostic/tracy_gpu.rs`), and returns no Tracy context on Metal,
  WebGPU and the no-op backend (`tracy_gpu.rs:16-27`).
- `tracy-client` 0.19.1: without `enable` every call compiles to nothing (`src/lib.rs:21-22`);
  `Client::new_gpu_context` (`src/gpu.rs:165`) takes one calibration timestamp, and its context
  types do not include Metal or WebGPU.
- wgpu 31.0.1 instruments wgpu-core with `profiling::scope!` (141 sites), which expand to nothing
  without a `profiling` backend feature.
- Other wgpu timestamp defects the ring has to survive: Metal 4 counters reading zeros (9414), a
  refused query set losing the device on Metal (11220).
