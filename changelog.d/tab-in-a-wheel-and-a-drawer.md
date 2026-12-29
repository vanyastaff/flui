### Added

- `FocusScopeNode` and `FocusRequestOutcome` are exported from `flui_sdk::interaction`, for a widget package that keeps the focus in a part of the window. `FocusScopeNode::prefer_first_focus` names the node a scope that is closed to the focus gives it to as it opens; an `autofocus` in such a scope does so.

### Fixed

- Tab stops at a `ListWheelScrollView`, with a focus ring, and the arrows, Home and End turn it. Its `semantic_label` names the slider that has its value, not the scroll view around it.
- An open Material `Drawer` has the focus: Tab goes round its controls and not to the page it covers, Escape (from other than a text field) closes it where a tap on the scrim does, and the focus goes back as it closes.
- A Material `InputDecorator` with a label is 56 px high, not 64, and keeps that height as the label floats: a label at rest lies in its middle, over the input, and a hint on the input's line. The label, and the hint of a one-line field, are one line with an ellipsis.
