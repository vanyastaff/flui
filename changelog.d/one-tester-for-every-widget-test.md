### Added

- **`flui-testing`**: `TestPlatform::snapshot` is a typed snapshot of the window's elements, render objects or layers
  (`SnapshotTree`), `TestPlatform::enable_semantics` has a window without an agent collect semantics,
  `TestPlatform::leave_unshown` leaves the next frames unshown, and `HeadlessHost::pump_reported` runs a frame and
  reports what it did.

### Changed

- **`flui-testing`** (`BREAKING`): `motion::MotionRun` records a `scenario::Tester`: `MotionRun::new(&mut t)`, and
  `act` and `direct` hand the closure that tester.
- **`flui-testing`** (`BREAKING`): `SignalProbe`, `ProbeSignals` and `ProbeRoot` are in `flui_testing::fixture`.

### Removed

- **`flui-testing`** (`BREAKING`): the widget harness `flui_testing::widgets`: `lay_out` and its variants, `LaidOut`,
  `harness::{mount, Harness}`, `PointerContacts`, `loose`, `tight`, `size`, `offset` and `rgba`. A widget is mounted with
  `scenario::Tester::mount`, under constraints the window does not give in a `fixture::Constrain`; a render object is read
  through `Tester::frame`, and what the platform reports is written through `Tester::platform`.
