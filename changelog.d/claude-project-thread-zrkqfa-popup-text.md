### Fixed

- **`flui-widgets`**: a press in an `EditableText` or a `SelectionArea` on a popup's page puts the
  caret or the selection under the pointer, and a context menu opened there hangs from the click.
  Each was off by the popup's place in its window.

### Added

- **`flui-rendering`**: `PipelineOwner::surface_to_root`, the transform from the surface that shows a
  node, a popup's or the window's, to the root.

### Changed

- **`flui-widgets`**: `MenuRequest::position` is in the coordinates of the surface that shows the
  area, as the pointer event is; in a window without popups that is the root's.
