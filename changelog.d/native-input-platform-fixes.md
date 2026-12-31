### Fixed

- **`flui-native`**: macOS windows now cancel active contacts, trackpad gestures, and held stylus/key state when resigning key focus (`windowDidResignKey:`).
- **`flui-native`**: Web canvas hover listeners now filter `pointerenter`/`pointerleave` to `mouse` pointers so touch taps do not clear mouse hover or custom cursors.
- **`flui-native`**: iOS/iPadOS now reserves `RESERVED_POINTER` for indirect cursor input instead of Apple Pencil, preventing `PointerId` collisions and mid-scroll latch breaks.
- **`flui-native`**: Windows now restores the presentation cursor immediately when unlocking `CursorGrab::Locked` while the cursor is over the client area.
- **`flui-native`**: iOS/iPadOS now reports indirect cursor hover enter/leave transitions to `WindowDelivery`, keeping `WindowState::hovered()` accurate.
- **`flui-native`**: Wayland tablet stylus handling now resets cached pressure and tilt sensors on `ProximityOut` and `SurfaceGone`.
