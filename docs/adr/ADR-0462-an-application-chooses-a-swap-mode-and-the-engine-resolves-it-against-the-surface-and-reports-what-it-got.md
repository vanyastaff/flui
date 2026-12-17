# ADR-0462: An application chooses a swap mode, and the engine resolves it against the surface and reports what it got

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  decision 5 ("`Mailbox` enters with a pacer that does not rely on the present call blocking,
  under its own ADR": this is that record) and decision 6 (a frame request carries presentation
  feedback: the grant travels in it), [ADR-0356](ADR-0356-a-surface-its-compositor-paces-presents-without-waiting-on-the-compositor.md)
  (on acceptance this record supersedes only its rule that a surface the display paces presents
  in `Fifo`; its rule for a surface its compositor paces is kept whole),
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
| On X11 and Win32 the blocking `Fifo` present is the only pacer of production; on AppKit the cadence comes from the display pass, and an uncapped mode was observed to spin the wake-driven loop near 30 000 frames a second | `surface/slot.rs:777-792` |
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
| Metal | `displaySyncEnabled = true` | not offered | not offered | `displaySyncEnabled = false`, where the OS has display sync | `maximumDrawableCount = latency + 1` |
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

`SwapMode`, `PresentedMode` and `PresentGrant` live in `flui_foundation::present`, below the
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
does not tear. A display-paced surface without a refresh period (§2) treats `Mailbox` and
`Immediate` as not offered.

The setting is `AppConfig::swap_mode`, for every window as `frame_latency` is, and travels the
same seams: `SlotConfig::swap_mode`, `raster_host/slot_lifecycle.rs`, the web runner's copy, and
`RasterBackend::set_swap_mode(slot, mode)` for a change at run time, which reconfigures a
configured surface only when the resolved mode changes. The stand-in renderer and scripted
backends hold the mode and present nothing.

A configuration or a present that fails under a granted `Mailbox`, `Immediate` or `FifoRelaxed`
(Direct3D 12 offers `Immediate` on adapters whose tearing support is false, above) reconfigures
the slot at the next mode of its row for the rest of the slot's life, and the next grant shows
the mode it fell to; the failure is not a frame fault (ADR-0460).

### §2. The pacer where the present does not block

A display-paced window whose granted mode is `Mailbox` or `Immediate` is paced by a refresh
deadline on its host: the host asks for the next frame no earlier than the previous request's
time plus the window's `refresh_period`, on the host's frame clock, and asks as before (the
platform's signal, the settlement wake) once the deadline has passed. Where the platform's own
signal paces (AppKit's display pass, `CADisplayLink`, the Choreographer), it stays the trigger
and the deadline is a floor under it. A variable-refresh display reports its highest rate, so
the deadline lets it run at that rate. `Fifo` and `FifoRelaxed` keep the present as their pacer,
as today. The host reads the granted mode from the settlement of the window's last frame (§3),
never from the requested one; before the first settlement it paces as `Fifo` does.

The deadline changes neither bound ADR-0353 and the host already keep: frames in flight stay at
`RasterPlacement::depth()` (`in_flight_limit`), and a frame that showed nothing still waits for
the fallback. Production in every mode runs at the display's rate at most; what a non-blocking
mode changes is how long a finished frame waits before the display shows it.

### §3. The report

A window's frame settlement carries `presented: Option<PresentGrant>`, `None` for a frame that
presented nothing or a backend without a surface (headless, stand-in).
`PresentGrant { requested: SwapMode, mode: PresentedMode, may_tear: bool }`, where
`PresentedMode` is `Fifo`, `FifoRelaxed`, `Mailbox` or `Immediate`. `may_tear` is true for
`Immediate` and `FifoRelaxed` on a display-paced surface and false on a compositor-paced one; it
says the swapchain allows tearing, not that the screen showed it, since a composited window's
compositor decides that.

The host paces from the grant (§2) and hands it on in the window's next
`FrameRequest::present_grant`, beside the platform's `presented` report (ADR-0347 decision 6),
where the application reads it. There is no copy beside it: each frame's settlement replaces the
last one's grant.

### §4. Variable refresh

No separate switch. On Direct3D 12 a full-screen swapchain that presents with
`DXGI_PRESENT_ALLOW_TEARING` lets a variable-refresh display follow the frame rate (Microsoft's
guidance; wgpu sets the flags for `Immediate`), which `Tearing` grants; where the operating
system extends it to windows it does so without an application setting. On Apple and Android
the platform chooses the rate from `FrameRateHint`, as today.

### Consequences

- Good, because a drawing tool, a game or a video player can show a finished frame sooner, and
  learns from each frame request when the surface refused.
- Good, because no mode makes configuration fail, a Wayland surface wait on its compositor, or a
  host spin.
- Bad, because a non-blocking mode on a display-paced host paces by a timer at the refresh
  period, whose phase drifts against the display's; `Newest` then shows some frames one refresh
  late, the cost the application chose against `Paced`.
- Neutral, because the default keeps every window as it presents today.

The change that builds this record rewrites the documents that teach "`Fifo` where the display
paces": the doc of `select_present_mode` (`surface/slot.rs:777-792`), `ARCHITECTURE.md`'s
"Pacing picks the present mode" (line 890), the entry of `docs/gaps.md` (line 505), the
present-mode row of `platform-parity.toml` (line 444), the docs of `FrameLatency` and
`AppConfig`, and ADR-0356's `Superseded-by` line once this record is accepted.

### Confirmation

- A table test of `resolve(mode, pacing, offered, refresh_period)` over every `SwapMode`, both
  pacings, each backend's offered set from the table above (`Fifo` alone, Metal's, Direct3D 12's
  with and without `Immediate`), and a missing refresh period.
- A slot test that a configuration failing under `Immediate` falls to `Mailbox`, then `Fifo`, and
  that the next grant names the mode it fell to.
- A test that `set_swap_mode` reconfigures only when the resolved mode changes, that a surface
  configured later takes the mode, and that the stand-in renderer settles with `presented: None`.
- A host test through `flui_testing::host::HeadlessHost` on a manual clock with a scripted grant
  of `Mailbox`: requests come no closer than the refresh period, frames in flight stay at the
  placement's depth, a frame that showed nothing waits for the fallback, and a grant of `Fifo`
  leaves requests as they are today.
- A scenario through `flui_testing::scenario::Tester` with `AppConfig::swap_mode(SwapMode::Tearing)`
  on a host offering `Fifo` alone: the next `FrameRequest::present_grant` names `Fifo` with
  `may_tear: false`.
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
