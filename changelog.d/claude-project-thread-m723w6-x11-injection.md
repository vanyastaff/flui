### Added

- A window's native recording (`native-capture`) journals each key event the window delivered, on
  every host, as a `key` row of its `window` stream beside the input method's events; a
  redacting capture replaces a typed character's text and keeps its code, modifiers and time
  (ADR-0445). X11 keys typed through XTest and Wayland keys from the scripted compositor are held
  against checked-in recordings.

### Changed

- **`flui-protocol`** 0.44 (breaking): a native line may carry the `key` row, which an older
  client refuses, so an app speaking 0.44 refuses a client older than it.
