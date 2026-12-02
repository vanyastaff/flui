### Fixed

- A frame with nothing to do no longer allocates: settling the flush registry
  on the owner's turn keeps a pending document's waiter in place instead of
  building a new list for it every frame.
