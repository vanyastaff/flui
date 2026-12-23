### Added

- **`flui-cli`**: `flui build linux --appimage` makes an AppImage and `--flatpak` a Flatpak bundle,
  from `flui.toml` alone. `[linux] categories` names the menu sections and
  `[linux] flatpak_permissions` what the sandbox opens besides the window and the GPU.

### Changed

- **`flui-cli`**: the desktop entry a Linux build writes names the icon of `[app] icon`, which the
  build puts beside it at 128, 256 and 512 pixels, and a menu section (`Utility` unless
  `[linux] categories` says otherwise).
- **`flui-cli`**: a Linux build refuses an `[app] icon` that is not an opaque PNG of 1024x1024 pixels,
  as an iOS build does. It did not read the icon before.

### Fixed

- **`flui-cli`**: a failed command exits with the code its table gives when its message adds a
  context: `flui build` with 4 for a failed compile, and with 3 for a missing tool, Rust target,
  Android platform or environment variable (a signing password). A failed compile exited with 1, and
  a missing password, MSIX packager or `signtool` with 1 or 4.
