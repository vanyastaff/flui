### Changed

- **`flui-semantics`**: `PlatformAccessibility::publish` takes `&TreeUpdate`: a bridge copies an
  update only for an adapter that takes it, so an application whose last screen reader left pays
  for no copy.

### Fixed

- **`flui-native`**: a change published while a screen reader was starting could reach AccessKit
  before the tree it changes, which panics there. The bridge hands a change only to an adapter that
  holds that tree, and answers a late screen reader with the application as the last change left it.
- **`flui-native`**: on iOS, VoiceOver no longer loses the field being edited after a session that
  showed over a thousand text fields.
