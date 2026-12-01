### Changed

- Attaching a render node no longer allocates: the dirty marks its
  `LocalRenderInvalidationHandle` retains live in the pipeline owner's table,
  one entry per render-tree slot, instead of a reference-counted record per
  attachment.
