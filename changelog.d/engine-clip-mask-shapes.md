### Fixed

- **`flui-engine`**: an antialiased `ClipRRect` or `ClipOval` over images, gradients and paths no
  longer costs 2 to 25 times what it did before the clip mask shader classified each pixel. The
  shader reads a node ahead of a pixel's samples, in place of at each, and samples only the pixels
  an edge crosses, those of a curve included.
