### Fixed

- **`flui-engine`**: a filled box, gradient or image under a skew, or turned and stretched unevenly,
  keeps the smooth edge of both sides at its corners, inside an opacity group and outside one. A
  pixel beside a corner was drawn whole where the side nearest in the box's own units was not the
  nearest on the screen.
