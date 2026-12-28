### Fixed

- **`flui-widgets`**: an `Actions` under another follows it when only the outer one is built again: its
  keys ran the actions of the build before, and a selection menu opened then closed after a frame.
