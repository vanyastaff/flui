### Changed

- **`flui-painting`**: `Path::from_rrect`, `Path::from_rsuperellipse` and a translated path hold
  the shape they draw: radii longer than a side are scaled to fit it (`RRect::normalized`), a
  corner zero or negative on one axis is square, and a shape whose four corners are square is a
  rectangle. `rrect_hint`, `rsuperellipse_hint` and `rect_hint` answer that shape, where they
  answered the radii the constructor was given.

### Fixed

- **`flui-engine`**: a pill given as a radius longer than its sides (`BorderRadius::pill()`) is
  drawn by one direct instance in the frame's single-sample pass and fitted to the device grid
  with its clip. It was tessellated into a four-sample pass and left where it was recorded.
- **`flui-engine`**: the clip of a pill-shaped `Material` ends where its fill ends wherever the
  widget stands. Moving its path could round the height an ulp below the two radii, and the clip
  then lost the device grid its fill kept.
- **`flui-foundation`**: `RRect::normalized` answers radii whose sums are at most the sides
  they lie on, and radii that already fit unchanged, so normalizing twice is normalizing once.
