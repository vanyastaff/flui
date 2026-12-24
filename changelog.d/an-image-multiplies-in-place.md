### Changed

- **`flui-engine`**: an image or a layer under `Multiply` is blended without a copy of what is under it, on a graphics card
  whose blender takes two sources. So is one under `Src`, `SrcIn` and the other modes that replace or mask what is under
  them, where a rounded clip cuts it.
