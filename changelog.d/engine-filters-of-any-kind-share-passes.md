### Changed

- **`flui-engine`**: pictures under a dilation, an erosion, a colour filter or several filters after each other share
  their render passes with the blurs of the same page, as panes of glass with unlike filters do. A page of 24 cards, some
  blurred, some dilated, some eroded and recoloured, takes 5 passes. A pane of glass whose filter is colour matrices
  alone, mixed by `SrcOver`, takes no pass of its own.
