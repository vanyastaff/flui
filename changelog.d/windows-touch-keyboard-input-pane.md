### Added

- **`flui-native`**: Windows `TextServices::show_keyboard` now requests the touch keyboard via
  WinRT `InputPane::TryShow` (`IInputPaneInterop::GetForWindow`) when the focused field is tapped
  again after dismissing `TabTip`.
- **`flui-system`**: `jump_list` now owns `PROPVARIANT` values through an explicit
  `OwnedPropVariant` (`PropVariantClear` in `Drop`) for forward compatibility with `windows 0.101+`.
