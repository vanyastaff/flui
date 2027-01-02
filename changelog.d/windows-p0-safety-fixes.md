### Fixed

- **`flui-system`**: Fixed a use-after-free on panic and potential double-free in the Windows
  taskbar subclass procedure (`taskbar.rs`), and hardened `comctl32.dll` dynamic loading in
  `message_box.rs` with `LOAD_LIBRARY_SEARCH_SYSTEM32` to block DLL planting.
- **`flui-native`**: Null-checked `lParam` in `WM_WINDOWPOSCHANGING`, `WM_GETMINMAXINFO` and
  `WM_NCCALCSIZE` (`window/windows/proc.rs`), and bounded registry string allocations to 64 KiB in
  `associations/registry.rs`.
