### Changed

- Attaching a render node allocates nothing of its own: the dirty marks its
  `LocalRenderInvalidationHandle` retains live in the pipeline owner's table,
  one 16-byte entry per render-tree slot, instead of a reference-counted record
  per attachment. The table asks the heap only to grow to a slot index it has
  not reached yet.
