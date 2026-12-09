### Changed

- **`flui-native`**: `flui_native::host::MemoryClipboard`, the headless host's clipboard, is not `Sync`: it keeps what it holds in a `RefCell` the owner thread borrows, and the headless loop holds it in an `Rc` (ADR-0327 §1).

### Removed

- **`flui-native`**: `impl NativeClipboard for Arc<C>`. A loop holds its clipboard in an `Rc<dyn NativeClipboard>`; wrap a clipboard in `Rc` to share it on the owner thread.
