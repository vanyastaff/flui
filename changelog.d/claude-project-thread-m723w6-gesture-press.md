### Added

- **`flui-interaction`**: the details of a drag's down, start and end, of a tap of several fingers and of
  an event of a tap region carry the `press` of their contact, as a tap's do.

### Fixed

- **`flui-widgets`**: a menu opened as a drag begins or ends, by a tap of several fingers or by a
  `TapRegion` takes the pointer and the keyboard on X11 and Wayland, so a press in another application
  closes it (ADR-0536).
