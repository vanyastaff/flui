### Changed

- **`flui-engine`**: a layer under colour filters, blends or gammas takes no pass and no texture for them: the quad that
  shows the layer applies them, up to 16, and layers beside each other share a target whatever their
  filters are (ADR-0429). The gallery's page of colour filters takes 3 render passes in place of 57. The matrices of
  colours that end the chain of an image filter go the same way. Neighbours in a chain that come to one matrix are
  one: two desaturations, a tint and a fade. The filters a frame's quads apply count against the work it may ask for,
  so a frame of over a thousand million filtered pixels, times the filters of each, is refused.
