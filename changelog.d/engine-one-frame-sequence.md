### Fixed

- **`flui-engine`**: an offscreen slot's frame and a `HeadlessRenderer` capture run the same frame
  sequence as a window's frame, so a capture taken after a scene was lent to a window draws with
  the ordinary fonts instead of the lent scene's.
