### Added

- `flui test --bless` takes the golden pictures that are missing or differ, and `flui test
  --goldens` fails one this machine cannot verify. A run ends with what became of them, in
  `--json` as `test.goldens`. The first bless writes `goldens.toml` itself.

### Changed

- `flui::testing::golden::goldens!()` draws on the adapter that `goldens.toml` names when the
  machine has it, and on one that draws in software where there is no record yet, instead of on the
  fastest adapter, which on a machine with a graphics card verified nothing.
- `flui_painting::pixels::GoldenRun::without_renderer` takes the goldens' directory.
