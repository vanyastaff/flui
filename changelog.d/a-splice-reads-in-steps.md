### Fixed

- **`flui-engine`**: a filled shape no longer goes missing where a repaint boundary is replayed after its
  neighbour changed. A boundary that began with a shape kept as a mesh, which had joined the batch of the
  boundary before it, and went on with another kind of path lost the shape until it was painted again.
