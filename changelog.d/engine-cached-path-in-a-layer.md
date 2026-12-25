### Fixed

- `flui-engine`: a path of 256 or more tessellated vertices inside an opacity, blend or image filter
  layer no longer disappears, or is cut to the layer's other content, from the third frame that
  draws it unchanged.
