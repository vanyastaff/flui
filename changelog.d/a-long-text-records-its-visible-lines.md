### Added

- `flui-painting`: `ShapedParagraph::runs_between` gives the runs that can ink between two rows, found by a binary search, and `ShapedParagraph::largest_font_size` the largest size a run is set at.

### Changed

- `flui-engine`, `flui-painting`: a text that reaches past a window around the target is recorded over the lines in it, where every glyph of it was recorded and tested in each frame (ADR-0562). The best frame of a scroll through 5000 lines takes 0.6 ms of CPU time in place of 13 ms, and the time no longer grows with the length of the text.
