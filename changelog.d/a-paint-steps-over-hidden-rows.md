### Changed

- **`flui-rendering`**: a repaint of a parent with many children steps over the ones its clips hide
  sixteen at a time instead of asking each. In a window over a table of 3 000 rows, the frames of a click that
  repaints it take about half the time.
