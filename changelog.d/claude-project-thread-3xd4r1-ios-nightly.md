### Added

- **`flui-cli`**: `flui run` on an iOS Simulator reports `run.ios.start` with the device, the
  bundle identifier and the process `simctl` launched, as the desktop and Android runs report
  theirs.

### Fixed

- **`flui-cli`**: `flui run` and `flui build ios --simulator` no longer refuse a simulator whose
  `SIMULATOR_ARCHS` is not exactly one architecture, as the nightly runner's was. A device may
  name several: the build is for the CLI's own architecture where the device names it, else for
  the other, and a device that reports none is read from its runtime's `supportedArchitectures`.
  The refusal that is left names what was read.
