### Changed

- **`flui-engine`**: a layer under a colour filter, a blend or a gamma takes no pass and no texture for it: the quad that
  shows the layer applies the last filter of its chain, and layers beside each other share a target whatever their
  filters are (ADR-0429). The gallery's page of colour filters takes 3 render passes in place of 57. The matrix of
  colours that ends the chain of an image filter goes the same way.
