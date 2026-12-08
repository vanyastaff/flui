### Changed

- **`flui-native`**: `flui_native::host::MemoryClipboard`, the headless host's clipboard, is not `Sync`: it keeps what it holds in a `RefCell` the owner thread borrows, and the headless loop holds it in an `Rc` (ADR-0327 §1).
