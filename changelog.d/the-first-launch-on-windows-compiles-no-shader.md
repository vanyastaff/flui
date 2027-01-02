### Changed

- **`flui-engine`**: the first launch of an application on Direct3D 12 compiles none of the engine's own shaders. Their
  bytecode is built into an application for Windows, 0.3 MB of it, so a first launch starts as fast as the ones after
  it ([ADR-0646](/docs/adr/ADR-0646-the-engine-ships-the-direct3d-bytecode-of-its-own-shaders.md)).
