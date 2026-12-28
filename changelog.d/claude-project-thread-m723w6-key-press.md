### Added

- **`flui-platform`**: `KeyEvent::press` names the press a key change belongs to, the same from the
  key-down to its release, as a pointer event does.

### Fixed

- **`flui-native`**: a menu opened by a key takes the pointer and the keyboard on X11 and Wayland, as one
  opened by a click does, so a press in another application closes it (ADR-0536).
