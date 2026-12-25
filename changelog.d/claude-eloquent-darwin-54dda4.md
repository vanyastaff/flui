### Changed

- **`flui-app`**: an application run with `flui_app::testing::HeadlessRun` shapes its text over the
  bundled faces and those registered. The run no longer loads the host's fonts, which landed from
  another thread in the middle of a test and made measurements depend on the machine. A thread that
  ran an application outside `HeadlessRun` before keeps the host's fonts that application loads.
