### Added

- **`flui-cli`**: `flui check --save FILE` keeps the report, and `--against FILE` shows what is new
  since the kept one: failures, kinds of screen defect, the late time of the frames. Such a check
  fails for a new failure or a new kind of defect alone.

### Fixed

- **`flui-cli`**: `flui build` for the desktop, the web and iOS turns on the `required-features` of
  the target it builds, and reads what the application declares with them on.
