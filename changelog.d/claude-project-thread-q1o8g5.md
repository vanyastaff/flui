### Added

- **`flui-layer`**: `ContentBuilder::splice` takes a run of entries over from another content, sharing its
  chunks, and `ContentBuilder::entries` reads what was added so far.
- **`flui-rendering`**: `PaintContext::in_moved_space` paints what a render object scrolls in one layer, so that what
  moves with it keeps its recording
  ([ADR-0622](/docs/adr/ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md)).

### Changed

- **`flui-rendering`**: a repaint of a boundary calls the `paint` of what changed and of the nodes above it. A
  child beside siblings that owes no paint and stands where it stood is taken over from the content painted
  before, with everything below it. A render object that reads what no mark follows (a shared cell, a clock)
  has to be marked when that changes: a repaint of something beside it no longer paints it
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).
- **`flui-objects`**: a viewport paints its slivers under one transform layer that holds the scroll. A scroll paints
  the rows its edges cut and changes that layer; it painted every row in view, or placed each again. A test that
  reads the places of a viewport's drawing from the layer tree has to count that layer in
  ([ADR-0622](/docs/adr/ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md)).
