### Added

- **`flui-cli`**: `flui test --json` names each test that ended with its outcome (`test.case`),
  carries what a failed one printed (`test.failure`), and counts them in `test.done`. The rest of
  the output, a compiler's diagnostics among it, goes to standard error.

### Changed

- **`flui-cli`**: `flui test` runs every test target, past one that fails, so a run names every
  failed test.

### Fixed

- **`flui-cli`**: a project created by a CLI built from the repository between releases depends on
  `main`; it depended on a release tag that does not exist and never compiled.
- **`flui-cli`**: `flui create` under a Rust older than FLUI builds with names the version needed
  and the `rustup` command, instead of cargo's refusal of each crate, and a project that does not
  compile is no longer announced as created successfully.
- **`flui-cli`**: `flui doctor` shows Java's version where the JVM first prints the options it
  picked up.
- **`flui-cli`**: `flui run` ended with `SIGTERM` stops the application it started and exits 130; it
  left the application running. `flui record` closes its recording the same way.
