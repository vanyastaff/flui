### Fixed

- **`flui-objects`**: a `RenderSliverFillRemainingWithScrollable` on a reversed axis (bottom to
  top, right to left) places its child on the strip it paints. It used to place the child by the
  viewport-long scroll extent instead of the child's own extent, so a child laid out shorter than
  the viewport was shifted off its strip and left a gap.
