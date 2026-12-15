### Changed

- **Apple floors** (`platform-support.toml`, `flui-native`, `flui-system`, `flui-cli`): FLUI's
  lowest iOS is 15.0 and its lowest macOS 11.0 on both architectures, up from iOS 13.0 and
  macOS 10.13 on Intel. An Apple floor is now inside the deployment range Apple lists for the
  Xcode FLUI builds with, Xcode 26
  ([ADR-0450](/docs/adr/ADR-0450-an-apple-floor-is-inside-the-deployment-range-of-the-builds-xcode.md)).
  `flui build` packages the new targets, an application `min` below them is refused, and a system
  below them is refused at start. `platform-support.toml` states the macOS floor as one `version`
  and the Xcode under `[apple]`.

### Removed

- **`flui-native`**: the paths that served iOS 13 and 14 and macOS 10.13 to 10.15. The display
  link always asks for a frame-rate range, an iPad's pointer style, pointer lock and scroll types
  are asked without a version proof, and a Mac's potential dynamic-range headroom is always read.
- **`flui-system`**: the file dialogs' forms for systems without `UTType`. A macOS panel no longer
  falls back to allowed file types, and an iOS open with filters no longer answers
  `NotOnThisDevice` for the system's age; an iOS export always moves the file.
- **`flui-driver`**: `MacosVersion::has_privacy_preflight` and `lane::macos::version::PRIVACY_PREFLIGHT`.
  The macOS lane always asks the system's privacy preflights.

### Fixed

- **`flui-native`**: a Mac that reports macOS 10.16 starts. macOS 11 and later report it to a
  process started with `SYSTEM_VERSION_COMPAT=1`, and the platform refused it as below the floor.
