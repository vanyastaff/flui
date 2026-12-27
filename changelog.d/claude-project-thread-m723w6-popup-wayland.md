### Added

- **`flui-platform`**: `WindowHandler::popup_input`, a required method through which a host reports
  input on the surface of a popup, at a point of its page. The headless host is the only one that
  calls it so far (`HeadlessHostWindow::inject_popup_event`, ADR-0536).
- **`flui-platform`**: `PopupPage::positioner` says a popup's placement in the terms a Wayland
  compositor takes (`Positioner`).
- **`flui-testing`**: `RecordingWindowHandler` records the input of a popup
  (`HandlerCall::PopupInput`, `react_to_popup_input`).
