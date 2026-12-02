# ADR-0409: A Tracy capture is a feature of the composition root, fed by the events the frame already traces

- **Status:** Proposed (2026-12-02)
- **Date:** 2026-12-02
- **Related:** [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  §1 (a profile of the frame's spans is one of a scenario's instruments) and §4 (frame time is a
  trend),
  [ADR-0398](ADR-0398-the-release-build-mode-leaves-trace-and-debug-events-out.md) (the release
  build mode leaves the frame's TRACE events out; the `profiling` profile keeps them),
  [ADR-0388](ADR-0388-a-slot-frames-gpu-time-is-read-from-two-timestamp-passes.md) (the GPU time
  of a frame, a duration with no raw timestamps),
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) §2 (upstream types in a Stable
  crate's public API),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (process-global state)
- **Sources:** `tracy-client` 0.19.1 and `tracy-client-sys` 0.31.0 (Tracy protocol of the
  v0.15.0 viewer, per the crate's version table), `tracing-tracy` 0.12.0 (requires
  `tracy-client >=0.19.0, <0.20.0`), `profiling` 1.0.18 and `wgpu-profiler` 0.28.0 (both require
  `tracy-client ^0.18`), all read on crates.io on 2026-12-02

## Context and problem statement

FLUI's instrumentation is `tracing` and nothing else: framework crates emit spans and events,
and only a composition root (`flui-app`, `flui-cli`, the facade) depends on `flui-log`, which
builds and installs the subscriber. The frame already traces what a profiler needs:

| Fact | Evidence |
|------|----------|
| Every recorded frame is a `flui.frame` `frame_telemetry` TRACE event with `ui_runtime_id`, `presentation`, `frame_id`, `segment_us`, `build_us`, `layout_us`, `paint_us`, `composite_us`, `produce_to_present_us` and the dropped count | `crates/flui-runtime/src/ui_runtime/frame.rs`, `emit_frame_telemetry` |
| A frame's GPU time, when its timestamps land, is a `frame_gpu_time` event with `gpu_us` | the same file, `emit_frame_gpu_time` (ADR-0388) |
| The phases are spans on the `flui.frame`, `flui.tree`, `flui.input`, `flui.animation`, `flui.gpu` targets | `crates/flui-log/src/lib.rs`, the target table |
| A generated project has `[profile.profiling]`: `release` with `strip = "none"` and line tables, built without the release ceiling | `crates/flui-cli/src/templates/mod.rs` (ADR-0398 §2) |
| `flui-devtools` exports a capture as a Chrome/Perfetto trace after the fact | `export_chrome_trace` |
| `flui-log`'s crate documentation tells a tool to add `tracing_tracy::TracyLayer` to its own registry by hand | `crates/flui-log/src/lib.rs`, "Adding a profiler layer" |

What is missing is a live profiler an application author turns on with one switch: zones for
the spans, a frame mark per window, the phase times and the GPU time as plots, and optionally the
heap. Tracy is that profiler for native Rust (Bevy's `trace_tracy`, `wgpu-profiler`), and its
viewer is free and open source. Today an author who wants it writes the subscriber FLUI would
otherwise install, loses FLUI's sinks and filters, and gets no frame marks, since nothing turns
`frame_telemetry` into one.

How does an application build with Tracy, and which code talks to it?

## Decision drivers

- **No call site moves.** Framework crates depend on `tracing` alone (`flui-log`'s crate
  documentation); a profiler that needs its own macros in `flui-rendering` or `flui-view` is a
  second span system to keep in step with the first.
- **Built in, not integrated.** Profiling is part of the platform: an author turns on a feature
  or passes a flag, and does not assemble a subscriber or pick a crate version.
- **Free when off.** A build without the feature links none of it and its frame path is
  unchanged. The frame path stays synchronous: no lock on per-node state in `perform_layout` or
  `paint` (AGENTS.md, "Design stance").
- **Bounded.** A profiler client that queues every event until a viewer connects grows without
  bound in an app nobody is watching.
- **Local only.** A client that listens on every interface exposes the app's spans, field values
  and call stacks to the network.
- **One client.** Two `tracy-client` versions in one graph build two copies of Tracy's C++
  client, which export the same unmangled `___tracy_*` symbols and keep separate state.
  `tracing-tracy` 0.12 needs `tracy-client` 0.19, while `profiling` 1.0.18 and `wgpu-profiler`
  0.28 need 0.18.
- **The viewer matches the client.** The Tracy protocol changes between viewer releases; the
  client crate's version decides which viewer can read it.
- **The release build keeps its ceiling.** ADR-0398 leaves TRACE and DEBUG call sites out of
  `flui build --release`; a capture is taken from the `profiling` profile.

## Considered options

1. Keep the documentation: a tool adds `TracyLayer` to its own registry.
2. A `profile-tracy` feature of the composition root: `flui-log` adds `TracyLayer` and a FLUI
   layer that turns the frame's events into frame marks and plots.
3. The `profiling` crate's macros in the framework crates, with its `profile-with-tracy`
   backend.
4. `wgpu-profiler` for GPU zones beside option 2.
5. The Chrome/Perfetto export of `flui-devtools` as the only timeline.

## Decision

Chosen option: 2, because it gives a live capture with frame marks and phase plots behind one
feature, moves no call site, and keeps the single span system. Options 3 and 4 bring a second client
beside `tracing-tracy` 0.12 today, and option 5 stays as the capture a test or an
agent takes after the fact.

### §1. `profile-tracy` is a feature of `flui-log`, forwarded by the composition root

`flui-log` declares `tracy`, which turns on its optional dependencies `tracing-tracy` and
`tracy-client` on every target but `wasm32`, where the feature builds nothing. `flui-app`
forwards `profile-tracy = ["flui-log/tracy"]` and the facade forwards its own `profile-tracy` to
`flui-app`'s, each through a normal dependency, as ADR-0398 §1 does for the release ceiling. No
framework crate depends on either Tracy crate, and none turns the feature on.

`tracy-client` is built with `default-features = false` and the features `enable`,
`only-localhost` and `ondemand`:

- `only-localhost`: the client accepts a viewer on the loopback interface only. A device run
  reaches it through a forwarded port (`adb forward tcp:8086 tcp:8086`).
- `ondemand`: the client records only while a viewer or `tracy-capture` is connected, so an app
  nobody watches queues nothing. A capture of start-up starts `tracy-capture` first.
- `crash-handler`, `sampling`, `system-tracing`, `context-switch-tracing`, `code-transfer` and
  `broadcast` stay off: FLUI owns its panic and crash reporting, and sampling and system tracing
  need privileges a developer machine may not grant.

### §2. `flui-log`'s `setup` adds two layers, filtered by their own directives

With the feature on, the subscriber `flui_log::setup` installs gains, beside `PlatformLayer`:

- `tracing_tracy::TracyLayer`, which makes each span a zone;
- `flui_log::profile::FrameMarks`, a `tracing_subscriber::Layer` that reads the two `flui.frame`
  events: `frame_telemetry` emits a named frame mark for its window and plots `build_us`,
  `layout_us`, `paint_us`, `composite_us` and `produce_to_present_us` in milliseconds;
  `frame_gpu_time` plots `gpu_us` in milliseconds.

The two layers share one filter of their own, independent of `RUST_LOG`, which governs the
platform sink only: `FLUI_TRACY` when set, else `debug,flui.frame=trace`. A frame mark's name is
the window, keyed by `(ui_runtime_id, presentation)` and interned once through
`tracy_client::FrameName::new_leak`. `FrameMarks` owns the table, a `parking_lot::Mutex` around an
`FxHashMap` (events arrive from any thread, ADR-0408), and bounds it at 64 windows; later windows
share one name, `"other windows"`, so a session that opens and closes windows leaks a fixed
amount. The table lives in the layer, not in a `static` (ADR-0097); the Tracy client itself is
the library's own process-wide handle, started by the layer and alive while the subscriber is.

A framework crate never calls Tracy. A new frame fact reaches the capture by being a field of
`frame_telemetry`, and a new phase by being a span.

### §3. The `profiling` profile is the build a capture is taken from

The workspace manifest gains the `[profile.profiling]` a generated project has (`inherits =
"release"`, `strip = "none"`, `debug = "line-tables-only"`), so the framework's own examples build
it too. `flui run --tracy` builds with `--profile profiling` and adds
`<key>/profile-tracy` through `FrameworkDependency::mode_features`, the one function that decides
a build mode's features (ADR-0398 §2), and prints the Tracy viewer version the client speaks and
the address it listens on. `flui run --release --tracy` is refused: the release ceiling leaves out
the TRACE events the frame marks read.

### §4. The heap is a second feature, declared by the application

`profile-tracy-memory` (facade, `flui-app`, `flui-log`'s `tracy-memory`) adds
`flui::profile::TracedAllocator<A: GlobalAlloc>`, a FLUI newtype over
`tracy_client::ProfiledAllocator<A>` that reports each allocation and free to Tracy with no call
stack. The application declares it as its `#[global_allocator]`, wrapping `System` or its own
allocator, because a binary has one global allocator and a library that declares it conflicts
with the application's. The facade names no upstream type in its signature (ADR-0089 §2).

### §5. One client version, pinned with its viewer

The workspace pins `tracy-client` and `tracing-tracy` with `=` requirements, and `flui-log`'s
crate documentation and the CLI's printed line name the viewer release they speak, from one
constant in `flui-log`. The first pin is `tracy-client = "=0.19.1"` (Tracy v0.15.0) once the
dependency cooldown has passed. A bump of the pin is a change of that constant in the same pull
request.

GPU zones and wgpu's own spans wait. Tracy's GPU zones need raw timestamps and the timestamp
period, which ADR-0388's timer does not keep; `wgpu-profiler`, which has them, and `profiling`'s
`profile-with-tracy` both pin `tracy-client` 0.18. The GPU time is a plot until one of them moves
to 0.19 or ADR-0388's timer exposes its raw timestamps.

### §6. A nightly capture is an artifact, never a gate

The Linux leg of `nightly-platforms.yml` runs the frame-time scenario once more, built with
`profile-tracy` under the `profiling` profile, beside `tracy-capture`, and uploads the `.tracy`
file for 14 days. Nothing reads it but a person opening it in the viewer; ADR-0396 §4's trend
stays the only judgement of frame time.

### Consequences

- Good, because an author turns on one feature, or passes `--tracy`, and gets zones, one frame
  mark per window, the phase and GPU plots and FLUI's own sinks, with no subscriber to write.
- Good, because the framework's instrumentation stays `tracing`: every span a crate adds is a
  zone with no second macro.
- Good, because an unwatched app records nothing and a capture is not reachable from the network.
- Bad, because `tracy-client-sys` compiles Tracy's C++ client, which a build with the feature pays
  for once on each target; the feature is off by default.
- Bad, because a frame mark is emitted when the frame is recorded, after present, so a frame's
  span in the viewer ends at the record, not at the vblank.
- Bad, because GPU zones and wgpu's internal spans are missing until the client versions align.
- Neutral, because the hand-composed layer the crate documentation describes keeps working for a
  tool that installs its own subscriber.

### Confirmation

- `flui-log`'s unit tests of `FrameMarks` under the `tracy` feature: a `frame_telemetry` event
  emits one mark with its window's name and five plot values; the 65th window gets the shared
  name; an event of another target or name emits nothing. The layer's Tracy calls go through a
  private trait the test replaces.
- A test of `flui-log` that builds the subscriber `setup` installs with the feature and asserts
  that `RUST_LOG` does not change the Tracy filter.
- `flui-cli`'s tests of `FrameworkDependency::mode_features`: `--tracy` adds
  `<key>/profile-tracy` and `--profile profiling`; `--release --tracy` is a usage error.
- The feature-gated suites of `main`'s CI build `flui-log` with `tracy` and `tracy-memory` on
  Linux; `wasm-check` builds the facade with `profile-tracy` and links nothing of Tracy.
- `cargo tree -d -p flui --features profile-tracy` lists one `tracy-client`.

## Pros and cons of the options

### 1. Keep the documentation

- Good, because it adds no dependency and no code.
- Bad, because every author writes the subscriber FLUI would install, and loses its platform
  sinks, filters and redaction.
- Bad, because nothing emits frame marks or plots: the capture shows spans with no frames.

### 2. A `profile-tracy` feature of the composition root

- Good, because no call site moves and the feature is off by default.
- Good, because frame marks and plots come from events the frame already traces.
- Bad, because the C++ client compiles in a build with the feature.
- Bad, because GPU zones wait for raw timestamps or a client version both GPU crates accept.

### 3. The `profiling` crate's macros

- Good, because one macro set targets Tracy, puffin, Superluminal and Optick.
- Bad, because it is a second span system beside `tracing` in every framework crate.
- Bad, because its Tracy backend pins `tracy-client` 0.18, a second client beside
  `tracing-tracy` 0.12.

### 4. `wgpu-profiler` beside option 2

- Good, because it gives true GPU zones per pass, with calibrated timestamps.
- Bad, because 0.28 pins `tracy-client` 0.18, a second client beside `tracing-tracy` 0.12.
- Bad, because it inserts its own timestamp queries beside ADR-0388's, two timers on one encoder.

### 5. The Chrome/Perfetto export only

- Good, because it exists, runs on every target including the web, and needs no native code.
- Bad, because it is a capture read after the run, with no live view, no heap and no frame marks
  of its own.

## More information

- `tracy-client`'s version table maps `tracy-client` 0.19.1 and `tracy-client-sys` 0.31.0 to the
  Tracy v0.15.0 viewer, and 0.19.0 with 0.30.0 to v0.14.1; the crate recommends exact bounds for
  that reason.
- Revisit §5's GPU paragraph when `wgpu-profiler` or `profiling` accepts `tracy-client` 0.19, or
  when ADR-0388's timer keeps raw timestamps.
