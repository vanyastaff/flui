### Added

- `flui_foundation::testing::capability::Capability` names what a test needs from its machine. Where
  it is missing the test ends early, and fails on GitHub Actions unless the job lists it in
  `FLUI_LACKS`.
