### Added

- **`flui-material`**: `InkWell::ink_over_child` draws the state layer and the waves over the child,
  for a photo or a filled card that would cover them.

### Changed

- **`flui-material`**: an `InkWell`, and every control made of one, mounts one element and one render
  object fewer: its interactive node paints its ink
  ([ADR-0593](/docs/adr/ADR-0593-a-well-owns-its-ink-and-its-interactive-node-paints-it.md)).
