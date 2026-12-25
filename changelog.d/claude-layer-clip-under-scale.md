### Fixed

- **`flui-layer`**: a clip that cuts what it holds under a turn keeps the pixels it shares with that at every
  scale above, a thumbnail or a browser window zoomed out included. The cull left out a pixel beside the corner of the
  cut, and moving the node or changing an effect above it left that pixel stale.

### Changed

- **`flui-layer`**: a partial frame grows the damage of what stands under a turn that scales both axes alike by half a
  pixel on each side, where it grew it by up to two. An uneven scale or a shear needs more, by as much as they differ.
