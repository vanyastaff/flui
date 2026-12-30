### Fixed

- On X11 a window the user cannot resize takes the size its application asks for with `WindowCommand::SetSize` and is held at that size, enters maximized and full screen, and returns from them to its own size instead of the screen's.
- On X11 `SetMode` brings a minimized window back under a window manager that keeps it mapped while it is minimized (GNOME's Mutter).
- On X11 the proportion a window keeps is measured on the whole window where it has a resize step and a minimum size too.
