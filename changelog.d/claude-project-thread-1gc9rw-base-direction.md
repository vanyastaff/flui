### Fixed

- **`flui-painting`**: a paragraph's `TextDirection` is now its bidi base direction, as in Flutter: Latin-first text under right-to-left is ordered as a right-to-left paragraph, and Hebrew-first text under left-to-right as a left-to-right one. Text shaped through `TextContext::shape` or a wrapper over it with a hard-coded `Ltr` (the Wayland client-side title bar, the performance overlay, the error box) now lays out right-to-left script as a left-to-right paragraph.
