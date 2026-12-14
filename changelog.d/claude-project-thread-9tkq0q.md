### Added

- **`flui`**: the `golden` feature: `flui::testing::golden::goldens!()` and
  `Settled::golden(&goldens, name)` hold the frame a `Tester` settled on against
  `tests/goldens/<name>.png`, drawn by the engine's headless renderer at the window's size in
  device pixels and compared exactly on the adapter `goldens.toml` names;
  `Settled::screenshot` draws the same frame for a page or a document
  (`Screenshot::save_png`).
- **`flui-layer`**: `testing::Rasterize`, the seam a golden draws a layer tree through, which
  `flui-engine`'s `testing` feature implements for `HeadlessRenderer`.
- **`flui-painting`**: `pixels::GoldenRun`, the one reader of a golden run's environment
  (`FLUI_BLESS`, `FLUI_REQUIRE_GOLDENS`, `FLUI_READBACK_DUMP_DIR`, `LP_NUM_THREADS`), and
  `pixels::write_png`.
