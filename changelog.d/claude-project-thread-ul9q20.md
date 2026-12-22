### Added

- **`flui-cli`**: `flui build android --aab` makes the app bundle Google Play takes, beside the
  APK and signed with the same key, with no Gradle and no `bundletool` in the project. A project
  with a `gradlew` gets it from Gradle's bundle task.
- **`flui-cli`**: `flui build android --abi <ABI>` picks the ABIs a package is built for, repeated
  for several; without it a build stays 64-bit ARM alone.
