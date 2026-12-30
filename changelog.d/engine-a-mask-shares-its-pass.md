### Changed

- **`flui-engine`**: a layer masked by a gradient (`ShaderMask`) under `Modulate`, `DstIn` or `SrcIn` shares its target and its
  pass with its neighbours on a device without a second blend source (WebGL2 and many phones), as it does on others. A page of
  24 masked cards is 2 render passes there, and was 50. A turned mask, a decal, one with a focal point and one that a rounded
  clip cuts keep passes of their own.
