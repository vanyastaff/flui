### Added

- `SceneWriter::content_builder` and `ContentBuilder::finish_shared`: a
  repainted boundary's content is built into one the scene owner reclaimed,
  its vectors and `Arc`s reused, so a steady repaint allocates no content (the
  compact-rows toggle of the acceptance app, repeated: 12% fewer allocations).
