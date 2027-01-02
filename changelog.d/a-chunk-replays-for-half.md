### Added

- **`flui-layer`**: `SubtreeCull::holds` says that all of a child boundary lands where the cull asks,
  so a walk asks about none of its parts; `SceneNode::draws_nothing`, `Chunk::draws_nothing` and
  `BoundaryContent::is_chunks_alone` say what such a walk may leave out.

### Changed

- **`flui-engine`**: a frame that draws a thousand unchanged rows again, each a boundary of its own,
  costs half the CPU time it did.
