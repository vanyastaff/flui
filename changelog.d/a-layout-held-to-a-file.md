### Added

- **`flui-testing`**: `StillFrame::expect_layout("tests/layouts/name.jsonl")` holds the box of each element on
  the screen to a file, on any system and with no GPU. A failure says what moved in a few lines: a wider
  gap is one line, however many rows it moved. `FLUI_BLESS=1` writes the file (ADR-0589).
- **`flui-protocol`**: `LayoutPin` and `LayoutPin::shifts_to`, the same comparison of any two trees that a driver reads from the app.

### Fixed

- **`flui-rendering`**: `off_centre` no longer judges a label that is mirrored.
