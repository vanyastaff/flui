### Changed

- `RenderGrid` searches its children's laid-out rects in a hit test when they have single-row spans, stay inside their cells and appear in row-major order, and enters O(1) children instead of scanning every child (ADR-0440).
