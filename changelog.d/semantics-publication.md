### Changed

- **`flui-semantics`**: `PlatformAccessibility::publish` takes `&TreeUpdate`: a bridge copies an
  update only for an adapter that takes it, so a window with no assistive technology attached pays
  for no copy.

### Fixed

- **`flui-native`**: a change published while a screen reader was starting could reach AccessKit
  before the tree it changes, which panics there. The bridge hands a change only to an adapter that
  holds that tree, and never answers a late screen reader with a tree the application has since
  changed.
- **`flui-native`**: on iOS, VoiceOver no longer loses the field being edited after a session that
  showed over a thousand text fields.
