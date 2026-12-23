### Added

- **`flui-cli`**: `flui perf views` names the views that build while a running app is used: how often
  each built, how often it was skipped, the time its own builds took, what asked for them, and the
  field that keeps it from being skipped when its parent builds (ADR-0448 §4).
- **`flui-protocol`**: `perf.stop` reports the same as `views`, and `perf.start` takes how many to
  report. Version 0.57.
- **`flui-view`**: `View::uncompared` says why a view is not compared with the one before it. The view
  derives write it; a hand-written `View` that overrides `should_skip_rebuild` overrides it too.

### Fixed

- **`flui-view`**: the place a view was created at is a value the derived comparison takes (it was
  taken for one nothing can compare), and so are a texture's id, a `FilterQuality`, a `NonZeroU32` and a
  `SharedSlice` of such values. **`flui-widgets`**: `IconData`, `SymbolEffect` and `Speed` are
  `ViewValue`. So `Icon`, `Texture` and `Spacer` are not built again with their parent while nothing of
  them changed.
