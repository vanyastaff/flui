### Fixed

- **`flui-app`**: a desktop application with neither an identifier nor `AppConfig::storage_dir` compiled every shader
  again at each launch, on Windows some 43 s of processor time over four threads. The engine now keeps the compiled
  code in a directory such applications share, `dev.flui.unnamed` under the user's local data
  ([ADR-0305](/docs/adr/ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)).
