### Changed

- **`flui-layer`**: a scene `Chunk` holds its `DisplayList` itself instead of behind a second
  `Arc`, so each new chunk a frame records costs one allocation less (about a thousand on the
  first frame of a 1000-row list). `SceneVersion::from_tree` and `Scene::new` copy each
  picture's recording into its chunk instead of sharing it.

### Removed

- **`flui-layer`**: `Chunk::shared_commands`. Read a chunk's recording with `Chunk::commands`.
