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
- **`flui-view`**: an inherited lookup is an edge of the reactive graph's ledger, where an
  element that publishes is a source: a provider that changed marks its source, and the drain
  wakes its readers before its next pop, with `did_change_dependencies` pending, where it queued
  them at the change. `dirty_count` and `has_pending_dependency_change` show them only after
  that absorb (ADR-0549 §1, §3).
- **`flui-view`**: what a `create_state` or `init_state` that panicked looked up stays a hook's
  lookup until its element is deactivated, so the state made in its place is told of a change.
- **`flui-view`**: `#[derive(InheritedData)]` is `#[derive(Observable)]`: each `FIELD_<NAME>` is a
  `&'static FieldOf<Self, T>` in place of a `FieldMask<Self>`, and `field_mask_diff` is
  `Observable::changed_fields`. `depend_on_field(field, f)` hands `f` the field alone, and
  `depend_on_fields(f)` hands it a `Fields` whose `get` records each field it reads, in place of a
  mask beside a closure over the whole value; `MediaQuery::depend_on_fields` and
  `Theme::depend_on_fields` follow. No form reads a field without naming it: the empty mask,
  which followed every field, has no successor, and `depend_on` reads the whole value (ADR-0549
  §3).

### Added

- **`flui-view`**: a model, one source whose fields are its bits (ADR-0549 §2): `ctx.model(value)`
  and `Reactive::{model, try_model, model_owned_by, try_model_owned_by}` make a `Model<M>` of an
  `#[derive(Observable)]` type. `Field::get` and `Model::read` depend on the fields they read;
  `FieldWriteExt` marks one field, `ModelWriteExt::update` the fields its `ModelWrite` lent mutably,
  and `ModelWriteExt::set_if_changed` the fields `changed_fields` names. `ReadSignal<T>` reads a
  signal or a field and has no write. `Model`, `Field` and `ReadSignal` are `ViewValue`,
  compared by slot and field, and `!Send`; `ModelSender` crosses a thread.
