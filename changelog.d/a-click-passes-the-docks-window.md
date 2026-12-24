### Fixed

- **`flui-driver`**: on macOS 27 the desktop lane clicks into the app again. The Dock keeps a window of the
  whole screen there, which lets the mouse through, and the lane took it for a window over the app and
  refused every press.
