### Fixed

- **`flui-native`**: on Android and the web a deletion in the middle of a password field removes
  the character before the caret. The field's mirror shows one bullet per character, and the
  deletion was attributed to the last one.
