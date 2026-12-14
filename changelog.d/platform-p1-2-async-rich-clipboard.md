### Added

- `flui-platform`, `flui-interaction`, `flui-app`, `flui-native`: implement ADR-0312 §7 multi-format clipboard (`ClipboardFormat`, `ClipboardAsk`, `ClipboardPayloadRead`, `ClipboardWrite::with`, `ClipboardHandle::read` with ask-keyed in-flight read sharing, `NativeClipboard::read`) across Memory/Headless, Windows (`CF_HTML`, `PNG`, custom MIME), macOS (`NSPasteboard`), iOS (`UIPasteboard`), Wayland (`wl_data_device`), and Web (`navigator.clipboard.read`/`write` + `PageClipboard`).
- `flui-native`: hand non-concealed owned X11 `CLIPBOARD` selections to `CLIPBOARD_MANAGER` via `SAVE_TARGETS` on exit.

### Changed

- `flui-native`: move `MacOSClipboard` and `IOSClipboard` off the owner thread onto a dedicated background worker (`AppleClipboardWorker`) with bounded queues so lazy pasteboard providers do not block the UI loop.
