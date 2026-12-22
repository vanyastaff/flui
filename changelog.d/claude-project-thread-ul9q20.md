### Added

- **`flui-cli`**: `flui build android --aab` makes the app bundle Google Play takes, beside the
  APK and signed with the same key, with no Gradle and no `bundletool` in the project. A project
  with a `gradlew` gets it from Gradle's bundle task.
- **`flui-cli`**: `flui build android --abi <ABI>` picks the ABIs a package is built for, repeated
  for several; without it a build stays 64-bit ARM alone.

### Fixed

- **`flui-cli`**: an Android application whose `display_name` starts with `?` or `@`, or holds a
  backslash, is shown by that name; `aapt2` read it as a resource reference and refused the build,
  or as an escape.
- **`flui-native`**: on Android the accessibility tree is built as soon as a service is enabled. It
  was built only after a service's first question, whose answer was an empty window, so a reader
  that asks once and leaves, as `uiautomator dump` does, could miss an application's widgets.
