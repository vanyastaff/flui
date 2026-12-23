### Fixed

- **`flui-native`**: on Windows a double click is still counted as one when a system setting other
  than the double-click time and area changes between its clicks.
- **`flui-runtime`**: a recording of the native layer that starts late in a session no longer begins
  with a gap because the click settings, the preferences, the displays or a window's state were sent
  often before it: it begins with the last of each.
