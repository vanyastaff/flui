### Fixed

- **`flui-native`**: a window the application left open on Windows closes when the platform's loop
  ends, as on macOS and Linux. It stayed on the screen, and a second loop on the same thread went on
  painting it.
