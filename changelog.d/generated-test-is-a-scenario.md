### Added

- **`flui-cli`**: `flui drive trace codegen --root shop::app` writes a test that runs in memory, on the view
  that function answers: no window, and no waiting for real time.
- **`flui-testing`**: `Tester::double_tap`, `swipe` and `press_keys_on`, which focuses an element and presses
  keys there.
- **`flui-driver`**: `call_by_name` sends a window's command by the name the protocol gives it, over any
  `Connection`.

### Changed

- **`flui-driver`**, **`flui-cli`**: the test `flui drive trace codegen` writes of a recorded session is a
  scenario of `flui::testing` (`t.tap(&find::button("Sign in"));`), the form a widget's own test has, and the
  same scenario runs in memory and on the application itself. `CodegenOptions::mounted` and `kit` choose
  between them. A command that is not done to a window, such as a reload, is a comment in it.
