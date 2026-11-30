### Changed

- Removing an element or render subtree, as a list does for each item it scrolls off, reuses the
  walk's buffers instead of allocating a list per node: a screen-a-frame scroll of a long list
  allocates about a fifth less per step.
