### Fixed

- **Windows**: F13 to F24, the media, volume, browser and launch keys, and the other keys that type
  nothing are named (`NamedKey::F13`, `NamedKey::MediaPlayPause`), so a shortcut on one fires.
- **Windows**: a Control or Alt chord on a punctuation key is named by the keyboard layout, as on X11
  and Wayland: `Ctrl++` on a German layout is "+", not the "=" of a US one, and `Ctrl+Shift+=` on a US
  layout is "+".
