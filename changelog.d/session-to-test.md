### Added

- **`flui-cli`**: `flui drive session start --trace DIR` writes down what the session's commands did;
  `flui drive trace codegen DIR -o tests/login.rs` turns that into a Rust test with its waits as
  assertions, and `flui drive trace replay DIR` does it again in the running application and exits 1 at
  the first answer that differs.
- **`flui-protocol`**, **`flui-driver`**: `element.locator` answers with a locator that finds the
  element in another run: its identifier, its role and name, or those of what it stands in. A trace
  holds one beside the handle an act is aimed at, so a generated test and a replay act on an element named by
  its handle. The protocol is 0.61
  ([ADR-0497](/docs/adr/ADR-0497-the-app-writes-a-locator-for-an-element-and-a-trace-holds-one-beside-the-handle-an-act-is-aimed-at.md)).
- **`flui-driver`**: `expect(…).to_appear()`, at least one element that matches.

### Fixed

- **`flui-driver`**: `Driver::main_window` holds out for the first window of an application that was
  just launched, so a test and a trace no longer fail with "the app has no window with content" in its
  first moments.
