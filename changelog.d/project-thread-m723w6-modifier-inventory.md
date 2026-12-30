### Added

- Key events, and pointer events but on iOS and iPadOS, report the locks and modifiers each system
  states: Caps Lock, Num Lock and Scroll Lock on Windows, Caps Lock on macOS, iOS and iPadOS, and
  Scroll Lock, Fn and Sym on Android, beside the ones already reported on Linux and the Web. A
  shortcut matches with a lock on as it does without; code that compares `KeyEvent::modifiers` or
  asks whether they are empty takes `Modifiers::without_locks` first. What no system states, and
  what one states ambiguously (AltGr on Windows and Android, Fn on a Mac), is in the keyboard row
  of `docs/platform-parity.md`.
