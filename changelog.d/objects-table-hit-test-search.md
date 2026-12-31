### Changed

- `RenderTable` searches its cells' laid-out rects in a hit test, from the rows about the position, and enters O(1) cells instead of scanning every cell (ADR-0440).
