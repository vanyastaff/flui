### Added

- `WindowHandle::hide` and `show` on Wayland: a hidden window leaves the screen, the taskbar and the window switcher, keeps its state and gives back the memory of its swap chain; shown again, it has the title, limits, icon, frame, mode and owner it was given before or while it was hidden.
- `ExecutorHandle::release` takes a slot's surface from the raster thread and waits until the thread let go of it, as `detach` does for a slot; `SlotStatus::pending_releases` counts the releases not carried out yet.

### Fixed

- A Wayland window that is not resizable keeps its own size as its limits while it is maximized or fullscreen, and is not held to the size the compositor gave it.
- A Wayland window opened with `WindowOptions::visible(false)` stays hidden until it is shown; it used to appear with its first frame.
