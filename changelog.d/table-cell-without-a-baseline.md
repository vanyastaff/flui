### Fixed

- **`flui-objects`**: a `TableCellVerticalAlignment::Baseline` cell with no baseline of its own (an image, a swatch) stands on the line of its row with its bottom edge and counts for the row's height. It stood below that line, past the end of its row.
- **`flui-objects`**: a `DecoratedSliver` or a `SliverClipRect` around a `SliverMainAxisGroup` with a pinned header ends where the group does. For the last of the scroll it reached past the group by the height of the header.
