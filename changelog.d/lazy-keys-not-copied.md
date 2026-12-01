### Changed

- A lazy list's reconcile no longer copies the key of every keyed item it holds:
  it reads each key from the item's element where it compares it, and keeps
  only the key's hash for the pass.
