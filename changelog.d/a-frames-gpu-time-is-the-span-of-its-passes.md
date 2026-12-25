### Fixed

- **`flui-engine`**: a frame has a GPU time on a Mac again, where macOS 27 writes no timestamp for a pass that holds
  nothing. A frame's time now runs from the begin of its earliest render pass to the end of its latest, on every
  backend; on Vulkan the end was read before the last pass had finished. Times from before are not comparable, and a
  copy into the window after the last pass is no longer counted (ADR-0516).
