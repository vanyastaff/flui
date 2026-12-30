### Added

- `NativeView` holds a visual of `DirectComposition` on Windows, under FLUI's surface in the same window: a web page in WebView2, a map or a player that draws into a swap chain. It moves, turns and is clipped with the frame. `MountedNativeView::message` hands it the messages of the pointer that is over it, or was pressed on it, and asks it for the cursor.

### Fixed

- macOS: a `NativeView` that left the frame while the keyboard was on its way out of it is hidden, where it stood past the edge of the window, in sight of a screen reader.
- macOS: a refused backdrop (`set_backdrop` with glass on a system without it) leaves the window opaque.
- iOS: a frame drawn twice for a new size is presented with the rotation both times while the window holds a `NativeView`.
