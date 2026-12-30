### Added

- **`flui-protocol`**, **`flui inspect`**: the time line of a frame tells the assembly of semantics and the
  making of the scene as work of their own (`WorkKind::Semantics`, `WorkKind::Scene`), and counts what a
  layout and a paint spend on their walk as layout and paint
  ([ADR-0603](/docs/adr/ADR-0603-a-window-keeps-one-time-line-of-its-owners-work-while-a-perf-span-asks.md)).

### Changed

- **`flui-protocol`**: protocol 0.105 adds values to `WorkKind`, so an application that speaks it refuses older
  clients. A client reads a kind it does not know as `WorkKind::Unknown`.
