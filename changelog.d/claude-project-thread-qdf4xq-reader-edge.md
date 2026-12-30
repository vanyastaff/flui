### Fixed

- **`flui-rendering`**: a screen reader stops at the first row past the edge of a list below a
  header or inside padding, and of a `SingleChildScrollView`, as it does in a list that fills its
  viewport. It went on through every row kept built past the edge, as if they were on screen. A row
  the edge cuts between two of its lines no longer turns that off for the whole list.
