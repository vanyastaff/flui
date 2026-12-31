### Added

- **`flui mcp`** and **`flui drive`**: `perf_explain` (`flui drive perf explain`) answers where the time of
  the frames went since a `perf_start` with `timeline: true`: how many ran past what the display gives
  them, the views, layouts and paints that took the most time of their own with their lines, the steps of
  the raster and the GPU that did, the slowest frames, and what makes the numbers untrustworthy, a debug
  build first
  ([ADR-0603](/docs/adr/ADR-0603-a-window-keeps-one-time-line-of-its-owners-work-while-a-perf-span-asks.md)
  §7).
- **`flui-protocol`**: `perf.explain`, and `period_us` in the answer of `perf.read`, the period of the
  display the window is on. `short_type_name` is the name of a type without its modules.
