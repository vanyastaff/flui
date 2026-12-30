### Added

- **`flui-semantics`**: `TextBlock`, a stretch of whole lines of a text as shared runs that never change.
  `TextContent::of_blocks` makes a text of them, and a block a text held before in the same place is neither given
  identities nor published again.
- **`flui-painting`**: `LineLayouts::memo`, a `LinesMemo` where a reader of a long text's lines keeps what it worked out
  of them until they move.

### Changed

- **`flui-semantics`**: a run is read where its text has it: `TextContent::runs` is an iterator of `PlacedTextRun`,
  `run` and `run_count` take the place of indexing the slice, and `TextRun` keeps `try_new` alone.
  `TextContent::with_run_identities` takes a list of identities a block, and `run_identities` is an iterator beside
  `run_identity`.
- **`flui-painting`**: `LineLayouts` has no `first_line`: the lines of each follow those of the one before.

### Fixed

- **`flui-widgets`**: a key pressed in a field of many lines tells a screen reader of the lines it changed instead of
  every line. In a text of 10 000 lines it takes 3 ms in place of 27 ms.
