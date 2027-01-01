# flui-preview: a component shown under a matrix of platforms and themes, updated on save (requirements)

- **Status:** proposed; the design is read before its code (AGENTS.md, "A design is read before its code")
- **Date:** 2026-12-07
- **Issue:** #3433 (row F350-9 of the Flutter 3.50 comparison), epic #3461
- **Design:** [design.md](design.md). **Tasks:** [tasks.md](tasks.md)
- **ADRs it builds on:** ADR-0028 (`PlatformConvention`), ADR-0088 (official packages), ADR-0393
  and ADR-0394 (the image reload), ADR-0400 (`Tester`, `Headless`, the `Rasterize` seam of §6).
  FP1 writes the ADR that adds the image's preview table to ADR-0394's exports and the
  composing hook to `flui-hot-reload`.

## Targets

Flutter and Compose publish no figure for the time from a save to an updated preview, so the bars
come from FLUI's own budgets: a frame of 16 ms, and the image build ADR-0394 measured (3.0 s for an
edit, 0.8 s of it before rustc starts), which the preview shares with `flui run` and does not add
to.

| Target | Bar | Held by |
|--|--|--|
| A reassemble repaints only what changed | a reassemble of a board of 8 cells, after an edit of one preview's body, builds each cell once and lays out and paints only that preview's cells | perf scenario `preview_board_reassemble` with its counts in `Baselines` (ADR-0396) |
| A preview is found by the compiler | a preview function with a parameter, with generics or in an `impl`, an unknown platform name, a non-finite or non-positive text scale, or a size that is not two finite positive numbers does not compile, with or without the development cfg | trybuild cases `tests/ui/preview/*.rs` |
| Nothing in a release build | a library built without the development cfg has no preview table and no preview code | `flui-cli` test `a_build_without_the_development_cfg_has_no_preview_table`, which builds a fixture with a preview without the cfg and reads its sections and symbols |
| A cell keeps its `State` across a reassemble | a counter cell pressed to 3 reads 3 after an edit of its label | `flui-cli` test `a_previewed_counter_keeps_its_count_across_two_images`, beside `an_edited_counter_keeps_its_count_across_two_images` |
| Headless capture | one PNG per cell and `index.json`; on the canonical adapter of ADR-0400 §6 the bytes of two runs are equal, on any other adapter the run says it cannot verify them; drawn through ADR-0400 §6's `Rasterize` (`StillFrame::screenshot`) | `flui-cli` test `preview_capture_writes_one_png_per_cell` |

The application author writes:

```rust
const PHONES: PreviewMatrix = PreviewMatrix::new()
    .platforms(&[TargetPlatform::Android, TargetPlatform::iOS])
    .wrap(&[Wrapper::new("light", light), Wrapper::new("dark", dark)])
    .text_scale(&[1.0, 2.0]);

#[flui::preview(matrix = PHONES, size = (360, 640))]
fn counter_card() -> impl IntoView {
    CounterCard::new(3)
}
```

## Who uses it

**An application author:**

1. marks a function of the application's library that takes no argument and returns a view with
   `#[flui::preview]`, with a matrix (platform conventions, wrappers such as a theme or a provider
   the component needs, such as a theme or a locale, text scales, directions, brightness) written once as a `const`
   and shared by many previews;
2. runs `flui preview` and sees every preview in a native window, each matrix value a cell, drawn
   by FLUI's renderer and text stack on the host's GPU;
3. saves a file and sees the cells update; an edit of a preview's body keeps each cell's `State`,
   an edit that the reload restarts (ADR-0393, a preview added or removed among them) rebuilds the
   board with every cell new and the board's filter and selection kept; a cell can be reset by hand;
4. presses, scrolls and types in a cell; a dialog or menu a cell opens stays inside the cell;
5. sees a cell whose `build` panics replaced by its error, while the other cells go on; a panic in
   another hook, in layout or in paint drops the frame for the whole board, which keeps its last
   frame, as it would for the application.

**An AI agent or a CI job:**

1. runs `flui preview --capture <dir>` and gets one PNG per cell and an `index.json` (preview,
   matrix values, size, file, failure), then exits with the count of failed cells;
2. runs `flui preview --agent` and drives the board's window through `flui mcp` with the methods
   it uses on an application window.

## Costs of the choice

- A cell under another platform's convention runs on the desktop host: FLUI's renderer and text
  stack, the host's fonts, the desktop's `cfg(target_os)` code and plugins. `PlatformConvention`
  changes chords, handles, menus, scroll physics and transitions, not the platform.
- The application's `#[flui::main]` does not run: a provider, plugin or theme the component needs
  is given by the matrix's wrappers.
- Previews are free functions of the application's library. A library without `#[flui::main]` adds
  `flui::previews!();` once to its `lib.rs`.
- Only the hosts that load images (Linux, macOS, Windows) show previews.

## Out of scope

- Previews of examples, tests and dependencies; an editor plugin (an editor can show the capture).
- A protocol method of its own: the board is a window, and the capture writes files.
