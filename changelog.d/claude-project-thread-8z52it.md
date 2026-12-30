### Added

- **`flui-rendering`**: `PaintContext::paint_child_in_own_space` paints a child under a layer that holds its place,
  so that a child that moves against its surroundings keeps its recording
  ([ADR-0622](/docs/adr/ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md)).

### Changed

- **`flui-objects`**: a header that pins or floats, and the stuck header of a list's section, is painted as it comes
  to the edge and not again in each frame of a scroll. Away from the origin of its space each stands under a
  transform layer of its own (a `RepaintBoundary` as before), which a test that reads the layer tree has to count in
  ([ADR-0622](/docs/adr/ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md)).
