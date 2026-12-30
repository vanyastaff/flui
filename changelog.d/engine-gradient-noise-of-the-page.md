### Fixed

- **`flui-engine`**: a gradient in a layer that is drawn in part keeps its noise, where it moved by a level
  with the texture of the layer.
- **`flui-engine`**: a layer moved by half a pixel and read without a filter shows the same texels on every card. Some
  drew the column and the row before the one that `ImageSampling::Nearest` names.
- **`flui-engine`**: a gradient between equal opaque colours of eight bits has that colour in every pixel, where up to
  6 % of them were a level darker on an RTX 3070 Ti.
