### Fixed

- **`flui-engine`**: an offscreen slot of a `RasterExecutor` (`SlotTarget::Offscreen`) runs the
  same frame sequence as a window slot, so an offscreen frame drawn after a scene was lent to a
  window slot of the same executor (`RasterExecutor::render_immediate`) draws with the ordinary
  fonts instead of the lent scene's.
