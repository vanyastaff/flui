### Added

- **`flui check`**: a slow step names what kept its longest frame: a layout, a paint, a build or the semantics of one
  type, and not only the view that took the longest to build. `app.check` answers it as `longest` of a late step
  (protocol 0.107).
- **`flui-protocol`**: `perf::WorkParts::work_ms`.
- **`perf.read`** answers `has_more`: whether the journal holds entries after those it answered. A client that reads up to a
  moment stops there, where it asked until an answer came back empty; `flui inspect` and `perf.explain` send half the
  requests.
