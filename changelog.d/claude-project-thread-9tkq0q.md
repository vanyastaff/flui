### Added

- **`flui`**: the `golden` feature (not on wasm32): `flui::testing::golden::goldens!()` and
  `StillFrame::golden(&goldens, name)` hold the frame a `Tester` settled on against
  `tests/goldens/<name>.png`, drawn by the engine's headless renderer in device pixels and
  compared exactly on the adapter `goldens.toml` names; `StillFrame::screenshot` draws the same
  frame for a page or a document with `Goldens::renderer` (`Screenshot::save_png`).
- **`flui-testing`**: the `golden` feature: `golden::{Goldens, Screenshot}`,
  `StillFrame::{golden, try_golden, screenshot, try_screenshot}`, and `TestError::Golden`, raised
  with the step's capture as every verb's failure is.
- **`flui-layer`**: `testing::{Rasterize, RasterAdapter}`, the seam a golden draws a layer tree
  through; `flui-engine`'s `testing` feature implements it for `HeadlessRenderer`.
- **`flui-painting`**: `pixels::GoldenRun`, the one reader of a golden run's environment
  (`FLUI_BLESS`, `FLUI_REQUIRE_GOLDENS`, `FLUI_READBACK_DUMP_DIR`, `LP_NUM_THREADS`), with its
  `Held` and `HoldFailure`; `pixels::write_png`, `GoldenFrame::check_name` and
  `GoldenStore::record_path`.

### Changed

- **`flui-engine`**: the `golden` target's bless on a host with no GPU now fails, as a bless
  off the named adapter does, instead of passing with nothing written.
