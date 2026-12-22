### Changed

- **`flui-native`**: on Windows the message loop waits for its next deadline on a high-resolution timer (Windows 10 1803 and later), so an animation, a caret blink or a gesture's timeout comes within about a millisecond of its time instead of at the next 15.6 ms tick of the system clock.
- **`flui-native`**: reading a pointer message keeps its buffers from one message to the next on Windows, Android and X11. A frame of two fingers with batched samples asks the heap for the frame and the samples it delivers, three allocations, where Windows made about twenty.
- **`flui-interaction`**: a move with coalesced or predicted readings is delivered along a contact's route without a copy of its history per target.

### Added

- **`flui-platform`**: `PointerMove::try_map_positions_into` converts a move into one kept from an earlier conversion, whose buffers it reuses.

### Fixed

- **`flui-native`**: on Android and the Web an input event's `EventTime` counts from the process's event epoch, as on every other host. It counted from the device's start on Android and from the page's load on the Web, so comparing it with a frame's `vsync` or with `EventTime::now()` was wrong by that difference.
