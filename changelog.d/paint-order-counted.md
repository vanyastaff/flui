### Changed

- **`flui-rendering`**: a repaint of a parent with more than four children,
  which it paints first to last at full group opacity, no longer allocates
  a list of them: the paint pass counts that order and writes a list only
  for a parent that leaves it.
