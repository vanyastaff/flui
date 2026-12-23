### Added

- **`flui-driver`**: `TraceOptions::keep_captures` keeps a trace's captures while its text stays redacted, `ResultRow::withheld` and `TraceSummary::withheld` count the captures a trace left out, and `ReplayReport` says whether the trace was whole (`complete`), which command it holds no answer to (`unanswered`) and how many redacted texts it could not compare (`redacted_texts`).
- **`flui-driver`**: `TraceError::failure` names a failure that is the driver's own (`interrupted_by_user`, `lane`, `expectation`), which has no wire code, and a replay compares it.
- **`flui-driver`**: `trace::codegen` writes locators by role, `within`, `has` and `pick` as builders, `to_be_checked`, `to_be_enabled` and `to_be_focused` as the assertions they were, and asserts `wait.settled`, `wait.frames` and `audit.accessibility`. The test's header says how many commands the trace sent through the operating system's input.
- **`flui-driver`**: `trace::KEY_FIELDS` and `trace::NAMED_KEYS`, the fields that name keys and the names a redacted trace keeps.

### Changed

- **`flui-driver`**: a trace that redacts its text (the default) keeps no capture, since a capture shows the text; `keep_text` or `keep_captures` keeps them ([ADR-0241](/docs/adr/ADR-0241-driver-trace-format.md)).
- **`flui-driver`**: redaction follows the protocol's schema: a string where the protocol has none, and everything a call its method does not read carried, are redacted too.
- **`flui-driver`**: `ReplayReport::matched` is true only for a complete trace that holds a command, each sent, answered and equal.
- **`flui-driver`**: `trace::native::NativeFiles::new` replaces `create` and cannot fail: the directory is made with the first file in it.
- **`flui-driver`**: `trace::codegen` refuses the test name `expect`, which the test may import.

### Fixed

- **`flui-driver`**: a password pressed key by key (`Element::press_keys`, a key action) was written to a redacted trace character by character; a key that may type is redacted as text is, and named keys and shortcuts are kept. So were the texts an accessibility audit quotes, and the caret of a composition, which counts its characters.
- **`flui-driver`**: `trace::codegen` wrote a trace's app and method names into comments unescaped, so a line break in one became code of the test; it wrote a failed command as a call, a wait that was not met or that no `expect` sends as a call that passes, the redaction mark as typed text, and an element, a second window or a recording by the recorded run's name. Each is now asserted, named by the test's own or marked `// not generated:` with its reason. A drag of more than some 120 moves overran the recursion limit of `json!`, and an integer past an `i32` was no valid literal: both compile, and parameters too deep for `json!` are marked.
- **`flui-driver`**: a replay stopped another recording or subscription than its own start had answered, took two of the driver's own failures for one, and could report the app's text in a divergence from a redacted trace.
- **`flui-driver`**: a passing run under `TraceMode::RetainOnFailure` removed the trace's whole directory, files the trace did not make included; it removes what it wrote. A trace's evidence is no longer written through a symbolic link, and a failure to write names the file.
- **`flui-cli`**: `flui record` emptied the named file, and wrote `index.json` over the one in `--native`'s directory, before the app accepted the recording, so a refused one destroyed the earlier recording.
