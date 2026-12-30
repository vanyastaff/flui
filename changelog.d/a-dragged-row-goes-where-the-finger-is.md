### Fixed

- **`ReorderableList`, `ReorderableGrid`**: a drag that goes straight back to the row that made room for it puts its
  row back. The gap stayed where it was, and the drop moved the row, until the drag had passed over another row.
- **`ReorderableList`, `ReorderableGrid`**: a row keeps its state, and a drag of it by its handle, when it is left alone
  in its list or gets company there. What a field in the row held was lost.
- **`ReorderableList`, `ReorderableGrid`**: a row dragged to the end stays there when the application takes out a row
  above it. It showed at its old place, and the drop moved nothing.
