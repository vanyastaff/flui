# flui-preview: tasks

- **Status:** design proposed, no task started. FP4 can start: ADR-0400 §6's `Rasterize` and
  `StillFrame::screenshot` are on main (`flui::testing::golden`).
- **Requirements:** [requirements.md](requirements.md). **Design:** [design.md](design.md)

| Task | What | Done when |
|--|--|--|
| FP1 | The ADR that adds the preview table to the image's exports (ADR-0394 §1's two exports rewritten to three) and the composing hook; `#[flui::preview]`, `PreviewEntry` (`#[repr(C)]`, `NONE`), `PreviewMatrix`, `Wrapper`, `PreviewSize`, `__preview_entry!`, the `flui_previews` section and its sentinel, `flui_image_previews`, `flui::previews!()` under `cfg(flui_dev_image)` | the image exports its previews in a `testing` build (beside `the_image_exports_its_own_adopter_table`); trybuild `tests/ui/preview/*.rs`, with and without the cfg; `a_build_without_the_development_cfg_has_no_preview_table`; a duplicate path is refused |
| FP2 | `crates/flui-preview`: `PreviewBoard`, the board Router, the cell stack, keys, reset, the per-cell error; ADR-0088's list, `docs/crates.md`, the Windows DLL test | scenarios: two wrappers × two platforms are four cells whose `PlatformConvention::of` and `MediaQuery` size are the cell's; a menu opened in a cell is laid out inside it; a cell whose build panics leaves the others |
| FP3 | `MappedImage` resolves the table; `ImageReloadHook::composing` and `preview_source`; the version recorded at `run_entry` and `image_code`; the board's state kept by the hook; `flui preview` and `--agent` | `a_previewed_counter_keeps_its_count_across_two_images`, with its rows in `.config/nextest.toml` and `nightly-platforms.yml` as its neighbour has; a preview added by an edit appears after the restart with the filter kept; a frame between a mapping and its reassemble reads the old table |
| FP4 | `flui preview --capture` | `preview_capture_writes_one_png_per_cell` |
| FP5 | perf scenario `preview_board_reassemble`; the `flui-drive` skill's preview section; `docs/hot-reload.md` | the scenario's counts in `Baselines`; the skill passes `flui analyze --skills` |
