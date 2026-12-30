### Added

- **`flui-objects`**: `PlacedBand`, handed to a sliver with `Placement::band`, tells an owner which children the last
  layout placed and how far each is shown from where it rests.

### Fixed

- **`ReorderableList`, `ReorderableGrid`**: a dragged row goes to the place that rests under the pointer. The place was
  read from the rows as painted: a drag that went straight back was not heard, a row sliding past a pointer that
  trembles sent the gap to and fro, and a drop in the first quarter of a second could land one place off.
- **`ReorderableList`, `ReorderableGrid`**: a row keeps its state, and a drag of it by its handle, when it is left alone
  in its list or gets company there. What a field in the row held was lost.
- **`ReorderableList`, `ReorderableGrid`**: a row dragged to the end stays there when the application takes out a row.
  It showed at its old place, and the drop moved nothing.
