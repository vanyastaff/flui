### Changed

- **`flui-objects`**: a table's column widths are resolved by the `tracks` module, which a grid
  of tracks will share; the widths `RenderTable` computes are unchanged.

### Removed

- **`flui-objects`**, **`flui-widgets`**, **`flui-sdk`**, **`flui-material`**: `TableColumnWidth`.
  Use `TrackSize`, the same six variants under the name CSS Grid gives a track's size, at every
  path the old name had (`flui_objects`, `flui::prelude`, `flui::rendering::objects`);
  `Table::column_widths`, `Table::default_column_width`, `RenderTable`'s width setters and
  `DataColumn::column_width` take it.
