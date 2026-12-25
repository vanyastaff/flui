### Added

- `flui-cli`: `flui build <desktop> --release --pgo` runs the application's tests and has the compiler optimize the
  application, FLUI's own code included, for the way they went (profile-guided optimization). Building, layout and
  painting take 15 to 30 % less time in FLUI's dashboard. It needs the toolchain's `llvm-tools` component.
