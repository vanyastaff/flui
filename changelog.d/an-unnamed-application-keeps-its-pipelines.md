### Fixed

- **`flui-app`**: a desktop application with neither an identifier nor `AppConfig::storage_dir` compiled its shaders
  again at each launch under Direct3D 12 and Vulkan, on Windows for over half a minute of processor time. The engine
  now keeps the compiled code in a directory such applications share, `dev.flui.unnamed` under the user's local data
  ([ADR-0305](/docs/adr/ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)).
