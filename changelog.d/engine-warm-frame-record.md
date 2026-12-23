### Changed

- `flui-engine`: a frame whose layers did not change is recorded with 38% fewer instructions (64
  clipped layers under transforms of their own): the memory budget is checked between layers without
  building a report, and an equal clip is found in its segment's table by its place first.
