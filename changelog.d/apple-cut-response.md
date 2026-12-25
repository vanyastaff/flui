### Fixed

- **`flui-native`**: on macOS and iOS a response whose connection ends inside its body fails with
  `HttpError::Protocol` whichever comes first, the task's end or its metrics (#4384).
