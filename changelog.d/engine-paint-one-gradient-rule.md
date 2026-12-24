### Changed

- **`flui-engine`**: a gradient draws at its paint's alpha, as an image shader and a fragment
  program do. A `BoxDecoration` gradient and a `Skeleton` shimmer paint over an opaque paint, which
  leaves their alpha as it is.
- **`flui-engine`**: a shader mask admits a gradient by the rule a fill admits it by, so a sweep
  whose span collapses in `f32` fails the mask's frame with `UnsupportedMaskShader`.
