### Added

- **A test of a whole application** (`flui::testing::app::AppRun`, feature `testing`): a `Tester`
  attached to it runs an `Application` as `Application::run` does, with its plugins, its windows and
  its end, on the headless platform and a virtual clock, so a wait costs the frames it runs and no
  time. `AppRun::next_window` connects to a window the application opens later, and a callback that
  panicked fails the test though the application goes on.
- `HeadlessPlatform::with_paced_frames` gives a headless window one frame at each
  `HeadlessOpenWindows::refresh`, as a display does.

### Changed

- `VirtualClock`, `ClockAdvance` and `FRAME` are in `flui_protocol::client`, beside `Connection`;
  `flui_testing::scenario` re-exports them.
