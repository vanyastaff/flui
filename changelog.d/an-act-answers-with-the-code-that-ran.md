### Added

- **`flui`**: `flui::mark!(count, name)` says that the code got there and with what values. In a build
  with debug assertions the line is in the terminal of `flui run` and in the answer of the act that
  reached it; in any other build it is no code. An application that installs a `tracing` subscriber of
  its own adds `flui_log::marks::layer()` to it
  ([ADR-0496](/docs/adr/ADR-0496-an-act-answers-with-the-application-code-that-ran-for-it-and-a-mark-is-a-line-a-developer-adds.md)).
- **`flui-cli`**: an act of `flui drive` and `flui mcp` answers with the application's code that ran for
  it: the handler with its file and line, the signals it wrote, whether a key was taken, the views
  built again, or that no handler was seen to run. `flui drive app trail` reads the same journal from
  any point, while a handler hangs too, and `flui run --trail` prints it as the application runs.
- **`flui-view`**: `handler::Handler` and the `event_callback`, `value_callback` and `ref_callback`
  beside it, by which a widget of an application's own keeps a callback so that it is in the trail.
- **`flui-protocol`**: `ActOutcome.trail` and the method `app.trail`, version 0.59.
- **`flui-foundation`**: `trail::Trail`, the journal.

### Changed

- **`flui-app`**: the `driver` feature keeps creation sites, so a release build an agent drives names
  the application's lines.
- **`flui-widgets`**: `MenuPresenter` is a type, not an `Rc` of a closure: `MenuPresenter::new(|ctx,
  request| ..)` makes one, and `present` shows a request through it.
