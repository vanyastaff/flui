### Added

- **`flui-cli`**: `flui run --agent` takes an iOS Simulator. The app listens on a Unix socket of
  the Mac, the command stays with the app, prints what it writes to its standard output and error,
  and ends it on Ctrl-C.

### Fixed

- **`flui-cli`**: `flui run --device` starts on a Simulator that lists two architectures, as the
  ones of an Apple silicon Mac with Rosetta do, and builds the Mac's own. It refused such a
  Simulator before it built anything.
- **`flui-cli`**: `--profile dev` runs on an iOS Simulator, as it does everywhere else.
- **`flui-native`**: an application draws in the iOS Simulator again. Since wgpu 31 Metal's
  Simulator device ended the process before the first frame
  ([gfx-rs/wgpu#11504](https://github.com/gfx-rs/wgpu/issues/11504)).
- **`flui-native`**: a universal link that launches an application on iOS reaches it. UIKit
  answers nil for the URL contexts of a scene no custom-scheme link opened, and reading them ended
  the delivery of the link in a contained panic. No run has opened an application by a universal
  link yet.
