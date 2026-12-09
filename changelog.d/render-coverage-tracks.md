### Removed

- **`flui-objects`**, **`flui-widgets`**, **`flui-sdk`**, **`flui-material`**: `TableColumnWidth`
  is renamed `TrackSize`, the name CSS Grid gives a track's size, with the same six variants, at
  every path the old name had: `flui_objects::TrackSize`, `flui_widgets::prelude::TrackSize`,
  `flui_sdk::rendering::objects::TrackSize`, and in the facade `flui::prelude::TrackSize` and
  `flui::rendering::objects::TrackSize`. `Table::column_widths`, `Table::default_column_width`,
  `RenderTable`'s width builders and setters and `DataColumn::column_width` take it.

### Fixed

- **`flui-objects`**: `RenderTable`'s dry layout answers a row of baseline-aligned cells with the
  size its layout takes, the cells' dry baselines lined up, where it answered 0 by 0.
