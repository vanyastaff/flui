### Added

- **`flui-native`**: Windows haptics now resolve Windows 11's WinRT `InputHapticsManager`
  (`IInputHapticsManagerStatics` / `IInputHapticsManager`) dynamically to drive haptic Precision
  Touchpads and haptic mice when no pen is in range, with zero static PE imports above build
  `10240`.
