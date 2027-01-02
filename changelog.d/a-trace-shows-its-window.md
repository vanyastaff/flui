### Added

- **`flui-cli`**: `flui drive trace show DIR` lists what a trace did, a line for each act, wait and
  failure, with the element it was aimed at in words and why it failed. `--step N` shows the elements the
  window held before one of them and those it changed; `--json` gives both as events.
- **`flui-driver`**: a trace holds what its window showed before and after each command that acts, and
  after one that waited or failed: the elements, and the pixels where it keeps captures
  (`trace::WindowEvidence`, `trace::Step::before`, `trace::Step::after`, `trace::Trace::tree` and `picture`).
  `trace::Trace::in_words` says what a command was. The format's version is the same
  ([ADR-0241](/docs/adr/ADR-0241-driver-trace-format.md)).
- **`flui-protocol`**: a `Locator`, `Target`, `Condition` and what they are made of have a `Display`, as in
  `button "Buy" in list "Cart"`.

### Changed

- **`flui-driver`**, **`flui-testing`**: an error that names what was looked for says it so, and no longer
  as the locator's `Debug`.
