### Changed

- A render node holds up to two child ids inline, so mounting a leaf, a
  single-child or a two-child render object asks the heap for no child list
  (a first frame of 1 000 rows: 1 000 fewer allocations).
