# flui-preview: a component shown under a matrix of platforms and themes, updated on save (requirements)

- **Status:** proposed; the design is read before its code (AGENTS.md, "A design is read before its code")
- **Date:** 2026-12-07
- **Issue:** #3433 (row F350-9 of the Flutter 3.50 comparison), epic #3461
- **Design:** [design.md](design.md). **Tasks:** [tasks.md](tasks.md)
- **ADRs it builds on:** ADR-0028 (`PlatformConvention`), ADR-0393 and ADR-0394 (the image reload),
  ADR-0400 (`Tester` and `Headless`), ADR-0402 (`AgentSide`), ADR-0403 (method names)

## Targets

| Target | Bar | Held by |
|--|--|--|
| From save to the updated preview, after the image is staged | ≤ 150 ms for 8 cells of a component of 200 views (the image's own build is the run's, ADR-0394, measured at 0.8 s to rustc of a 3.0 s image build) | perf scenario `preview_reassemble_8_cells` (`flui_testing::perf::Baselines`) |
| A cell's frame | a reassemble of 16 cells lays out and paints in ≤ 16 ms on the CI host | the same scenario, `Frame::report` per cell |
| Headless capture of a 2 × 2 matrix to PNG | ≤ 1.5 s from the staged image, the same bytes on two runs of one backend | `flui-cli` test `preview_capture_writes_one_png_per_cell` |
| A preview is found at compile time | a typo in a matrix axis or a preview function that takes arguments does not compile | trybuild `crates/flui-macros/tests/compile_fail/preview_*.rs` |
| Nothing in a release build | no `flui_previews` section and no preview code: `#[flui::preview]` expands to nothing outside `cfg(flui_dev_reload)` | `flui-app` test `a_release_build_carries_no_preview_table`; the `size` job |
| A cell keeps its `State` across a reassemble | a counter pressed to 3 reads 3 after an edit of its label | scenario `a_previewed_counter_keeps_its_count_across_a_reload` |

The application author writes:

```rust
#[flui::preview(platforms = [Android, iOS], wrap = [light, dark], text_scale = [1.0, 2.0])]
fn counter_card() -> impl IntoView {
    CounterCard::new(3)
}
```

## Who uses it

**An application author:**

1. marks a function of the application's library that takes no argument and returns a view with
   `#[flui::preview]`, with or without matrix axes (platform convention, wrappers such as a theme,
   text scale, text direction, size);
2. runs `flui preview` and sees every preview of the library in a native window, each axis value a
   cell, rendered by FLUI's own pipeline on the host's GPU, not a web build;
3. saves a file and sees the cells update with their `State` kept, through the reload `flui run`
   already does;
4. presses, scrolls and types in a cell as in the application;
5. sees a cell whose build panics replaced by its error, while the other cells go on.

**An AI agent or a CI job:**

1. runs `flui preview --capture <dir>` and gets one PNG per cell and a JSON index (preview, axis
   values, size, file), then exits;
2. connects to a running `flui preview --agent` through `flui mcp`, lists the previews and reads,
   acts on and captures a cell through the methods it already uses on an application window.

## Out of scope

- Previews of code outside the application's library (examples, tests, dependencies).
- An editor plugin: the window and the capture are the two front ends; an editor can embed the
  capture.
- Platforms that do not load images (Android, iOS, the web): the preview runs on the desktop host
  with the target's `PlatformConvention`, as a cell, which is what an author previews.
