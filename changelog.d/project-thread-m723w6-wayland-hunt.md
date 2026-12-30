### Fixed

- On Wayland, Ctrl, Shift or Alt held over a window the keyboard is not in reaches its clicks and
  scrolls, where the compositor tells the window of it (`wl_keyboard.modifiers` with no `enter`):
  Ctrl and the wheel zoom an `InteractiveViewer` of a window in the background.
