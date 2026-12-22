### Added

- **`flui-cli`**: `flui build linux --appimage` makes an AppImage and `--flatpak` a Flatpak bundle,
  from `flui.toml` alone. `[linux] categories` names the menu sections and
  `[linux] flatpak_permissions` what the sandbox opens besides the window and the GPU.

### Changed

- **`flui-cli`**: the desktop entry a Linux build writes names the icon of `[app] icon`, which the
  build puts beside it at 128, 256 and 512 pixels, and a menu section (`Utility` unless
  `[linux] categories` says otherwise).
