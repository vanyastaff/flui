### Changed

- **`flui-app`**: an application run with `flui_app::testing::HeadlessRun` shapes its text over the
  bundled faces and those it registers. The host's fonts no longer load during the run, where they
  landed from another thread in the middle of a test and made measurements depend on the machine.
