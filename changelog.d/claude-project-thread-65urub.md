### Fixed

- **`flui-native`**: an input method that deletes or replaces a range ending inside a UTF-16
  surrogate pair takes the whole pair. On macOS and iOS a replacement range that split a
  pair was dropped; on Android a `deleteSurroundingText` count could leave half of an emoji in the
  field.
