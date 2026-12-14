### Added

- A window's native recording (`native-capture`) journals each key event the window delivered, on
  every host, as a `key` row of its `window` stream beside the input method's events (ADR-0445).
  X11 keys typed through XTest and Wayland keys from the scripted compositor are held against
  checked-in recordings.

### Changed

- **`flui-protocol`** 0.44 (breaking): a native line may carry the `key` row, which an older
  client refuses, so an app speaking 0.44 refuses a client older than it.
- A redacting input recording marks every dead key redacted, `Dead(None)` from the web included,
  so its replay now stops at a dead key it used to replay.
- A window's native recording journals an input method event when the window hands it to the
  handler, not when the platform hands it over: one queued behind a close is no longer journalled.

### Fixed

- A redacting input or native recording no longer spells a typed key through its physical code:
  a character key loses its text, a dead key its accent, and both of them, an input method's
  `Process` key and an `Unidentified` key lose their code (to `Unidentified`) and location; any
  other named key, the modifiers and the time stay.
