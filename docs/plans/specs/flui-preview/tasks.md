# flui-preview: tasks

- **Status:** design proposed, no task started
- **Requirements:** [requirements.md](requirements.md). **Design:** [design.md](design.md)

| Task | What | Done when |
|--|--|--|
| FP1 | The ADR that adds the preview table to the image's exports (ADR-0394 §1's two exports rewritten to three); `#[flui::preview]`, `PreviewEntry`, `PreviewMatrix`, `Wrapper`, `__preview_entry!`, the `flui_previews` section and its sentinel, `flui_image_previews`, `flui::previews!()` | the image exports its previews in a `testing` build (beside `the_image_exports_its_own_adopter_table`); trybuild `tests/ui/preview/*.rs`; `a_build_without_the_development_cfg_has_no_preview_table`; a duplicate path is refused |
| FP2 | `packages/flui-preview`: `PreviewBoard`, the cell stack, keys, reset, the per-cell error; ADR-0088's list, `docs/crates.md`, the Windows DLL test | scenarios: two wrappers × two platforms are four cells whose `PlatformConvention::of` and `MediaQuery` size are the cell's; a menu opened in a cell is laid out inside it; a cell whose build panics leaves the others |
| FP3 | `PreviewHook`, `PreviewTables` by version, the board's state outside the runtime; `flui preview` and `--agent` | `a_previewed_counter_keeps_its_count_across_two_images`; a preview added by an edit appears after the restart with the filter kept |
| FP4 | `flui preview --capture` | `preview_capture_writes_one_png_per_cell` |
| FP5 | perf scenario `preview_board_reassemble`; the `flui-drive` skill's preview section; `docs/hot-reload.md` | the scenario's counts in `Baselines`; the skill passes `flui analyze --skills` |
