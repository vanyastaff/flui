# flui-preview: tasks

- **Status:** design proposed, no task started
- **Requirements:** [requirements.md](requirements.md). **Design:** [design.md](design.md)

| Task | What | Done when |
|--|--|--|
| FP1 | `#[flui::preview]`, `PreviewEntry`, the `flui_previews` section and `flui_image_previews` | a test image lists its previews in source order; the compile-fail cases for an argument, a bad axis and a non-finite text scale; `a_release_build_carries_no_preview_table` |
| FP2 | `packages/flui-preview`: `PreviewBoard`, cells, keys, the per-cell error | scenarios: two wrappers × two platforms show four cells with the right `PlatformConvention::of`; a panicking preview leaves the others; `a_previewed_counter_keeps_its_count_across_a_reload` |
| FP3 | `flui preview`: the launcher, the window host, reload, `--agent` | `flui-cli` test over a generated project: an edit of a preview's label is shown without a restart |
| FP4 | `flui preview --capture`: headless PNGs and `index.json` | `preview_capture_writes_one_png_per_cell`; the bytes match on a second run |
| FP5 | `preview.list` and the `flui-drive` skill's preview section | MCP test lists the previews; the skill passes `flui analyze --skills` |
| FP6 | perf scenario `preview_reassemble_8_cells` and its baselines | the scenario holds the first two targets |
