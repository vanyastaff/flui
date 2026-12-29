### Added

- `FocusScopeNode` is exported from `flui_sdk::interaction`, for a widget package that keeps the focus in a part of the window.

### Fixed

- Tab stops at a `ListWheelScrollView`, with a focus ring, and the arrows, Home and End turn it. Its `semantic_label` names the slider that has its value, not the scroll view around it.
- An open Material `Drawer` has the focus: Tab goes round its controls and not to the page it covers, Escape closes it where a tap on the scrim does, and the focus goes back as it closes.
- A Material `InputDecorator` with a label is 56 px high, not 64, and keeps that height as the label floats: a label at rest and a hint lie on the input's line, and a label is one line with an ellipsis.
