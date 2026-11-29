### Added

- `flui run` warns once for each `static` or `thread_local!` the worker crate of a hot-reload
  project declares: each reload starts it over (ADR-0394 §5).
