### Fixed

- **`flui-engine`**: a transform layer turned about X or Y no longer refuses the GPU frame. Without
  a camera its matrix flattens onto the plane and draws through the 2D pipelines; with one, its
  subtree draws offscreen and composites through a per-fragment projective resample, cut at the
  camera plane, so a `Transform3d` draws on every GPU host
  ([ADR-0437](/docs/adr/ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)).
  An op a canvas records under a transform with a perspective row draws nothing instead of
  failing the frame: the canvas refuses it at record.
