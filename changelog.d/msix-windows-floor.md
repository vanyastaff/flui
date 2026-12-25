### Fixed

- **`flui-cli`**: an MSIX package states as its `MinVersion` the Windows build `[platforms.windows]
  min` asks for where it is above 17763, the first that installs a package by itself, so that Windows
  refuses to install the package on an older release. It stated 10.0.17763.0 whatever `flui.toml`
  said, and the application refused at its first start instead.
- **`flui-cli`**: a release of a project `flui create` makes opens no console beside its window when
  Windows starts it. A project made before takes the fix with this first line in `src/main.rs`:
  `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`.
