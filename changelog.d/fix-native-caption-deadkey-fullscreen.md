### Fixed

- **`flui-native`**: on Windows with `WindowFrame::AppTitleBar`, caption buttons (`Minimize`,
  `Maximize`, `Close`) now win over the top resize band in `WM_NCHITTEST` so their top edge stays
  clickable ([ADR-0286](/docs/adr/ADR-0286-window-chrome-regions-answer-the-system-hit-test.md)).
- **`flui-native`**: on macOS, `doCommandBySelector:` no longer delivers `Return` or `NumpadEnter`
  when that key press began while marked text was active and ended a dead-key composition.
- **`flui-native`**: on Wayland, opening a window in `WindowMode::Fullscreen` with an explicit
  `WindowOptions::position` now passes the matching `wl_output` to `xdg_toplevel.set_fullscreen`.
