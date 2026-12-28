### Added

- **`flui-protocol`**: a development client reads and answers what a window asks a person: a dialog that
  opens or saves a file, and a message box
  ([ADR-0558](/docs/adr/ADR-0558-a-windows-dialog-is-a-question-its-development-client-may-answer-in-the-systems-place.md)).
  `window.dialog` reads the question, `dialog.set_answerer` keeps the system's dialog away while the client
  answers, `dialog.answer` gives a button, files by their contents or a name to save under, and
  `dialog.answer_path` gives paths on the application's machine. A dialog is a handle, `d3`, with the mark of its
  run. The events `window.dialog_opened` and `window.dialog_closed` and the wait condition `dialog` tell of it.
- **`flui-cli`**: `flui drive dialog answer --dialog d1@7f2m --files report.csv`, `--button yes`, `--save-as a.txt` or
  `--cancelled`, and `flui drive wait until --dialog true`. `flui drive dialog set-answerer` needs a
  `flui drive session start`, which keeps what it sets.
- **`flui-platform`**: `capability::questions`, the contract between the capability that shows dialogs and
  the runtime's development agent.
- **`flui-system`**: `DialogHold::standing` for a dialog its provider cannot close, `DialogHold::answered_once` and
  `FileDialogBackend::needs_gesture`.

### Changed

- **`flui-protocol`**: **BREAKING** protocol 0.85. `Hold` gains `Dialog`, `Authority` gains `Files`, `EventName` and
  `HandleKind` gain the dialog's, `ActionabilityCheck` gains `Unblocked`, and `WindowHolds` a required `dialogs`.
  An act on a window with an open dialog is refused `not_actionable`, as the system keeps a person from it.
- **`flui-driver`**: a call longer than the application reads (1 MiB) is refused before it is sent; it used to end
  the conversation. A trace keeps the length and the digest of a file an answer gave, never its bytes.
  An exploration ends its steps where a dialog opens, and counts that against the control that opened it.
