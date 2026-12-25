### Added

- **`flui-view`, `flui-runtime`, `flui-app`**: `WindowHandle::set_swap_mode` and
  `WindowHandle::set_frame_latency` let an application change a window's swap
  mode and swapchain latency after the window opens, forwarding
  `SlotChange::SwapMode` and `SlotChange::FrameLatency` to that window's raster
  slot before its next frame
  ([ADR-0462](/docs/adr/ADR-0462-an-application-chooses-a-swap-mode-and-the-engine-resolves-it-against-the-surface-and-reports-what-it-got.md)).
- **`flui-foundation`**: `FrameLatency` is now defined at the root of
  `flui-foundation` alongside `SwapMode`, `PresentedMode` and `PresentGrant`
  (and remains re-exported from `flui-engine` and `flui-app`).
