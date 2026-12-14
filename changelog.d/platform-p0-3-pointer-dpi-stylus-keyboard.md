### Added

- Translate macOS AppKit tablet proximity and point events (`NSEventType::TabletProximity`, `NSEventType::TabletPoint`, and mouse events with `NSEventSubtype::TabletPoint`) into `PointerKind::Pen` with tip/eraser tool tracking, pressure, tilt, twist, and tangential pressure, and advertise native pen capability on macOS.
- Translate iOS/iPadOS hardware keyboard presses (`pressesBegan:withEvent:`, `pressesEnded:withEvent:`, `pressesCancelled:withEvent:`) via USB HID Usage Page 0x07 (`UIKeyboardHIDUsage`) and `UIKeyModifierFlags` into W3C `KeyEvent`s.
- Detect the browser's host operating system from `navigator` (`userAgentData.platform`, `navigator.platform`, `userAgent`, and `maxTouchPoints`) in the Web runner so `PlatformConvention` and gesture presets match the client OS (including macOS `Cmd` chords and iPadOS desktop-mode Safari).

### Fixed

- Store Win32 `CursorGrab::Locked` anchor coordinates in logical client units and re-clip in `WindowContext::change_dpi` so `WM_DPICHANGED` scales the lock pixel proportionally without rounding drift even when no `WM_MOVE`/`WM_SIZE` fires.
