### Added

- **`flui-platform`**: `SurfaceTarget::before_shown` tells a window, on the thread that presents, that a frame is about
  to be seen, by its present or by its layer's. A target that wraps another passes it on
  ([ADR-0523](/docs/adr/ADR-0523-a-live-resize-on-windows-draws-a-size-before-the-window-takes-it.md)).

### Fixed

- **`flui-native`**: while the user drags a window's edge on Windows, the content of a new size is on the screen with
  that size. On a display of 144 Hz one frame in ten showed the window with content a step behind its edge.
- **`flui-native`**: a window on Windows with both a proportion (`WindowCommand::SetAspectRatio`) and limits keeps the
  proportion where the user drags it to a limit. The system cut the size of one side alone.
