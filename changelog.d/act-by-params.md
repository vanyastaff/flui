### Changed

- `element.perform_action` waits for its element as a gesture does, 5 seconds unless `timeout_ms` says
  otherwise, where it answered `not_found` at once. So `Tester::command`, `Tester::semantics_action` and
  `Tester::set_value` find an element the next frames build, and `Tester::with` gives them its timeout.
- **BREAKING** (`flui-driver`): `Element`, `ElementLocator`, `Window::locate` and their gestures are gone.
  `Window::act::<method::ElementTap>(TapParams::new(locator))` sends any gesture or semantic action,
  its timeout, input path and snapshot in `GestureOptions`; `Window::matches` lists what a locator
  finds. A test written from an exploration calls the same.
- `flui-driver`: `Driver::set_timeout` reaches the gestures and actions that the app itself waits for, which
  had the app's 5 seconds whatever it said. A session whose policy requires `os` or `synthetic` input refuses
  `element.perform_action` however it is called, where `Driver::call` let it through.
