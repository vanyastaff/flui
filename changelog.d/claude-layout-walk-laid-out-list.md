### Changed

- **`flui-rendering`**: the list a layout walk records its laid-out repaint boundaries into is
  kept by the pipeline owner between walks and given back empty, so a steady relayout inside a
  boundary allocates nothing (`layout_change_small`: 0 allocations over 8 frames where it took
  8), and every frame that lays out a boundary allocates one less.
