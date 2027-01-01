### Added

- **`flui-view`**: `ctx.computed(|s| ..)` works a value out from signals, model fields and other
  computed values. It is worked out when it is read, and its readers are rebuilt only when the
  result differs
  ([ADR-0640](/docs/adr/ADR-0640-a-value-worked-out-from-others-wakes-its-readers-only-when-it-changed.md)).
- **`flui-view`**: `ctx.selected_key(..)` holds which one of many keyed rows is selected. A row asks
  `selected.is(ctx, &key)`, and a change of the selection rebuilds about one row in 32 in place of
  every row.
- **`flui-widgets`**: `SignalBuilder` builds its child in an element of its own, so a signal read
  there rebuilds nothing around it.
- **`flui-view`**: `ReadSignal::peek` reads in a callback, and `ReadSignal` and `SelectedKey` are in
  the prelude.
