### Changed

- **`flui-engine`**: blurred and turned pictures that lie on each other share the passes of their filters, as those
  side by side do. A page of 24 fading cards with two blurs on each other in each takes 6 render passes in place of 12, and one with a picture
  turned under a camera in each 4 in place of 10
  ([ADR-0429](/docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md) §4).
