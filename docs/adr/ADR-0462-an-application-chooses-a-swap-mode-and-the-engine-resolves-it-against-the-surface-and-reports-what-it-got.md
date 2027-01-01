# ADR-0462: An application chooses a swap mode, and the engine resolves it against the surface and reports what it got

- **Status:** Implemented (2026-12-18)
- **Date:** 2026-12-16
- **Supersedes:** [ADR-0356](ADR-0356-a-surface-its-compositor-paces-presents-without-waiting-on-the-compositor.md)
  only its rule that a surface the display paces presents in `Fifo`: it presents in the mode the
  application's swap mode resolves to (§1). Its rule for a surface its compositor paces is kept
  whole.
- **Related:** [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  decision 5 ("`Mailbox` enters with a pacer that does not rely on the present call blocking,
  under its own ADR": this is that record) and decision 6 (a frame request carries presentation
  feedback: the grant travels in it),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md) (the frame error
  window: a refused mode is not a frame fault),
  [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md)
  (production is paced by the platform, and a frame that showed nothing waits for the fallback:
  kept; §2 here adds a pacer where the present no longer blocks),
  [ADR-0236](ADR-0236-display-snapshot-and-refresh-period.md) (`FrameRateHint` and the display's
  refresh period: kept, and read by §2)
- **Sources:** `gfx-rs/wgpu@v31.0.1`; `bevyengine/bevy@v0.20.1`; `flutter/flutter@3.50.1`;
  Microsoft's variable refresh rate guidance; cited inline

## Context and problem statement

What an application can ask of a window's presentation, at `b27c8453bf`:

| Fact | Evidence |
|---|---|
| The present mode follows from who paces the surface: `Fifo` where the display paces it, and where its compositor paces it (Wayland) `Mailbox`, else `Immediate`, else `Fifo` | `crates/flui-engine/src/surface/pacing.rs:64-81` (ADR-0356) |
| On X11 and Win32 the blocking `Fifo` present is the only pacer of production; on AppKit the cadence comes from the room in the window's layer (ADR-0514 §12), and an uncapped mode was observed to spin the wake-driven loop near 30 000 frames a second | `surface/slot.rs:777-792` |
| A host holds `RasterPlacement::depth()` frames of a display-paced window unsettled, and one of a compositor-paced window; this bound is not `FrameLatency` | `flui-app/src/app/runner/raster_host.rs:370-395` |
| The application chooses the swapchain's depth, `FrameLatency::Balanced` (2) or `Low` (1), for every window: `AppConfig::frame_latency` reaches each slot as `SlotConfig::frame_latency`, and the web runner copies it into its own state | `flui-app/src/app/config.rs:123,496`, `raster_host/slot_lifecycle.rs:97`, `runner/web.rs:187,258,464,509`, `executor/command.rs:168` |
| The application asks for a preferred refresh through `FrameRateHint`; Android and Apple pass it on, and `flui build` writes `CADisableMinimumFrameDurationOnPhone` for iPhone | `flui-platform/src/display.rs:902-912`, `flui-native/src/display/android.rs:190`, `flui-cli/src/build/ios_package.rs:500-544` |
| Each window's display description carries its refresh period, `None` where the platform reports none | `flui-platform/src/display.rs:536` |
| A frame request carries the platform's report of an earlier frame shown | `flui-platform/src/window/frame_request.rs:45` |

What wgpu 31 does with each mode (read from the code):

| Backend | `Fifo` | `FifoRelaxed` | `Mailbox` | `Immediate` | Depth |
|---|---|---|---|---|---|
| Direct3D 12 | sync interval 1 | not offered | interval 0, no tearing flag | interval 0 with `DXGI_PRESENT_ALLOW_TEARING`; offered whenever the feature query returns `Ok`, without reading its answer | `SetMaximumFrameLatency` |
| Vulkan | the native mode, one to one, each where the driver offers it | | | | `latency + 1` images |
| Metal | `displaySyncEnabled = true` | not offered | not offered | `displaySyncEnabled = false`, where the OS has display sync | `maximumDrawableCount = latency + 1`; always 3 in a window's own layer on macOS, whose host counts the presents (ADR-0514 §12) |
| OpenGL | the only mode on Linux; `Immediate` too on Windows through `wglSwapIntervalEXT(0)` | | | | ignored |
| WebGPU | the only mode; configuring another panics | | | | |

Sources: `wgpu-hal/src/auxil/dxgi/swapchain.rs:37-45,87-93,148-151`, `wgpu-hal/src/dx12/mod.rs:1135-1161,1326`,
`wgpu-hal/src/vulkan/conv.rs:563-566`, `vulkan/swapchain/native.rs:185,228`,
`wgpu-hal/src/metal/surface.rs:269-270,345`, `metal/adapter.rs:561-578`,
`wgpu-hal/src/gles/adapter.rs:1416-1423`, `gles/wgl.rs:910-919`,
`wgpu/src/backend/webgpu.rs:4525,4576-4578`. wgpu exposes no frame-rate request.

The question: what may an application ask of how a window presents, what paces production when
the present no longer blocks, and how does the application learn what it got?

## Decision drivers

- **An intent, not a backend mode.** The application states what it wants and gets the closest
  mode the surface offers, never a failure at configuration.
- **Production is always paced** (ADR-0353): no mode lets the wake-driven loop run at the speed
  of the CPU or GPU, on any host.
- **One owner per fact:** the target says who paces (`FramePacing`), the slot resolves and owns
  the granted mode, each frame's settlement carries it to the host.
- **The report is true:** what the application reads is what a frame was presented with.
- **One setting per concern:** depth is `FrameLatency`, rate is `FrameRateHint`, mode is this.

## Considered options

1. Keep `FrameLatency` and `FrameRateHint` only.
2. Expose wgpu's `PresentMode`, as Bevy does per window (`bevy_window/src/window.rs:1195-1288`:
   six variants; `Immediate` and `Mailbox` panic where unsupported).
3. A `SwapMode` intent resolved by the slot, a refresh-deadline pacer where the granted present
   does not block, and the grant carried by each frame's settlement into the next frame request.
4. Option 3 with unpaced production for a mode that does not block, as a benchmark setting.
5. Choose the mode from the content (an animation non-blocking, a static window paced).

## Decision

Chosen option: 3, because it gives the application the choice the platforms differ on without
their names, keeps every host paced, and reports what each frame got.

### §1. `SwapMode` and its resolution

`SwapMode`, `PresentedMode` and `PresentGrant` are at the root of `flui_foundation`, below the
platform crate whose `FrameRequest` carries the grant; `flui-engine` and `flui-app` re-export
them. The slot resolves the mode from the target's `FramePacing` and the surface's offered modes:

| `SwapMode` | Surface the display paces | Surface its compositor paces |
|---|---|---|
| `Paced` (default) | `Fifo` | ADR-0356: `Mailbox`, else `Immediate`, else `Fifo` |
| `Adaptive`: waits for the refresh when on time, shows a late frame at once | `FifoRelaxed`, else `Fifo` | as `Paced` |
| `Newest`: the newest finished frame is shown at the refresh, no tearing | `Mailbox`, else `Fifo` | as `Paced` |
| `Tearing`: presents at once, may tear | `Immediate`, else `Mailbox`, else `Fifo` | as `Paced` |

A compositor-paced surface takes ADR-0356's order in every mode: its compositor decides when a
buffer is shown, and without `wp_tearing_control_v1`, which wgpu does not set, its `Immediate`
does not tear. A display-paced surface whose display reports no refresh period is paced by the
60 Hz period every host already falls back to (§2), so it is offered every mode.

The resolution is `surface::pacing::SwapChoice`, which the slot owns: the request and the modes
the slot's surfaces refused. Each row of the table is a list ending in `Fifo`, and the slot
configures the first mode of its row the surface offers and has not refused. The setting is
`AppConfig::swap_mode`, for every window as `frame_latency` is, and travels the same seams:
`SlotConfig::swap_mode` at attach, built by `raster_host/slot_lifecycle.rs` from a
`SurfaceRequest` that the web runner keeps whole until its device arrives, and
`SlotChange::SwapMode` through `RasterBackend::set_swap_mode(slot, mode)` for a change at run time.
That call stores the request whatever it resolves to, and configures a configured surface again
only when the resolved mode changes. The slot commits a configuration and its choice only once
the surface took them, so a configure that unwinds leaves the slot naming what the surface holds.
The stand-in renderer ignores the call and the scripted backend records it.

A configuration the surface refuses for its present mode (Direct3D 12 offers `Immediate` on
adapters whose tearing support is false, above) drops that mode for the rest of the slot's life:
the slot configures the next mode of its row. A resize, a latency change, a release and restore and
a rebuilt device keep the dropped modes, so a refused mode never returns. wgpu hands a refused
configure to the device's error sink; the slot makes a configure in a mode other than `Fifo` inside
a validation error scope, so the refusal is the scope's and never reaches the frame error window or
the uncaptured handler: it is no frame fault and starts no streak of faulted frames (ADR-0460). The
refusal is an error that names the present mode (wgpu 31's `UnsupportedPresentMode`, `Requested
present mode {requested:?} is not in the list of supported present modes`). Any other error the scope takes,
a lost, outdated or otherwise invalid surface among them, is not the mode's: the mode stays and the
slot configures once more outside the scope, so the failure takes the path a `Fifo` configure's
takes and the loss path recovers the surface in the same mode. A present names no mode and is never
scoped: its failure is the frame's, as under `Fifo`. A `Fifo` configure is the end of every row and
is not scoped. In a browser the scope's answer comes from an event the owner cannot wait for; a
browser's surface offers only `Fifo`, so no call there is scoped.

### §2. The pacer where the present does not block

A display-paced desktop window whose last frame presented in `Mailbox` or `Immediate` is paced by
a refresh deadline: after that present, while the window still wants a frame (its frame gate
stays open: a redraw asked, a frame scheduled or work pending), the host arms the deadline
ADR-0353's fallback arms after a frame that showed nothing, `FALLBACK_PERIOD_FRACTION` of the
window's frame interval after the present (`UiRuntime::frame_interval`: what the host told with
its last frame, else the display's period, else 60 Hz), and until it passes the window's own animation echo, its input work and a requested
frame wait, while new tree work and due work run at once, as after a frame that showed nothing. A
still window arms nothing, so no pump runs at a deadline it does not need. The deadline is armed
before the window's first-frame reveal runs platform code, so a reveal that panics leaves it
paced. The same rule holds for a frame a raster thread presented, from its settlement. `Fifo` and `FifoRelaxed` keep the present as their
pacer, as before. The host reads the mode from the settlement of the window's last presented
frame (§3), never from the request; before the first one it paces as `Fifo` does. A window its
compositor paces keeps the compositor's frame callback as its pacer in every mode.

Android's Choreographer and iOS's `CADisplayLink` ask for at most one frame a refresh and the
browser's `requestAnimationFrame` is the web's only cadence, so on those hosts the platform's
signal stays the only pacer and no deadline is armed.

The deadline changes neither bound ADR-0353 and the host already keep: frames in flight stay at
`RasterPlacement::depth()` (`in_flight_limit`), and a frame that showed nothing still waits for
the fallback. Production in every mode runs at the display's rate at most; what a non-blocking
mode changes is how long a finished frame waits before the display shows it.

### §3. The report

The executor's settlement of a window frame, `RasterOutcome`, carries
`grant: Option<PresentGrant>`, read from the backend (`RasterBackend::present_grant`) for a
frame that settled `Presented`; it is `None` for any other status, for a backend without a
surface (headless, stand-in), and for a read that panicked, which the slot holds as its failure. `PresentGrant { requested: SwapMode, mode: PresentedMode,
may_tear: bool }`, where `PresentedMode` is `Fifo`, `FifoRelaxed`, `Mailbox` or `Immediate`;
`requested` is the slot's request when the frame presented, which a `set_swap_mode` that resolves
to the held mode still changes. `may_tear` is true for `Immediate` and `FifoRelaxed` on a
display-paced surface and false on a compositor-paced one; it says the swapchain allows tearing,
not that the screen showed it, since a composited window's compositor decides that.

The raster host keeps the grant of the window's last presented frame, inline or from a raster
thread, and each presented settlement replaces it; a frame that showed nothing keeps it. The host
paces from it (§2) and hands it on in the window's next `FrameRequest::present_grant`, filled
where every native window's frame request reaches the owner (`dispatch_platform_frame`), beside
the platform's `presented` report (ADR-0347 decision 6). The UI runtime hands a request's grant
to the window's source (`UiRuntime::note_frame_request`), and the application reads it from the
window's handle: `WindowHandle::present_grant`, `None` until the window presented a frame and on
a host without a swapchain. A request recorded or scripted as `HostInput::Frame` carries none: no
swapchain stands behind it.

### §4. Variable refresh

No separate switch. On Direct3D 12 a full-screen swapchain that presents with
`DXGI_PRESENT_ALLOW_TEARING` lets a variable-refresh display follow the frame rate (Microsoft's
guidance; wgpu sets the flags for `Immediate`), which `Tearing` grants; where the operating
system extends it to windows it does so without an application setting. On Apple and Android
the platform chooses the rate from `FrameRateHint`, as today.

### Consequences

- Good, because a drawing tool, a game or a video player can show a finished frame sooner, and
  learns from its window's handle when the surface granted less.
- Good, because no mode makes configuration fail, a Wayland surface wait on its compositor, or a
  host spin.
- Bad, because a non-blocking mode on a display-paced host paces by a timer at the refresh
  period, whose phase drifts against the display's; `Newest` then shows some frames one refresh
  late, the cost the application chose against `Paced`.
- Neutral, because the default keeps every window as it presents today.

### Confirmation

- `surface::pacing`'s `a_swap_mode_resolves_against_the_pacing_and_the_offered_modes`: every
  `SwapMode` on both pacings over each backend's offer from the table above (`Fifo` alone, Metal's,
  Direct3D 12's with and without `Immediate`, Vulkan's, GL's `Auto` modes);
  `a_refused_mode_is_skipped_for_the_life_of_the_choice` (a mode is dropped once, `Fifo` never)
  and `a_grant_may_tear_only_where_the_display_paces`; flui-foundation's
  `only_the_queued_modes_wait_for_the_refresh`.
- `surface::configuration`'s `only_an_error_naming_the_present_mode_refuses_it`: the refusal is read from
  the error, and a lost or invalid surface refuses nothing.
- `gpu_context::swap_mode_tests`, on wgpu's no-op backend:
  `a_window_attached_through_the_context_resolves_its_swap_mode_against_its_pacing` (the attach
  carries the mode, a compositor-paced window configures `Mailbox`),
  `a_configure_failure_under_immediate_falls_back_and_does_not_advance_the_fault_streak` (the
  reconfigure of an outdated acquisition refused under `Immediate` falls to `Mailbox`, no refused
  configure reaches the device's handler, the frame settles `Presented`),
  `a_surface_lost_under_immediate_keeps_immediate_after_recovery` (a lost surface and the no-op
  device's own error keep `Immediate` and reach the handler),
  `a_fallen_mode_survives_resize_latency_change_release_and_rebuild`,
  `set_swap_mode_that_resolves_to_the_same_mode_still_updates_requested`,
  `set_swap_mode_configures_the_surface_when_the_mode_changes` and
  `a_swap_mode_change_whose_configure_unwinds_leaves_the_grant_true`.
- `window_slots::a_windows_colour_and_latency_reach_the_backend_once_a_turn`: a swap mode sent to
  the executor reaches `RasterBackend::set_swap_mode` once a turn, the latest one;
  `window_slots::a_settlement_carries_the_grant_of_a_presented_frame_alone`: only a presented
  frame carries a grant, and a grant read that panics is the slot's failure.
- flui-app's `app_swap_mode_reaches_the_desktop_slot_and_the_request_the_web_runner_keeps`,
  `a_presented_frames_grant_is_the_windows_and_decides_its_refresh_pacing` (the host keeps the
  grant from an inline and a threaded settlement, a frame that showed nothing keeps it, and only
  a display-paced window granted a present that does not wait is paced by the refresh),
  `a_desktop_windows_grant_reaches_the_application_through_its_handle` (the stamp in
  `dispatch_platform_frame` and the hand-off to the window's handle) and
  `a_present_that_did_not_wait_arms_the_refresh_deadline_only_for_a_wanted_frame` (a still window
  arms nothing, and a reveal that panics leaves the deadline armed). The web runner's attach awaits
  a WebGPU device and runs on wasm32 only; its two calls are the ones the first test makes.
- The headless host has no swapchain and grants no mode, so no `HeadlessHost` case or scenario
  reads a grant or counts the interval between frame requests under one; each device run below
  shows them ([gaps](../gaps.md#present-mode-and-tearing-control-has-run-on-no-device)).
- Device runs, each a row of `platform-parity.toml`: Windows on a tearing-capable adapter and on
  WARP (the fallback), X11 with `Mailbox`, macOS with `Immediate`, Android with `FifoRelaxed`
  where the driver offers it, each showing the frame interval at the refresh period.

## Pros and cons of the options

### 1. Depth and rate only

- Good, because nothing changes.
- Bad, because a latency-sensitive application waits a refresh for every frame it finishes
  early.

### 2. wgpu's `PresentMode`, per window

- Good, because it is the backend's own vocabulary, and Bevy sets it per window.
- Bad, because a mode the surface does not offer fails at configuration, the application has to
  know each backend's offer, and nothing paces a non-blocking mode on X11 or Win32. A per-window
  form is one step from the app-wide one, for `FrameLatency` and this together.

### 3. `SwapMode`, a refresh-deadline pacer, the grant in the frame request

- Good, because it states what the application wants, degrades predictably and stays paced.
- Bad, because the timer pacer is coarser than a display's own signal.

### 4. Unpaced production for benchmarks

- Good, because a benchmark measures throughput without the display.
- Bad, because it is the spin ADR-0353 removed, and a headless run already measures throughput
  without a display.

### 5. Mode from content

- Good, because the application sets nothing.
- Bad, because a heuristic changes the swapchain under the application, and each change
  reconfigures the surface.

## More information

- Flutter 3.50.1 presents in `Fifo` on Impeller's Vulkan path with no application setting
  (`impeller/renderer/backend/vulkan/swapchain/khr/khr_swapchain_impl_vk.cc:172`), and maps a
  maximum refresh to `preferredFrameRateRange` on iOS 15 and later
  (`shell/platform/darwin/ios/framework/Source/VSyncClient.swift:88-103`).
- wgpu issues on presentation it has to live with: 7417 (an `Auto` mode preferring `Mailbox`),
  9019 (`vkAcquireNextImageKHR` need not block under `Fifo`), 8109 (frame rate swings on macOS
  with vsync), 9937 (present time rose from wgpu 29 to 30).
