### Added

- `flui::testing::scenario`: a test opens a window whose popups stand on surfaces of their own
  with `TestWindow::popups`, reads them with `TestPlatform::popups`, answers for the window
  system with `set_popup_area` and `report_popup`, and sends input to one with
  `deliver_to_popup`.
