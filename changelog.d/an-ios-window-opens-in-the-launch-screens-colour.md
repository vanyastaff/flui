### Added

- **`flui-material`**: `ButtonStyle::alignment`, where a button larger than its label holds it.
- **`flui-sdk`**: `painting::AlignmentGeometry`.

### Fixed

- **`flui-material`**: the label of `ElevatedButton`, `FilledButton`, `OutlinedButton`, `TextButton` and `IconButton`
  sits in the middle of a button larger than it, not at its top left.
- **`flui-native`**: an iOS window has the launch screen's colour, light or dark, until its first frame, where it was
  black.
- **`flui-native`**: an iOS window draws a new size as it is laid out, not at the display's next tick, which in the first
  rotation after a launch comes half a second later.
- **`flui-native`**: UIKit no longer logs at each launch that it does not find `FluiSceneDelegate`.
