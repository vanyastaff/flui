### Added

- `SceneWriter::content_builder` and `ContentBuilder::finish_shared`: a
  repainted boundary's content is built into one the scene owner reclaimed,
  its `Arc` and vectors reused, so a steady repaint allocates no content
  (the compact-rows toggle of the acceptance app, repeated: 12% fewer
  allocations). An emptied content keeps at most 1024 stream and 256 layer
  elements of room, and the owner keeps at most 512 of them.
