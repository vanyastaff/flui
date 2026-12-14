### Changed

- **`flui-native`**: iOS accessibility runs on `accesskit_ios` 0.3.0. VoiceOver hit-tests through
  `accessibilityHitTest:withEvent:`, which iOS 27 asks in place of the one-argument form, and only
  lands on accessibility elements; the children of a focusable container reach VoiceOver; an
  editable text input answers `UITextInput` from its published text.
