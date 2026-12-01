### Added

- `SceneWriter::content_builder` and `ContentBuilder::finish_shared`: a
  repainted boundary's content is built into one the scene owner reclaimed,
  its `Arc` and vectors reused, so a steady repaint allocates no content. The
  room the owner's emptied contents keep is bounded (`flui-layer`'s
  `ARCHITECTURE.md`).
