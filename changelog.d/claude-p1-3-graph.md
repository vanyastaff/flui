### Changed

- **`flui-engine`**: the shadow of a path that is not a rectangle, oval, rounded rectangle or
  rounded superellipse (a star, a notched card, a glyph outline) is its silhouette blurred on the
  GPU by the analytic shadow's Gaussian, offset and alpha, so it has a soft penumbra on every side
  and matches the analytic shadow of the same shape, where it was up to eight hard-edged copies
  shifted down and right
  ([ADR-0428](/docs/adr/ADR-0428-a-paths-drop-shadow-is-its-silhouette-blurred-by-a-render-graph-chain.md)).
  A retained chunk that draws one is recorded again each frame, as a chunk opening any other draw
  item of its own is.
