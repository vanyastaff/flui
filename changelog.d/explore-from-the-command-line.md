### Added

- **`flui-cli`**: `flui drive explore` builds the project's app and uses it as nobody planned to until
  something goes wrong, and says by which steps, as few as do it. `-o tests/basket.rs` writes them as a Rust
  test. `--avoid` leaves alone what must not be touched, `--keyboard` presses keys alone, and Ctrl-C tells
  what was found by then.
- **`flui-driver`**: `Explore::interruptible` ends an exploration early with what it has, `Explore::watch`
  tells how far it has come, and `Mix::KEYBOARD` explores as a person does who has a keyboard alone.
  `Launch::quiet` throws away what the app writes to its output, `Launch::current_dir` starts it in a
  directory of its own, and `Launch::interruptible` ends the wait
  for an app that starts. `trace::is_test_name` says whether the test written of a trace can have a name.
- **`flui-protocol`**: `Locator::describes` says whether a locator means an element, by one rule for the
  tree an app holds and for the `Node` it sends (`locator::LocatorSubject`).
