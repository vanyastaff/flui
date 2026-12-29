### Changed

- **`flui-widgets`**: `FittedBox`, `FractionallySizedBox`, `OverflowBox`, `SizedOverflowBox`,
  `UnconstrainedBox` and `Transform` take `impl Into<AlignmentGeometry>` for their alignment, as
  `Align` does: an `AlignmentDirectional` resolves against the ambient `Directionality` (start
  is the right edge in RTL), and an absolute `Alignment` works as before and takes no
  `Directionality` dependency.

### Fixed

- **`flui-objects`**: a new alignment of a `RenderFittedBox` marks
  the semantics of its child as well as its paint, so a moved
  child's accessibility bounds follow its pixels.
