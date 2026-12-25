### Added

- **`flui-cli`**: `flui mcp --traces <dir>` keeps a trace of what a model does in the app, one for each
  connection, and `flui drive trace codegen` writes it as a Rust test. `--keep-text` and
  `--keep-captures` keep the app's text and the screenshots in it.
- **`flui-driver`**: `mcp::Grant::traces` asks a server for them.

### Changed

- **`flui-driver`**: `mcp::Host` has a method more, `kept`, which hears what came of each trace.
- **`flui-driver`**: `trace::codegen` leaves out the reading of the tree an act was asked for with
  (`snapshot`), so an act a model made is a statement of the test and no comment.
- **`flui-driver`**: `trace::GapReason::EvidenceBudget` is `EvidenceLost`, since it also counts a capture that could
  not be read or written. A trace that says `evidence_budget` still reads.

### Fixed

- **`flui-driver`**: a trace starts in an app with several windows, whose first window's UI runtime it
  records, and in one with none, without a recording. `Driver::start_trace` was refused in both.
- **`flui-driver`**: `Driver::call_with_payload` and `call_value` keep a screenshot in the trace, or
  count it where the trace keeps none, so `flui drive session start --keep-captures` does what it says.
