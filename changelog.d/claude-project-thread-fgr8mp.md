### Added

- **`flui-foundation`**: `Matrix4::translate_within` moves the space a matrix maps from, for the price
  of one column of the product with a translation.

### Changed

- **`flui-rendering`**: a list scrolled while a screen reader, `flui inspect` or an agent reads the
  window does not describe a plain row again when an edge of the window or of the scroll cache cuts it:
  the row keeps its semantics node and is told its new rect. A row with nodes or a clip inside it still is. The accessibility tree of a scrolled list of texts takes half the instructions it did
  ([ADR-0483](/docs/adr/ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)).

### Fixed

- **`flui-rendering`**: a render object that paints a child at two places of one frame, with a repaint
  boundary in the child, no longer loses the frame to `scene node … is named by two slots`: the
  boundary shows at the last place
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).
