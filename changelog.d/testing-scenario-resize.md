### Added

- `flui_testing::scenario::Tester::resize` and `try_resize` resize the window to a logical size over a given number of frames, each size delivered to the UI runtime as a runner delivers the platform's resize; `HeadlessHost::set_logical_size` and `try_set_logical_size` are the headless host's side of it.
