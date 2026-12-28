### Fixed

- **`flui-engine`**: a path or a stroke drawn from triangles has the same smooth edge under a nested rounded
  or path clip as without one. It had hard sides there under `BlendMode::Plus`, and under `Src`,
  `Clear`, `SrcIn`, `SrcOut`, `DstIn`, `DstAtop` and `Modulate` on a device without dual-source
  blending, where a path filled with a gradient had them without a clip as well.
