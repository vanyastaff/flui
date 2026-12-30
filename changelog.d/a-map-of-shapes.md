### Added

- **`flui-map`**: a map of shapes (ADR-0624). `VectorSource` is a server of Mapbox Vector Tiles, and `MapView` draws
  them itself: sharp at every zoom, five zooms past the last level of the server, and in the colours of the
  application. `MapStyle::streets(&MapPalette::of(surface, ink))` is a map of streets for tiles of OpenStreetMap
  in colours made from those of a theme; a `MapStyle` of `MapLayer`s is any other. Another theme asks for no tile and
  makes no shape again.
- **`flui-sdk`**: `painting` names `AreaMesh`, `LineMesh`, `LineWidth` and `WidthStops` with their builders and errors, and
  `images` the request and the answer of the HTTP client.

### Changed

- **Breaking:** **`flui-map`**: `MapView::new` takes `impl Into<MapSource>`; a `TileSource` is one.
