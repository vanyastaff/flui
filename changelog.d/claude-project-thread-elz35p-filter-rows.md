### Changed

- **`flui-view`**: a rebuild of keyed children hashes each key once, to index the old children and
  to look each new one up. The `flui.tree.reconcile` events and their key hashes are built only
  while a subscriber listens (`flui_view::tree::reconcile_event::enabled`), and a candidate child is
  matched by `ViewKey::key_eq` without hashing both keys first. Filtering 3 000 keyed rows to half
  takes 12 000 hashes before and 4 498 after.
