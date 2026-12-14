### Added
- Android `PointerIcon` (API 24+) system and hidden cursor support in `AndroidWindow::set_cursor` (`window::mobile_cursor::android`), with hover deduplication on the Java main thread.
- iPadOS `UIPointerInteraction` / `UIPointerStyle` (iOS 13.4+) cursor support in `IOSWindow::set_cursor` (`window::mobile_cursor::ios`) for system default, horizontal/vertical text beams, and hidden pointers.
