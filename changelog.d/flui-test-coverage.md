### Added

- **`flui-cli`**: `flui test --coverage` tells which lines of a project no test ran, those of files no
  test comes near included, and writes them as an `lcov` file (`--coverage=FILE` elsewhere). Only the
  workspace's own packages are built for it, not FLUI. It needs the component `llvm-tools` of the
  toolchain.
