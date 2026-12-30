### Added

- **`flui-layer`**: `ContentBuilder::splice` takes a run of entries over from another content, sharing its
  chunks, and `ContentBuilder::entries` reads what was added so far.

### Changed

- **`flui-rendering`**: a repaint of a boundary calls the `paint` of what changed and of the nodes above it. A
  child beside siblings that owes no paint and stands where it stood is taken over from the content painted
  before, with everything below it. A render object that reads what no mark follows (a shared cell, a clock)
  has to be marked when that changes: a repaint of something beside it no longer paints it
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).
