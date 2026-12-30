### Fixed

- **`flui-view`**: a row with a key that stays in sight keeps its state when shorter rows are put in above it. The
  list looked the row up by the heights the rows had before, took it for one that had left, and built it anew: a
  field in such a row lost its text.
- **`flui-rendering`**: a lazy list no longer rests past its last row, with blank space under it, after rows leave or
  move and their heights turn out other than estimated.
- **`flui-objects`**: `RenderSliverList` changes its estimate of the rows it has not laid out only when it learns a
  height. A jump between two parts of a list with rows of different heights could swing between two estimates until
  the frame gave up, and leave the offset out of range.
