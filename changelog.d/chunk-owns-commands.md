### Changed

- **`flui-layer`**: a scene `Chunk` holds its `DisplayList` itself instead of behind a second
  `Arc`, so each new chunk a frame records costs one allocation less (a thousand fewer on the
  first frame of a 1000-row list). Cloning a `Chunk` now copies its recording, and
  `SceneVersion::from_tree` and `Scene::new` copy each picture's recording into its chunk instead
  of sharing it.

### Removed

- **`flui-layer`**: `Chunk::shared_commands` (read a chunk's recording with `Chunk::commands`) and
  `PictureLayer::from_shared` (build a picture with `PictureLayer::new`).
