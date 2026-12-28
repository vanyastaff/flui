### Changed

- **`flui-rendering`**: a clip leaves out of a paint what lies more than a logical pixel past it under every transform
  above it. Under a transform the same content held, it kept what a device pixel there could reach, or everything, and
  a repaint boundary put between the two changed which children were drawn.
