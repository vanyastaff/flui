### Added

- **`flui`**: `flui::platform::http::HttpCapability` and `flui::platform::launch::LauncherCapability`,
  the names an application asks the client and the launcher by.

### Fixed

- **`flui-painting`**: on Android a text in Han, kana, Hangul, Arabic, Hebrew, Devanagari, Thai or
  emoji draws in the system's fonts; it was drawn as empty boxes.
- **`flui-native`**: on Android a key of a hardware keyboard or a scanner that the input method
  declines while it composes a word reaches the field when it types, deletes or moves the caret; the
  letter, Backspace, arrow or Enter was lost.
- **`flui-native`**: on Android TalkBack's frame is shown around the node it reads, and a node that
  takes a press is clickable to services that read no list of actions.
- **`flui-cli`**: an Android application's dialogs and its window before the first frame follow the
  device's dark mode.
- **`flui-native`**: the crate builds on Windows, Android, macOS and iOS without the `http` feature.
- **`flui-native`**: on Android an application follows the first of the user's languages also where the
  system has no resources in it, as with Arabic on a Galaxy S21; it took the next one.
- **`flui-cli`**: `flui build android` on Windows packages an application that declares languages;
  `aapt2` refused the path of their list.
