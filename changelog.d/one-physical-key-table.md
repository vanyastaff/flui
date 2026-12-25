### Fixed

- **`flui-native`**: Num Lock on Linux is `Code::NumLock`, not `Code::Pause`, and Num Lock sits on
  the keypad (`Location::Numpad`) on Linux and Android.
- **`flui-native`**: a hardware key on Android is named by where it is (`KeyEvent.code`), from the
  kernel's scan code: under a layout that moves key codes, as the French and German ones do, the key
  at Q was `KeyA` and Y and Z traded places.
- **`flui-native`**: on an ISO Apple keyboard the key beside 1 is `Code::Backquote` and the one
  beside the left Shift `Code::IntlBackslash` on macOS, as on every other system: they had each
  other's code.
- **`flui-native`**: the 한/영 and 한자 keys of a Korean keyboard on Windows are `Lang1` and `Lang2`,
  and a key a program sends by its virtual key alone has the `code` the layout gives it.
- **`flui-native`**: more physical keys have a `code` on each system: Undo, Cut,
  Copy, Paste, Help, Eject, Sleep and Wake Up on Windows; the separate media keys, the microphone's
  and the privacy screen's on Linux; the keys of Japanese and workstation keyboards on iOS, whose
  英数 and かな keys now name themselves (`Eisu`, `KanaMode`) as on macOS, and the key at Num Lock is
  `Clear`.

### Changed

- **`flui-native`**: the Katakana and Hiragana keys of a Japanese keyboard on Linux are `Code::Lang3`
  and `Code::Lang4`, as the W3C registry has them, where they were `Code::Katakana` and
  `Code::Hiragana`.
