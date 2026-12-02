### Fixed

- A `Semantics` label that names the button, chip or floating action button it holds (ADR-0407 §2) stays on the control's node when something below the control changes; the control's node used to lose the label and the identifier until the next full rebuild.
