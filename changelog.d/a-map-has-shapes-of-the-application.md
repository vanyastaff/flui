### Added

- **`flui-map`**: `MapView::shapes` draws the application's own lines, areas and dots over the ground of a map and under its names. A
  `MapGeometry` is made once and stays on the GPU, a `MapShape` gives it a fill, or a stroke in a width, a colour and a pattern.
  `MapTap::is_on` and `MapTap::nearest_of` say what a tap is on
  ([ADR-0632](/docs/adr/ADR-0632-what-an-application-draws-on-a-map-is-a-mesh-it-holds-and-near-places-are-grouped-once-for-every-zoom.md)).
- **`flui-map`**: `MapClusters` groups places that would stand too near, once for every zoom, and `MapView::clusters` stands a widget
  over each group in view.
- **`flui-map`**: `MapLayer::icon` stands an icon over a place of the tiles with its name under it, and
  `MapStyle::streets_and_places` does so for 31 kinds of `MapPlace`. `MapPlace::material_icon` answers with Material's icon under
  the feature `material-icons`, which the feature `material` of `flui` turns on.
- **`flui`**: `flui::painting` has `LinePattern`, `LineStroke`, `LineMark` and `LinePatternError`.
- **`flui-map`**: the names of a map of shapes are in the accessibility tree at their places, and are as large as the person set text to be, up to twice
  their size.
- **`flui-sdk`**: `semantics::SemanticsConfiguration`, which a `SemanticsRegion` is made of, and `painting::TextSizingKind`.
- **`flui-testing`**: `TestPlatform::answer_each_text_size` has the scripted system answer each size of text by itself, as Android does.

### Fixed

- **`flui-map`**: the names of a map of shapes are there on Android, where most of them were missing.
