### Changed

- **`flui-engine`**: the four-sample targets of a 3D scene, and the depth of a scene without translucent instances, hold
  no memory on a tile-based GPU
  ([ADR-0542](/docs/adr/ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md)).
  On every GPU the four-sample colour is the one the 2D content of that size draws through.
- **`flui-engine`**: a 3D scene whose four-sample targets would pass the engine's memory limit is drawn at one sample, and
  counted in `GpuWork::sample_downgrades`.

### Fixed

- **`flui-engine`**: a frame of five or more 3D views of different sizes, none with a translucent instance, no longer
  creates their textures anew every frame.
