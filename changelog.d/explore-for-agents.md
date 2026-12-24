### Added

- **`flui-cli`**: a `flui run --agent` that rebuilds on saves explores its app on this desktop for a client:
  `app_explore` of `flui mcp`, or `flui drive app explore`. It builds the sources as they are, uses processes
  of its own as nobody planned to, and answers with what breaks, the fewest steps to it and a Rust test that
  takes them.
- **`flui-protocol`**: `app.explore`, protocol 0.70: `explore::ExploreParams` and `explore::ExploreReport`.
- **`flui-driver`**: `Explore::shortening_for`, for how long a failure is shortened at most.
