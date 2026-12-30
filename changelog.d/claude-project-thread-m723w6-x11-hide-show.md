### Fixed

- On X11 a window hidden and shown again keeps its mode (maximized, full screen), its level and its place, and a hidden window, or one the server has yet to map, takes `SetMode`, `SetLevel`, `SetPosition` and `SetSize`.
- On X11 a window that opens maximized or full screen with a place of its own returns to that place and size in normal mode under GNOME's Mutter, Xfwm and IceWM, and Mutter opens it maximized.
