### Added

- `flui_testing::scenario::Tester::recompute` and `try_recompute` on a headless tester: settle,
  capture, reassemble the window as a hot reload does, settle, capture again, and compare the two
  frames seam by seam (ADR-0406 §3). A retained result the incremental path kept past its input,
  or a mark it did not make, parts them at its seam: `TestError::Stale` names each blamed seam
  and its first line that differs. A window that presents no frame for the reassemble (hidden)
  answers `TestError::NotRecomputed` before any reassemble is sent. A recomputation that holds
  returns `Recomputation`, the seams compared and the frames presented.
- `flui_view::testing::stale::UnheardRead`, a view whose `build` reads what it does not depend
  on, for a test that plants a stale `Build` or `Configuration` result.
