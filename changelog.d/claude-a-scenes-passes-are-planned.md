### Changed

- **`flui-engine`**: the depth and the four-sample targets of a 3D scene hold no memory on a tile-based GPU, except
  those its translucent instances read back
  ([ADR-0542](/docs/adr/ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md)).
  On every GPU they are shared with the four-sample passes of the 2D content of that size.
- **`flui-engine`**: a 3D scene whose four samples would pass the engine's memory limit is drawn at one, and counted in
  `GpuWork::sample_downgrades`, instead of drawing past the limit.

### Fixed

- **`flui-engine`**: a frame of five or more 3D views of different sizes no longer creates their textures anew every
  frame.
