### Added

- **A secondary tap in scenario tests** (`flui-testing`): `Tester::secondary_tap` and
  `try_secondary_tap` press with the secondary button, as a right click does, so a test opens a
  context menu the way a user does.

### Changed

- **A secondary tap on the semantic path opens the context menu** (`flui-protocol`,
  `flui-runtime`, `flui-driver`): `gestures::tap_action` maps the secondary button to
  `show_context_menu`, so a tap with it that must go through semantics performs that action on
  its target instead of being refused as a gesture with no semantics action; a middle, back or
  forward tap still has none.
