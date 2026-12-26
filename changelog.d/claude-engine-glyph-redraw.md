### Added

- **`flui-engine`**: `RasterBackend::owes_redraw` and `RasterSender::take_redraw_owed` say that the
  image a slot shows lacks glyphs a draw of the same scene has room for
  ([ADR-0511](/docs/adr/ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)).
- **`flui-runtime`**: `UiRuntime::redraw_primary_scene` asks for a frame that draws the held scene
  over the whole window.

### Fixed

- **`flui-app`**: a window whose frame left out a glyph for want of room draws it a frame later. It
  kept the glyph out until something else in the window changed.
