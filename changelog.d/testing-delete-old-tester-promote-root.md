### Changed

- **`flui::testing`**: promoted the ADR-0400 scenario tester (`Tester`, `TestWindow`, `WindowSpec`, `Find`, `find`, `matcher`, `gesture`, `Gesture`, `Connection`, and supporting types) to the `flui::testing` root while keeping `flui::testing::scenario` re-exported for existing imports.

### Removed

- **`flui-testing` / `flui::testing`**: removed the deprecated pre-ADR-0400 `flui_testing::tester` and `flui_testing::find` modules:
  - `flui::testing::Tester` (old) -> `flui::testing::Tester` (`scenario::Tester`)
  - `flui::testing::find::*` (returned `Locator`) -> `flui::testing::find::*` (returns `Find<One>`)
  - `t.expect(loc).to_exist()` / `.to_be_gone()` / `.to_have_value(v)` -> `t.expect(&find, matcher::exists())` / `matcher::gone()` / `matcher::value(v)`
  - `t.relaunch_after_kill()` -> `let storage = t.kill().expect("storage"); Tester::mount_in(view, TestWindow::new(spec).storage(storage))`
  - `t.request_close()` / `t.end_session()` / `t.background()` / `t.foreground()` -> `t.platform().request_close(CloseReason::User)` / `t.platform().end_session()` / `t.platform().background()` / `t.platform().foreground()`
  - `t.draw_commands(&loc)` -> `t.frame().draw_commands(&find)`
