### Fixed

- **`flui-view`**: a `Persisted` document that reloads a file put back as it was, by a restored backup
  or a deleted file, writes its next edit. The edit failed with `StorageError::Conflict` and the
  document stayed unsaved until it was opened again.
- **`flui-engine`**: a repeated image draws whatever way its edges round. One centred or end-aligned in
  a box as wide as a whole number of repeats could vanish at some widths and positions.
