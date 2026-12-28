### Changed

- **`flui-view`**: a signal write marks its source and schedules nobody: the build drain wakes
  each reader that read before the write, before its next pop, in the order the sources were
  marked and, for one source, in the order its readers first read it. A write nobody reads asks
  for no frame, and a write costs the same for any number of readers (ADR-0549 §1).
- **`flui-view`**: the readers of one signal build in the order each first read it, where they
  built in the order of their last build; and a signal's readers build ahead of the rebuild
  handles of the same absorb.
- **`flui-view`**: a signal read inside `create_state`, `init_state`, `apply_view` or
  `did_change_dependencies` subscribes nothing, and a read inside a read of the same signal
  succeeds.
- **`flui-view`**: `dirty_count`, `pending_external_builds` and `has_pending_dependency_change`
  show a signal's readers only after the next drain's absorb; `pending_rebuild_reasons` and
  `has_dirty_elements` show them at once.
- **`flui-foundation`**: `ReaderSink::subscribe` takes the `FieldSet` the read named, and
  `FieldSet` and `FieldMask` live in `flui_foundation::read_scope` (still re-exported by
  `flui-view`).
