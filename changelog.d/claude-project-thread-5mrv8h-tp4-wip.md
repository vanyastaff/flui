### Added

- **A secondary tap in scenario tests** (`flui-testing`): `Tester::secondary_tap` and
  `try_secondary_tap` tap with the secondary button, a right click that reaches an element's
  secondary-tap recognizers, as Flutter's `tap(finder, buttons: kSecondaryButton)` does. It has
  no semantic form, so a policy that requires the semantic path refuses it.
