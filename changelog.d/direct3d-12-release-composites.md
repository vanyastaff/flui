### Fixed

- **`flui-engine`**: an application built for release draws an image or a layer composited with a
  blend mode that replaces the destination (`Clear`, `Src`, `SrcIn`, `SrcOut`, `DstIn`, `DstAtop`,
  `Modulate`) on Direct3D 12. The shader compiler's optimiser refused the pipeline, which failed
  the first frame that drew with it.
- **`flui-engine`**: an image drawn with a colour filter no longer ends the process on a Windows
  machine without a GPU. The software rasterizer of Windows Server 2025 (WARP) corrupted its heap
  compiling the image's shader, which held the filter's code fourteen times and now holds it five.
