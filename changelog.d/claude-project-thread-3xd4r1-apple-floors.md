### Changed

- **iOS floor** (`platform-support.toml`, `flui-native`, `flui-system`, `flui-cli`): FLUI's lowest
  iOS is 15.0, up from 13.0. Xcode 26 runs no release below it, in its Simulator or on a device,
  so none below can be run for the floor's proof
  ([ADR-0244](/docs/adr/ADR-0244-os-version-floors-and-gates.md), decision 9). `flui build`
  packages the new target, an application `min` below it is refused, and a system below it is
  refused at start. The macOS floors stay where they were.

### Removed

- **`flui-native`**: the paths that served iOS 13 and 14. The display link always asks for a
  frame-rate range, and an iPad's pointer style, pointer lock and scroll types are asked without a
  version proof.
- **`flui-system`**: the iOS file dialogs' forms for a system without `UTType`. An open with
  filters no longer answers `NotOnThisDevice` for the system's age, and an export always moves the
  file.

### Fixed

- **`flui-native`**: an Apple silicon Mac that reports macOS 10.16 starts. macOS 11 to 15 report
  it to a process started with `SYSTEM_VERSION_COMPAT=1`, and the platform refused it as below the
  arm64 floor; the report now reads as an unknown version, which starts and unlocks no gate.
