### Fixed

- A lazy list in `flui-view` that keeps a `GlobalKey` item in place now
  declares the key in that frame, as a parent that keeps a keyed child does.
  Another parent that mounts a view of another type under the same key in that
  frame is reported as a duplicate, where two elements used to stand under one
  key with no report.
