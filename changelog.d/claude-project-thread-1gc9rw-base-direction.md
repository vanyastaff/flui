### Fixed

- **`flui-painting`**: a paragraph's `TextDirection` is now its bidi base direction, as in Flutter: Latin-first text under right-to-left is ordered as a right-to-left paragraph, and Hebrew-first text under left-to-right as a left-to-right one. Text shaped directly through `TextContext::shape` with a hard-coded `Ltr` (debug overlays, the error box) now lays out right-to-left script as a left-to-right paragraph.
