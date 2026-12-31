### Added

- **`flui-objects`**: `RenderAnimatedMatrix`, which shows its child through the matrix an animation
  holds: a new matrix is a patch of its layer.

### Changed

- **`flui-widgets`**: a pan of an `InteractiveViewer` builds and lays out nothing. It built the
  viewer's gesture handlers, its semantics node, the clip and the transform at each move (ADR-0613).

### Fixed

- **`flui-widgets`**: a value written to the `TransformationController` of an `InteractiveViewer`
  while a gesture holds the content past its bounds, or while it comes back to them, stands. The
  next move of the fingers, or letting go, brought back what they had pulled before.

### Removed

- **Breaking:** **`flui-widgets`**: `InteractiveViewerState`. The viewer is a stateless view; nothing
  could be done with the type but name it.
