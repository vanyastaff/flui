### Changed

- **`flui-view`**: a rebuild of keyed children hashes each key once, to index an old child or to
  look a new one up. The key hashes of the `flui.tree.reconcile` events are computed only while a
  subscriber takes them, and a child is matched by `ViewKey::key_eq` without hashing both keys
  first. Filtering 3 000 keyed rows to half computes 4 498 key hashes instead of 12 000.
