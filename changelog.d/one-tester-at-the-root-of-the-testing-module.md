### Changed

- **`flui`**: the scenario tester is at the root of `flui::testing` (`BREAKING`):
  `flui::testing::scenario::X` is `flui::testing::X`, for `Tester`, `Connection`, `WindowSpec`,
  `find`, `matcher`, `gesture` and the rest. A test `trace::codegen` writes
  imports from there.

### Removed

- **`flui-testing`**: the first application tester, `flui_testing::tester::{Tester, Expectation,
  TestError}`, and `flui_testing::find`, also at the root of `flui::testing` (`BREAKING`). One
  tester is left, `flui::testing::Tester` (`flui_testing::scenario::Tester`), where:
  - a function of `find` returns a `Find` that names one element, and `.all()` widens it, in place
    of a `Locator`;
  - `t.expect(find::text("1")).to_exist()` is `t.expect(&find::text("1"), exists())`, and `to_be_gone`,
    `to_have_count(n)`, `to_have_name(s)`, `to_have_value(s)`, `to_be_checked`, `to_be_enabled` and
    `to_be_focused` are the matchers `gone()`, `count(n)`, `name(s)`, `value(s)`, `checked()`,
    `enabled()` and `focused()`;
  - `pump_and_settle` is `settle`;
  - `restart` is `t.platform().request_quit()` and a second `Tester` mounted over the storage that
    `Tester::storage` returned, and `relaunch_after_kill` is `Tester::kill`, which returns it;
  - `key_down`, `key_up` and a press held for a time are a `gesture::Gesture` with `keys`;
  - `drag_from` is a `Gesture` from a point, and `drag` takes the element it ends on;
  - `set_window_visible`, `background` and `foreground` are on `Tester::platform`.

### Fixed

- **`flui-semantics`**: a wait or an expectation of an element's `disabled` state (`enabled()` and
  `disabled()` of `flui::testing::matcher`) counts an ancestor that is disabled, as a locator's
  filter and an action's `enabled` check do. Before, it read the element's own node alone.
