# ADR-0462: An application chooses a swap mode, and the engine resolves it against the surface and reports what it got

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0356](ADR-0356-a-surface-its-compositor-paces-presents-without-waiting-on-the-compositor.md)
  (a compositor-paced surface never waits on the compositor: kept, and it bounds every mode
  here), [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  and `FrameLatency` (the swapchain's depth: kept),
  [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md)
  (production is paced by the platform: kept),
  [ADR-0236](ADR-0236-display-snapshot-and-refresh-period.md) (`FrameRateHint`, the preferred
  rate: kept, and the one rate request an application makes)
- **Sources:** `gfx-rs/wgpu@v31.0.1`; `bevyengine/bevy@v0.20.1`; `flutter/flutter@3.50.1`;
  Microsoft's variable refresh rate guidance; cited inline

## Context and problem statement

What an application can ask of a window's presentation, at `b27c8453bf`:

| Fact | Evidence |
|---|---|
| The present mode follows from who paces the surface: `Fifo` for one the display paces, and for one its compositor paces (Wayland) `Mailbox`, else `Immediate`, else `Fifo` | `crates/flui-engine/src/surface/pacing.rs:64-81` (ADR-0356) |
| The application chooses the swapchain's depth, `FrameLatency::Balanced` (2) or `Low` (1), for every window through `AppConfig::frame_latency`; the slot reconfigures only when the depth changes | `surface/pacing.rs:42-62`, `flui-app/src/app/config.rs:122`, `surface/slot.rs:389-402` |
| The application asks for a preferred refresh through `FrameRateHint` (`Default`, `High`); Android maps it to `ANativeWindow_setFrameRate`, Apple to `CADisplayLink.preferredFrameRateRange`, and `flui build` writes `CADisableMinimumFrameDurationOnPhone` for iPhone | `flui-platform/src/display.rs:902-912`, `flui-native/src/display/android.rs:190`, `flui-cli/src/build/ios_package.rs:500-544` |
| Nothing lets an application ask for a mode that does not wait for the display, or that may tear, and nothing tells it which mode a window got | `rg PresentMode crates/flui-app crates/flui-engine/src/executor` |

What wgpu 31 does with each mode (read from the code):

| Backend | `Fifo` | `Mailbox` | `Immediate` | Depth |
|---|---|---|---|---|
| Direct3D 12 | sync interval 1 | interval 0, no tearing flag | interval 0 with `DXGI_PRESENT_ALLOW_TEARING`, offered only when `DXGI_FEATURE_PRESENT_ALLOW_TEARING` holds; the swapchain carries the tearing flag whenever it is supported | `SetMaximumFrameLatency` and a waitable object |
| Vulkan | the native mode, one to one, `FifoRelaxed` included | | | `latency + 1` images |
| Metal | `displaySyncEnabled = true` | not offered | `displaySyncEnabled = false`, offered where the OS has display sync | `maximumDrawableCount = latency + 1` |
| OpenGL | the only mode, plus `Immediate` on Windows through `wglSwapIntervalEXT(0)` | | | ignored |
| WebGPU | the only mode; configuring another panics | | | |

Sources: `wgpu-hal/src/auxil/dxgi/swapchain.rs:37-45,87-93,148-151`, `wgpu-hal/src/dx12/mod.rs:1135-1161,1326`,
`wgpu-hal/src/vulkan/conv.rs:563-566`, `vulkan/swapchain/native.rs:185,228`,
`wgpu-hal/src/metal/surface.rs:269-270,345`, `metal/adapter.rs:561-578`,
`wgpu-hal/src/gles/adapter.rs:1416-1423`, `gles/wgl.rs:910-919`,
`wgpu/src/backend/webgpu.rs:4525,4576-4578`.

wgpu exposes no frame-rate request; `VK_GOOGLE_display_timing` is reachable through `wgpu-hal`
only (`wgpu-hal/src/vulkan/mod.rs:279-304`).

The question: what does an application say about how a window presents, and how does it learn
what the platform gave?

## Decision drivers

- **An intent, not a backend mode.** An application states what it wants (paced, newest frame,
  uncapped) and gets the closest mode the surface offers, never a panic.
- **Pacing stays the platform's** (ADR-0353, ADR-0356): no mode makes a compositor-paced surface
  wait on the compositor, and no mode removes the host's frame callback.
- **What was granted is visible,** so a benchmark or a game knows it got `Fifo` on the web.
- **One setting per concern:** depth is `FrameLatency`, rate is `FrameRateHint`, mode is this.

## Considered options

1. Keep `FrameLatency` and `FrameRateHint` only.
2. Expose wgpu's `PresentMode` to the application, as Bevy does (`bevy_window/src/window.rs:1195-1288`:
   six variants, and `Immediate` or `Mailbox` panic where unsupported).
3. A `SwapMode` intent with three values, resolved against the surface's pacing and offered
   modes, and a report of the mode granted.
4. Choose the mode from the content (an animation running uncapped, a static window paced).

## Decision

Chosen option: 3, because it gives the application the one choice the platforms differ on
without tying it to a backend's names, and it cannot fail at configuration.

### §1. `SwapMode`

`flui_engine::SwapMode` (row 11, beside `FrameLatency`; `flui-app` re-exports it):

| `SwapMode` | Display-paced surface | Compositor-paced surface |
|---|---|---|
| `Paced` (default) | `Fifo` | `Mailbox`, else `Immediate`, else `Fifo` (ADR-0356) |
| `Newest`: the newest frame is shown, no tearing | `Mailbox`, else `Fifo` | as `Paced` |
| `Uncapped`: presents without waiting, tearing allowed | `Immediate`, else `Mailbox`, else `Fifo` | `Immediate`, else `Mailbox`, else `Fifo` |

`FifoRelaxed` is not a choice: wgpu documents it on AMD's Vulkan driver only. A compositor-paced
surface keeps the host's frame callback in every mode, so `Uncapped` there removes the wait in
`vkQueuePresentKHR`, not the compositor's cadence.

The application sets it as it sets the depth: `AppConfig::swap_mode` for every window, reaching
each slot through `RasterBackend::set_swap_mode(slot, mode)`, which reconfigures a configured
surface only when the resolved mode changes, as `set_frame_latency` does. Under `Uncapped` the
frame clock does not wait for the display either: the host asks for the next frame when the
previous one is submitted, bounded by the swapchain's depth.

### §2. The report

`SwapGrant { requested: SwapMode, granted: PresentedMode, tearing: bool, depth: u32 }`, with
`PresentedMode` the engine's own `Fifo`, `Mailbox`, `Immediate`, is written when a slot is
configured and read through the window's raster record, so an application sees a downgrade
(WebGPU and most OpenGL give `Fifo` whatever it asked). `tearing` is true only for `Immediate`.

### §3. Variable refresh

No separate switch. A display that varies its refresh does so for a full-screen swapchain that
presents in `Immediate` with tearing allowed on Direct3D 12 (Microsoft's guidance:
`DXGI_FEATURE_PRESENT_ALLOW_TEARING`, the swapchain flag and `DXGI_PRESENT_ALLOW_TEARING`, which
wgpu sets), and where the operating system applies it to windows it does so without an
application setting. On Apple and Android the rate is the platform's to choose from
`FrameRateHint`, as today.

### Consequences

- Good, because a game, a benchmark or a drawing tool can present without waiting, and learns
  when it could not.
- Good, because no mode makes configuration fail or makes a Wayland surface wait on its
  compositor.
- Bad, because `Uncapped` on a display-paced surface draws frames the display never shows; the
  frame clock bounds them by the swapchain's depth, not by the refresh.
- Neutral, because the default keeps every window as it presents today.

### Confirmation

- A table test of `resolve(mode, pacing, offered)` over every `SwapMode`, both pacings and the
  offered sets of each backend in the table above, `Fifo` alone included.
- A test that `set_swap_mode` reconfigures a configured surface only when the resolved mode
  changes, and that a surface configured later takes the mode.
- A test that `SwapGrant` reports `Fifo` and `tearing: false` for `Uncapped` on a surface offering
  `Fifo` alone, and `Immediate` with `tearing: true` where it is offered.
- A frame-clock test that `Uncapped` asks for the next frame at submit and never holds more frames
  than the depth.
- A run on Windows with a tearing-capable adapter and one on macOS, each a row of
  `platform-parity.toml`.

## Pros and cons of the options

### 1. Depth and rate only

- Good, because nothing changes.
- Bad, because a benchmark or a latency-sensitive tool cannot present without waiting.

### 2. wgpu's `PresentMode`

- Good, because it is the backend's own vocabulary.
- Bad, because a mode the surface does not offer fails or panics at configuration (Bevy), and the
  application has to know each backend's offer.

### 3. `SwapMode` intent with a report

- Good, because it states what the application wants and degrades predictably.
- Bad, because an application that wants `FifoRelaxed` cannot name it.

### 4. Mode from content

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
