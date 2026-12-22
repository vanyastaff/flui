### Fixed

- **`flui-engine`**: an application built for release draws an image or a layer composited with a
  blend mode that replaces the destination (`Clear`, `Src`, `SrcIn`, `SrcOut`, `DstIn`, `DstAtop`,
  `Modulate`) on Direct3D 12. The shader compiler's optimiser refused the pipeline, which failed
  the first frame that drew with it.
