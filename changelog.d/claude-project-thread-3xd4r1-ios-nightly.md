### Added

- **`flui-cli`**: `flui run` on an iOS Simulator reports `run.ios.start` with the device, the
  bundle identifier and the process `simctl` launched, as the desktop and Android runs report
  theirs.

### Fixed

- **`flui-cli`**: `flui run` and `flui build ios --simulator` no longer refuse a simulator whose
  `SIMULATOR_ARCHS` is not exactly one architecture, as the nightly runner's was. A device may
  name several: the build is for the CLI's own architecture where the device names it, else for
  the other, and only for one its runtime's `supportedArchitectures` names too where that list
  names any. A device that reports none is read from that list. The refusal that is left names
  what was read.
- **`flui-cli`**: `flui run --json` on an iOS Simulator ends with `run.stop`, on a launch and on
  a failure alike. It ended without one, which left its `run.start` open.
