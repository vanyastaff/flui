### Added

- `SubtreeCull::reaches_tested` in `flui-layer` says how many reaches a cull tested;
  `BoundaryContent::commands` gives the commands a content's chunks hold in all.

### Changed

- A partial frame's raster walk no longer tests every chunk of a boundary it enters: the tests a
  run of chunks under one parent costs grow with the logarithm of its length.
