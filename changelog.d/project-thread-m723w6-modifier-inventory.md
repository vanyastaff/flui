### Added

- Key and pointer events report the locks and modifiers each system states: Caps Lock, Num Lock
  and Scroll Lock on Windows, Caps Lock on macOS, iOS and iPadOS, and Scroll Lock, Fn and Sym on
  Android, beside the ones already reported on Linux and the Web. A shortcut matches with a lock on
  as it does without. What no system states, and what one states ambiguously (AltGr on Windows and
  Android, Fn on a Mac), is in the keyboard row of `docs/platform-parity.md`.
