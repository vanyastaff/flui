### Added

- **`flui-engine`**: `RasterSender::take_left_out_panic` answers the panic a slot's frame was shown
  without; a backend answers it from `RasterBackend::take_left_out_panic`.
- **`flui-foundation`**: `LayerFault::Panicked` counts a display list or an effect layer left out for
  a panic.

### Fixed

- **`flui-engine`**: a display list or an effect layer the engine panics on is left out of its frame,
  and the rest of the window is drawn. The window stood still until something else in it changed, and
  then again for as long as the list was in the scene. The panic is reported as before
  ([ADR-0540](/docs/adr/ADR-0540-a-display-list-whose-recording-panics-is-left-out-and-its-frame-is-drawn-again-at-once.md)).
- **`flui-engine`**: a panic of the path tessellator no longer fails the frame; the shape is drawn by
  its other method.
