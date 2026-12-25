### Changed

- **Inherited reads cost less memory** (`flui-view`): every control over the ADR-0322 node mounts
  with fewer bytes and allocations; the counts are in
  [`raw_button_over_text.toml`](/crates/flui-widgets/perf/baseline/raw_button_over_text.toml)
  and the Material and Cupertino `perf/baseline/` files.
