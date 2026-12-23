### Added

- **`flui-driver`**: `TraceOptions::keep_captures` keeps a trace's captures while its text stays redacted, `ResultRow::withheld` and `TraceSummary::withheld` count the captures a trace left out, and `ReplayReport` says whether the trace was whole (`complete`), which command it holds no answer to (`unanswered`) and how many redacted texts it could not compare (`redacted_texts`).
- **`flui-driver`**: `trace::codegen` writes locators by role, `within`, `has` and `pick` as builders, and `to_be_checked`, `to_be_enabled` and `to_be_focused` as the assertions they were.

### Changed

- **`flui-driver`**: a trace that redacts its text (the default) keeps no capture, since a capture shows the text; `keep_text` or `keep_captures` keeps them ([ADR-0241](/docs/adr/ADR-0241-driver-trace-format.md)).
- **`flui-driver`**: `ReplayReport::matched` is true only for a complete trace that holds a command, each sent, answered and equal.

### Fixed

- **`flui-driver`**: a password pressed key by key (`Element::press_keys`, a key action) was written to a redacted trace character by character; a key that may type is redacted as text is, and named keys and shortcuts are kept.
- **`flui-driver`**: `trace::codegen` wrote a trace's app and method names into comments unescaped, so a line break in one became code of the test; it wrote a failed command as a call, a wait that was not met or that no `expect` sends as a call that passes, the redaction mark as typed text, and an element or a second window by the recorded run's handle. Each is now asserted or marked `// not generated:` with its reason. A command sent as recorded compiles whatever its size: a drag of more than some 120 moves overran the recursion limit of `json!`, and an integer past an `i32` was no valid literal.
- **`flui-driver`**: a passing run under `TraceMode::RetainOnFailure` removed the trace's whole directory, files the trace did not make included; it removes what it wrote.
- **`flui-cli`**: `flui record` emptied the named file, and wrote `index.json` over the one in `--native`'s directory, before the app accepted the recording, so a refused one destroyed the earlier recording.
