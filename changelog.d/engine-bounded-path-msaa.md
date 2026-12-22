### Changed

- **`flui-engine`**: a pass that holds a tessellated edge (an icon, a stroke, a chart) draws at
  four samples over up to four rects that hold its edges instead of its whole target, where that is
  predicted cheaper. A full 3840x2160 frame with one 16x16 icon takes 4.5 ms instead of 8.6 ms on an
  Intel UHD Graphics 770 and 0.59 ms instead of 0.65 ms on an RTX 3070 Ti
  ([ADR-0482](/docs/adr/ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md)).
- **`flui-engine`**: `testing::ScriptedWindowSlot::pin_edges` draws a window's edges over the
  whole target, over their rects or as the engine chooses, for a bench that compares them.
