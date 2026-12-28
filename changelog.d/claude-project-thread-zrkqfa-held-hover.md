### Fixed

- **`flui-runtime`**: a pointer that leaves the window before the first frame no longer drops the
  hover held for a popup of it; the frame that paints the regions the pointer left is asked for
  though one of them panics; a window that has begun closing hears no leave.
