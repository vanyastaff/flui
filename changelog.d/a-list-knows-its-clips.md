### Changed

- **`flui-painting`**: `DisplayList::damage_extent` and `volatile_extent` are cut by the clips the
  list itself records. A painter that clips to its box and fills it with a colour, and an ink wave
  larger than the shape it is clipped to, repaint their own box and not the window or the rows
  around them, and are left out of the scene when that box is out of view.
- **`flui-painting`**: a repaint compares the shaped text it draws again by the allocation it shares
  with the last one, and tells text that only moved apart by its place, without writing out the
  glyphs of either.
