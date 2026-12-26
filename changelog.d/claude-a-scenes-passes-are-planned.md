### Changed

- **`flui-engine`**: the four-sample targets of a 3D scene, and the depth of a scene without translucent instances, hold
  no memory on a tile-based GPU
  ([ADR-0542](/docs/adr/ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md)).
  On every GPU they are shared with the four-sample passes of the 2D content of that size.
- **`flui-engine`**: a 3D scene whose four-sample targets would pass the engine's memory limit is drawn at one sample, and
  counted in `GpuWork::sample_downgrades`.
- **`flui-engine`**: a four-sample target or a depth that the GPU backs with no memory no longer counts toward the engine's
  memory limit, so 2D content keeps its antialiasing there under a small budget.

### Fixed

- **`flui-engine`**: a frame of five or more 3D views of different sizes, none with a translucent instance, no longer
  creates their textures anew every frame.
