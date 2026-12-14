### Added

- **`flui-app`**: `HeadlessRun::start_on_clock` starts a headless run on a `ManualClock`: the
  runner, its UI runtimes, the placement host, clipboard expiries and the raster executor read
  time from it, so a test moves a deadline by advancing the clock instead of sleeping.
