### Added

- **`flui-widgets`**: `SingleChildScrollView::wraps_first` lays the child out in the room of the
  view, so its text wraps, and scrolls only once the room is less than the least the child can take.
  While the child fits, a drag and a reader find no scroll view.

### Changed

- **`flui-material`**: a row of a `DataTable`, its heading included, grows with its wrapped text
  unless the application gives `data_row_max_height` or `heading_row_height`, and a `DataTable` that
  is still wider than its room is scrolled sideways inside its decoration.

### Fixed

- **`flui-widgets`**: the plain buttons of `ToolbarItems` and `ToolbarPages` are at least 44 by 44
  logical pixels.
