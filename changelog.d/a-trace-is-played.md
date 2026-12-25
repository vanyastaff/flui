### Added

- **`flui-cli`**: `flui inspect --trace DIR` opens a trace of a driver session in the inspector's window, with
  no app running: its steps, the window before and after each with the element the step was about
  outlined, what the step changed, and all the steps as a strip to go along. It starts at the first step
  that failed ([how](/crates/flui-cli/README.md#looking-into-a-running-app)).
- **`flui-driver`**: `trace::Difference` says what of a window changed between two looks of a trace, as
  `flui drive trace show` prints it. `trace::Step::failure` says why a step did not do what it was sent for,
  `took` how long it was, and `trace::Trace::element_of` which element it was about. `rows::unmet` judges an
  answer the same way, and `pixels::Image::into_rgba` gives the pixels away.

### Changed

- **`flui-driver`**: `trace::Trace::open` refuses a trace whose commands are not numbered upwards, and not only one
  with a number twice.
- **`flui-cli`**: `flui drive` tells a reload whose build failed as `the build failed`, and a wait of one frame as
  `after 1 frame`.

### Fixed

- **`flui-testing`**: the errors of an act that was declined and of an expectation that did not hold name what
  they are about in words, as in `button "Save" appears`, and no longer as its `Debug`.
