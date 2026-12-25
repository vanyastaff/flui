### Added

- `LifecycleContext::windows`, `Windows`, `OpenWindow`, `OpenState`, `OpenError`, `OpenChanged` and `NewWindow` in `flui-view`: a widget opens a window in a UI runtime of its own and owns it from the call (ADR-0446). Dropping the `OpenWindow` cancels an open that has not begun installing, asks one that has to close once it is open, and asks an open window to close, each through the window's close guard and close-request handler; `close_now` closes without asking and `detach` hands the window to the loop. At most 64 windows are opening or open.
