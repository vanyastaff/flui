### Changed

- **`flui-rendering`**: a render object that changes what it draws and keeps its size and place is painted alone: the frame no longer costs something for each sibling in its repaint boundary. One box of a column of 3000 takes 18 µs in place of 1131. A list that coasts is still walked ([ADR-0642](/docs/adr/ADR-0642-a-render-object-that-changed-is-painted-alone-and-its-chunks-are-replaced-in-place.md)).
- **`flui-layer`**: `BoundaryContent::entries` returns `ContentEntries`, a view with `len`, `get`, `iter` and indexing, in place of `&[Entry]`.

### Added

- **`flui-layer`**: `SceneWriter::with_chunks` publishes a boundary's content with a few chunks replaced and everything else shared, and `ContentBuilder::redraws_run` says which chunks those are.
