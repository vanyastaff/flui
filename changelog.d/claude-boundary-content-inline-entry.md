### Changed

- **`flui-layer`**: a repaint boundary whose content records one paint run keeps that entry
  inline, so the first frame of a tree of such boundaries asks the heap for one allocation less
  per boundary (`first_frame_1000_rows`: 6483 to 5482 allocations).
