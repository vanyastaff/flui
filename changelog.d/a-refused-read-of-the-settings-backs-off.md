### Fixed

- **`flui-native`**: on Windows a refused read of the system's settings is asked again on the same bounded schedule as on the other systems, so it no longer wakes the application ten times a second while no window reads the answer.
- **`flui-native`**: a display list read before the newest change is never published over the list read after it.
- **`flui-native`**: a signal that reaches the application's thread on Wayland no longer puts off its next timer.
- **`flui-system`**: `GlobalShortcuts` ends as unavailable where the desktop portal never answers that it created a session, instead of waiting for ever.
