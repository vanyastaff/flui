### Added

- **`flui-widgets`**: `AnimatedContainer::decoration` moves to a new fill, gradient, border, corners and shadows. Under a spring, a
  cubic curve (the default) or a linear one it is stated once as a motion track, and the raster side draws it with no frame of the
  tree; a border that changes its widths moves the child, and there the tree moves both.
- **`flui-objects`**: `RenderContainer::with_decoration_track` states the whole motion of the decoration.
