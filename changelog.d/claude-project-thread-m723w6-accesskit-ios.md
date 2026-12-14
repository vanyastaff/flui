### Changed

- **`flui-native`**: iOS accessibility runs on `accesskit_ios` 0.3.0. A window's view also answers
  `accessibilityHitTest:withEvent:`, the only hit test VoiceOver asks on iOS 27, and a hit lands
  only on accessibility elements; the children of a focusable container reach VoiceOver; an
  editable text input answers `UITextInput` from its published text.
