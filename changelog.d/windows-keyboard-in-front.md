### Fixed

- On Windows a window that opens behind another application's is `WindowFocus::Inactive` until the
  user brings it to the front, and `Focused` from then on. It used to report the focus as it opened
  and nothing afterwards, so NVDA said nothing of the application when the user turned to it.
