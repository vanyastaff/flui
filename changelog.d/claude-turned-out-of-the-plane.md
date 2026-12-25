### Fixed

- **`flui-rendering`**: a repaint boundary marked for paint in the frame in which a boundary above it
  moves out of one the tree removes shows its new picture. The mark was dropped and the old picture
  stayed until something marked it again.
- **`flui-rendering`**: a box under two transforms that each turn it out of the plane, such as two
  nested `Transform`s about Y, is hit, announced to a screen reader, outlined by an inspector, judged
  by the contrast audit and found by `PipelineOwner::transform_to` where it is drawn. Each read took
  the product of the two matrices, where the drawing keeps no depth from one layer for the next.
- **`flui-rendering`**: a child beside a clip under a turned or sheared transform is left out of a
  paint only when it lies past the whole reach of a device pixel there, up to √2 times what was
  read before, so the pixels a clip's antialiased edge shares with it are drawn.
- **`flui-layer`**, **`flui-rendering`**: two values of an application that panic as a frame drops them, each
  in a repaint boundary of its own or left by a paint of its own that panicked, no longer abort the process: the rest
  is let go of, and the first panic goes on. A value in a content that one patch both publishes and
  retires, or in a patch that is refused, is dropped after `SceneOwner::apply` returns instead of
  inside it.
- **`flui-objects`**: `RenderTransform`, `RenderContainer` and `RenderFlow` show a child under a matrix
  that scales depth to nothing, such as `Matrix4::scaling(2.0, 2.0, 0.0)`, and hits reach it there.
  The determinant in space hid it, where the renderer draws by the map of the plane alone.
- **`flui-painting`**: the caret after a line break that ends a text stands on the line the break
  opens. In a text laid out again at another width from its shaping it stood at the top left.

### Added

- **`flui-foundation`**: `Matrix4::pixel_reach`, how far a pixel reaches along each axis of the space
  before the matrix.
