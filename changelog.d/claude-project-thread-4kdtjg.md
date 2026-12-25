### Changed

- **`flui-native`**: `NativeClipboard::read` has no default body: a host answers a read by format itself instead of refusing it by omission.
- **`flui-native`**: a Windows window answers UI Automation from a hook of FLUI's window class (`accesskit_windows::Adapter`) and subclasses its window procedure no more.
- **`flui-platform`**: `HttpRequest::admit_head` refuses an answer whose head declares a body past the limit of the request; the hosts that send through `ureq` and through the `fetch` of the page share it.

### Fixed

- **`flui-native`**: a screen reader started again on Windows after the last one stopped gets a tree that follows the window. Its adapter had been asked once and never asked again, so the reader was given the last tree of the reader before it.
- **`flui-native`**: X11 answers the text of `ClipboardHandle::read`, which answered an empty clipboard while the clipboard held text.
- **`flui-native`**: a Wayland clipboard read by format stops at the limit of the read and answers `TooLarge`; it buffered whatever the other application sent.
- **`flui-native`**: the macOS and iOS clipboard takes one write larger than its queue's bound when nothing else waits; it refused the write each time it was made.
- **`flui-native`**: a Windows window the user maximizes or restores is never reported with its new rectangle and its old mode, which a remembered placement could store.
- **`flui-native`**: the X11 event loop waits for a deadline to the nanosecond. It rounded the wait up to a millisecond, so a frame of a display above 120 Hz was asked for late.
- **`flui-native`**: a `HEAD` request, and an answer without a body (204, 304), no longer fails `TooLarge` for the length of the resource it names.
- **`flui-native`**: on Wayland, text the input method sent for the field that lost focus no longer lands in the field that took it.
- **`flui-native`**: on Android, the keyboard's Done or Next pressed in one field no longer submits the field that took focus before the action was heard.
- **`flui-app`**: `--flui-unregister-associations` removes a Windows application's registered schemes and file types only as its one argument, so a link another program passes on cannot carry it.
