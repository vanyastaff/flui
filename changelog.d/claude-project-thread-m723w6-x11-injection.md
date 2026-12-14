### Added

- A window's native recording (`native-capture`) journals each key event the window delivered, on
  every host, as a `key` row of its `window` stream beside the input method's events (ADR-0445).
  X11 keys typed through XTest and Wayland keys from the scripted compositor are held against
  checked-in recordings.

### Changed

- **`flui-protocol`** 0.44 (breaking): a native line may carry the `key` row, which an older
  client refuses, so an app speaking 0.44 refuses a client older than it.

### Fixed

- A redacting input or native recording no longer spells a typed key through its physical code:
  a character key loses its text, a dead key its accent, and both their code (`Unidentified`)
  and location; a named key, the modifiers and the time stay.
