### Added

- `flui::testing::scenario`: `TestPlatform::accessibility_tree` is the accessibility tree the window
  published, and `accessibility_action` asks one of its nodes for an action and answers what came of
  it. `back_gesture` plays a report of a predictive Back, and `text_field_status` is what the platform
  was told of the field that takes input.

### Fixed

- **`flui-material`**: a tappable `OpenContainer` opens from the keyboard and is one button for
  assistive technology. It was a named button that took no focus around an unnamed one that did.
