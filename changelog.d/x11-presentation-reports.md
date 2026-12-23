### Added

- **`flui-native`**: an X11 window reports when each frame reached the screen
  (`FrameRequest::presented`), from the Present extension's completions, so `perf.stop` measures
  input latency there. The capability `reports_presentation` turns from absent to `Native` with the
  first frame the server says it showed. Under a compositing manager it is `Emulated`: the time is
  that of the frame's copy for the manager, which shows it at its next pass
  ([ADR-0347](/docs/adr/ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)).
- **`flui-platform`**: `SwapChainStatistics::Presents`, how many presents a swap chain made before
  the one about to be.
