### Fixed

- **`flui-rendering`**: a frame in which many nodes of one repaint boundary change their opacity,
  transform or clip costs their number. It cost the square of it: 4 000 fading rows took 20 ms a
  frame in a debug build and take 11 ms now.
